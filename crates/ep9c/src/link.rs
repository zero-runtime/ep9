//! `ep9c link <entry>`: the facts of a whole program, from its bytecode (`ep9_aot`), and `ep9c facts`, which
//! prints such a file.
//!
//! ```text
//!  entry ──> unit ──> its module requests ──> `./a.mjs`: the unit of that file, and so on
//!                                        └──> any other name (`node:fs`, a package): outside of the program
//!  all units ──ep9_aot::link──> facts of each unit ──(--facts run.facts: ep9_aot::merge)──> out.facts
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | LK1 | A file is compiled as `ep9 --facts-out` and `ep9c build --opt` do, so its facts, those of a run and the unit have one hash. A `.ep9u` file has the source beside the bytecode, and the hash is the one with the source in it |
//! | LK2 | A request with `./`, `../` or `/` is a file beside the one that asks. The step makes no other lookup: a package is outside of the program, and the facts are guesses there |
//! | LK3 | A file of the graph that can not be read or compiled is an error of the entry only; for any other one the program goes on without it |

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ep9_aot::merge::{Merge, merge};
use ep9_aot::{LinkOptions, LinkUnit, link};
use ep9_bytecode::{VerifiedUnit, decode_unit, verify};
use ep9_facts::{FactSnapshot, decode_set, encode_set};
use ep9_unit::{HostInfo, SectionKind, unit_section};

use crate::build::{self, Failure, FileModes, Goal};

/// The program of one call.
#[derive(Clone, Debug)]
pub struct Request {
    /// The file that starts the program.
    pub entry: PathBuf,
    /// How the entry is compiled. The other files are modules.
    pub modes: FileModes,
    /// The facts of training runs.
    pub profile: Vec<FactSnapshot>,
    /// The limits of the step.
    pub options: LinkOptions,
}

/// What [`program`] gives.
#[derive(Clone, Debug)]
pub struct Linked {
    /// The files of the program, by their one name ([`real`]), the entry first.
    pub files: Vec<PathBuf>,
    /// The facts of their units.
    pub facts: Vec<FactSnapshot>,
    /// One line about the step.
    pub line: String,
}

/// The facts of the program.
pub fn program(r: &Request, host: &HostInfo) -> Result<Linked, Failure> {
    let mut units = vec![(r.entry.clone(), read_unit(&r.entry, r.modes, host)?)];
    let modules = FileModes {
        goal: Some(Goal::Module),
        strict: false,
        ..r.modes
    };
    let mut known: BTreeMap<PathBuf, Option<usize>> = BTreeMap::new();
    known.insert(real(&r.entry), Some(0));
    let mut imports: Vec<Vec<Option<usize>>> = Vec::new();
    while imports.len() < units.len() {
        let (path, unit) = &units[imports.len()];
        let mut found = Vec::new();
        for file in requests(path, unit) {
            found.push(file.and_then(|file| {
                let key = real(&file);
                if let Some(&at) = known.get(&key) {
                    return at;
                }
                // Rule LK3.
                let at = read_unit(&file, modules, host).ok().map(|u| {
                    units.push((file, u));
                    units.len() - 1
                });
                known.insert(key, at);
                at
            }));
        }
        imports.push(found);
    }
    let list: Vec<LinkUnit<'_>> = units
        .iter()
        .zip(imports)
        .map(|((_, unit), imports)| LinkUnit { unit, imports })
        .collect();
    let out = link(&list, 0, &r.options);
    let profile = &r.profile;
    let mut set = Vec::with_capacity(out.snapshots.len());
    for link in &out.snapshots {
        let run = profile
            .iter()
            .find(|p| p.header().unit_hash == link.header().unit_hash);
        set.extend(merge(&Merge {
            profile: run,
            link: Some(link),
            ..Merge::default()
        }));
    }
    let used = profile
        .iter()
        .filter(|p| {
            set.iter()
                .any(|s| s.header().unit_hash == p.header().unit_hash)
        })
        .count();
    let n = out.report;
    let mut line = format!(
        "ep9c: link: {} units, {} functions ({} reached), {} records, {} rounds{}",
        units.len(),
        n.functions,
        n.reached,
        n.records,
        n.rounds,
        match (n.late, n.complete) {
            (true, _) => " (stopped by --budget-ms: another run may give other facts)",
            (_, true) => "",
            _ => " (stopped at the limit)",
        },
    );
    if !profile.is_empty() {
        line += &format!(
            "; training run: {used} of {} units are in the program",
            profile.len()
        );
    }
    Ok(Linked {
        files: units.iter().map(|(p, _)| real(p)).collect(),
        facts: set,
        line,
    })
}

/// The bytes of a `.facts` file.
pub fn bytes(facts: &[FactSnapshot]) -> Result<Vec<u8>, Failure> {
    encode_set(facts).map_err(|e| Failure::Io(format!("ep9c: link: {e}")))
}

/// The text of a `.facts` file.
pub fn text(path: &Path) -> Result<String, Failure> {
    Ok(read_facts(path)?.iter().map(FactSnapshot::dump).collect())
}

/// The facts of a file.
pub fn read_facts(path: &Path) -> Result<Vec<FactSnapshot>, Failure> {
    let at = path.display();
    let bytes =
        std::fs::read(path).map_err(|e| Failure::Io(format!("ep9c: cannot read {at}: {e}")))?;
    decode_set(&bytes).map_err(|e| Failure::Io(format!("ep9c: {at}: no facts of a run: {e}")))
}

/// Rule LK1.
fn read_unit(path: &Path, modes: FileModes, host: &HostInfo) -> Result<VerifiedUnit, Failure> {
    if path.extension().is_none_or(|e| e != "ep9u") {
        let text = build::read_text(path)?;
        return build::compile_unit(
            &path.display().to_string(),
            &text,
            modes.of(path),
            host,
            true,
        );
    }
    let bytes = std::fs::read(path)
        .map_err(|e| Failure::Io(format!("ep9c: cannot read {}: {e}", path.display())))?;
    let bad = |e: String| Failure::Compile(format!("ep9c: {}: {e}", path.display()));
    let code = unit_section(&bytes, SectionKind::Bytecode)
        .ok_or_else(|| bad("no bytecode section".into()))?;
    let mut unit = decode_unit(code).map_err(|e| bad(e.to_string()))?;
    if unit.source.is_none() {
        let text =
            unit_section(&bytes, SectionKind::Source).ok_or_else(|| bad("no source".into()))?;
        let text = String::from_utf8(text.to_vec()).map_err(|e| bad(e.to_string()))?;
        unit.source = Some(text.into());
    }
    verify(unit).map_err(|e| bad(e.to_string()))
}

/// The file of each module request (rule LK2).
fn requests(from: &Path, unit: &VerifiedUnit) -> Vec<Option<PathBuf>> {
    let Some(records) = &unit.module_records else {
        return Vec::new();
    };
    let dir = from.parent().unwrap_or(Path::new(""));
    let file = |s: String| {
        let near = s.starts_with("./") || s.starts_with("../") || s.starts_with('/');
        near.then(|| dir.join(s))
    };
    let text = |s| String::from_utf16_lossy(&unit.string(s).to_utf16());
    records
        .requested_modules
        .iter()
        .map(|r| file(text(r.specifier)))
        .collect()
}

/// One name for one file.
pub fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

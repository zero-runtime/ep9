//! Bytecode units (`.ep9u`) in the `ep9` binary (R40 W3-3; H35): one unit beside its file
//! (`ep9 --unit <u.ep9u> <file>`), the unit folder of a Rolldown build (`ep9 run --unit-dir <dir>
//! <file>`), and the compile counts of the bare engine (`--load-stats`).
//!
//! ```text
//!  read the unit file ─► ep9_unit::bunit::open ─► the unit's own source hash == the text?
//!     load, native-n/a ......... the unit runs: 0 compiles
//!     bytecode ................. the unit runs, its native part does not: a warning
//!     source, load-error, stale, missing
//!                                a warning, then the text is compiled as with no unit
//!                                (ep9 --unit-strict: one line and exit 1)
//! ```
//!
//! The text of the file is always read, and the unit's own hash decides (`bunit::stale_reason`), never
//! the `sha256` of units.json. That finds a unit of another text, not a bad author: a unit is trusted
//! code, as a native addon is (H35), and it can hold the bytecode of any program. The usage texts say
//! so: give only units that you built. `ep9c build --bytecode` writes a unit;
//! `tools/rolldown-plugin-ep9` writes the folder and its units.json (version 1, its README). This
//! file writes nothing. A unit is opened only from a canonical path below the canonical unit
//! folder, so no name and no link in the folder reaches another place.

use std::collections::HashMap;
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ep9_bytecode::{CodeKind, EvalContext, FunctionCtorKind, VerifiedUnit, unit_flags};
use ep9_frontend::{CodegenError, CompileOptions, SourceOpts};
use ep9_rt::load::{self, Asked, Compile, Outcome, UnitSource};
use ep9_unit::bunit::{self, Opened};
use ep9_unit::{HostInfo, UnitHeader, Verdict};
use ep9_vm::{CompileResult, CompilerHooks};
use serde_json::Value;

use crate::args::{Options, Source};
use crate::run;

/// The part of the usage text for the flags of this file (after `args::USAGE`).
pub const USAGE: &str = "\
bytecode units (`ep9c build --bytecode` makes one):
  --unit <u.ep9u>      run <file.js> from its unit, with no compile, if the unit was made from the
                       same text and flags by an ep9c of this build; else a warning and a compile.
                       A unit is code, as a native addon is: give only a unit that you built
  --unit-strict        with --unit: a unit that is not used in full is an error (exit 1)
  --load-stats         print the counts of the compiles and the units to stderr at the end
";

/// The flags of this file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    /// `--unit`: the unit of the source file.
    pub file: Option<PathBuf>,
    /// `--unit-strict`.
    pub strict: bool,
    /// `--load-stats`.
    pub stats: bool,
}

impl Flags {
    /// What does not go together (a usage error).
    pub fn check(&self, source: &Source) -> Result<(), String> {
        match (&self.file, source) {
            (Some(_), Source::Eval(_)) => Err("--unit needs a file: -e code has no unit".into()),
            (None, _) if self.strict => Err("--unit-strict needs --unit".into()),
            _ => Ok(()),
        }
    }
}

/// The value of `--unit`.
pub fn unit_file(v: &str) -> Result<Option<PathBuf>, String> {
    if v.is_empty() {
        return Err("--unit needs a file name".into());
    }
    Ok(Some(PathBuf::from(v)))
}

// ---- the bare engine: ep9 --unit, --load-stats ---------------------------------------------------

/// The unit that `ep9 <file>` runs: the unit of `--unit` if it can be used, else the compile of
/// `source`. An error is the exit status; its text is written.
pub fn entry(
    opts: &Options,
    file: &str,
    source: &str,
    source_opts: SourceOpts,
) -> Result<VerifiedUnit, u8> {
    if let Some(path) = &opts.unit.file {
        let flags = if opts.module {
            MODULE_FLAGS
        } else if opts.strict {
            CodeKind::Script as u32 | unit_flags::STRICT
        } else {
            CodeKind::Script as u32
        };
        let asked = open_unit(path.display().to_string(), read(path), source, flags);
        load::note(&asked.file, asked.outcome);
        if let Some(warning) = asked.warning(file) {
            if opts.unit.strict {
                eprintln!(
                    "ep9: {}: the unit is not used in full ({}: {}; --unit-strict)",
                    asked.file,
                    asked.outcome.name(),
                    asked.reason
                );
                return Err(run::EXIT_JS_ERROR);
            }
            eprintln!("{warning}");
        }
        if let Some(unit) = asked.unit {
            return Ok(unit);
        }
    }
    load::count(match opts.source {
        Source::File(_) => Compile::File,
        Source::Eval(_) => Compile::Text,
    });
    ep9_frontend::compile(source, source_opts, CompileOptions::default()).map_err(|e| {
        eprintln!("{}", run::compile_error_text(file, &e));
        if matches!(e, CodegenError::Internal(_)) {
            run::EXIT_INTERNAL
        } else {
            run::EXIT_JS_ERROR
        }
    })
}

/// The compile of an imported module file of the bare engine.
pub fn compile_module(source: &str) -> Result<VerifiedUnit, CodegenError> {
    load::count(Compile::File);
    ep9_frontend::compile(source, SourceOpts::module(), CompileOptions::default())
}

/// Runs `run`, then prints the `--load-stats` block of this thread if the flag is set.
pub fn with_stats(flags: &Flags, run: impl FnOnce() -> u8) -> u8 {
    let status = run();
    if flags.stats {
        let _ = std::io::stdout().flush();
        eprintln!("{}", load::stats_text(false));
    }
    status
}

/// `run::COMPILER` with each compile counted: the string compiles of the bare engine.
pub static COMPILER: CompilerHooks = CompilerHooks {
    compile_eval: counted_eval,
    compile_function: counted_function,
    compile_script: counted_script,
};

fn counted_eval(source: &str, ctx: &EvalContext) -> CompileResult {
    load::count(Compile::Text);
    (run::COMPILER.compile_eval)(source, ctx)
}

fn counted_function(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult {
    load::count(Compile::Text);
    (run::COMPILER.compile_function)(kind, params, body)
}

fn counted_script(source: &str) -> CompileResult {
    load::count(Compile::Text);
    (run::COMPILER.compile_script)(source)
}

// ---- one unit file -------------------------------------------------------------------------------

/// The flags of an ES module (module code is strict).
const MODULE_FLAGS: u32 = CodeKind::Module as u32 | unit_flags::STRICT;

/// The biggest unit file that is read (1 GiB). A unit is about 3 times its text.
const MAX_UNIT: u64 = 1 << 30;

/// The biggest units.json that is read (16 MiB: about 40,000 chunks).
const MAX_INDEX: u64 = 16 << 20;

/// This build on this CPU. It is read one time, here (a1-design.md B-1).
fn host() -> &'static HostInfo {
    static HOST: OnceLock<HostInfo> = OnceLock::new();
    HOST.get_or_init(HostInfo::current)
}

/// Why a unit file gives no bytes.
type NoBytes = (Outcome, String);

/// The bytes of the unit file `path`.
fn read(path: &Path) -> Result<Vec<u8>, NoBytes> {
    read_file(path, MAX_UNIT).map_err(|e| match e.kind() {
        ErrorKind::NotFound => (Outcome::Missing, "there is no unit file".into()),
        _ => (
            Outcome::LoadError,
            format!("the unit file cannot be read: {e}"),
        ),
    })
}

/// The bytes of the regular file `path` (a pipe or a device is not opened), at most `max`.
fn read_file(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    if !std::fs::metadata(path)?.is_file() {
        return Err(std::io::Error::other("it is not a file"));
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path)?;
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(std::io::Error::other(format!(
            "it has more than {max} bytes"
        )));
    }
    Ok(bytes)
}

/// Opens the unit `bytes` for the text `text` with the flags `flags`. `file`: the name in the
/// answer.
fn open_unit(file: String, bytes: Result<Vec<u8>, NoBytes>, text: &str, flags: u32) -> Asked {
    let refused = |outcome, reason| Asked {
        file: file.clone(),
        outcome,
        reason,
        unit: None,
    };
    let bytes = match bytes {
        Ok(b) => b,
        Err((outcome, reason)) => return refused(outcome, reason),
    };
    let (outcome, verdict, unit) = match bunit::open(&bytes, host()) {
        Opened::Load(unit) => (Outcome::Load, Verdict::Load, unit),
        Opened::NativeNa { unit, verdict } => (Outcome::NativeNa, verdict, unit),
        Opened::Bytecode { unit, verdict } => (Outcome::Bytecode, verdict, unit),
        Opened::Source { verdict, .. } => {
            return refused(Outcome::Source, source_reason(&verdict, &bytes));
        }
        Opened::LoadError(e) => return refused(Outcome::LoadError, e.to_string()),
    };
    if let Some(reason) = bunit::stale_reason(unit.unit(), text, flags) {
        return refused(Outcome::Stale, reason.into());
    }
    let reason = match (outcome, &verdict) {
        (Outcome::Load, _) => String::new(),
        (_, Verdict::Load) => "this ep9 runs no native code of a unit".into(),
        (_, v) => {
            let v = v.to_string();
            v.strip_prefix("bytecode: ").unwrap_or(&v).to_string()
        }
    };
    Asked {
        file,
        outcome,
        reason,
        unit: Some(unit),
    }
}

/// The reason of a `source` outcome; another engine build gives the 2 build ids.
fn source_reason(verdict: &Verdict, bytes: &[u8]) -> String {
    let hex = |id: &[u8]| id.iter().map(|b| format!("{b:02x}")).collect::<String>();
    match (verdict, UnitHeader::decode(bytes)) {
        (Verdict::BuildId, Ok(h)) => format!(
            "engine build id {}, this ep9 has {}",
            hex(&h.engine_build_id),
            hex(&host().engine_build_id)
        ),
        _ => {
            let v = verdict.to_string();
            v.strip_prefix("source: ").unwrap_or(&v).to_string()
        }
    }
}

// ---- a unit folder -------------------------------------------------------------------------------

/// The index file of a unit folder.
const UNITS_JSON: &str = "units.json";

/// A unit folder whose units.json was read ([`open_folder`]).
struct Folder {
    /// The canonical path of the folder.
    root: PathBuf,
    /// The listed files, by [`load::real_path`].
    files: HashMap<PathBuf, Entry>,
}

/// One entry of units.json: the name of the chunk file, and the name of its unit in the folder
/// (`None`: the build made no unit).
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    file: String,
    unit: Option<String>,
}

/// units.json, version 1.
#[derive(Debug, PartialEq, Eq)]
struct Index {
    /// How many folders the build directory is above the unit folder (the `..` parts of `root`).
    up: usize,
    units: Vec<Entry>,
}

/// Opens the unit folder `dir` (`Front::units` of `ep9 run`). It reads units.json only; a unit is
/// read when the loader asks for its file.
pub fn open_folder(dir: &Path) -> Result<Box<dyn UnitSource>, String> {
    let root = std::fs::canonicalize(dir).map_err(|e| format!("the folder does not open: {e}"))?;
    let index = inside(&root, UNITS_JSON)
        .and_then(|p| read_file(&p, MAX_INDEX))
        .map_err(|e| format!("{UNITS_JSON} cannot be read: {e}"))?;
    let index = parse_index(&index).map_err(|e| format!("{UNITS_JSON}: {e}"))?;
    let Some(build) = root.ancestors().nth(index.up) else {
        return Err(format!("{UNITS_JSON}: root has too many .. parts"));
    };
    let listed = index.units.len();
    let mut files = HashMap::new();
    for entry in index.units {
        // A file that is not there is never asked for. Two names of one file: the first one stays
        // (the hash of the unit decides in each case).
        if let Ok(path) = load::real_path(&join(build, &entry.file)) {
            files.entry(path).or_insert(entry);
        }
    }
    // The folder is not beside its build any more: say so, or each file compiles with no word.
    if files.is_empty() && listed > 0 {
        return Err(format!(
            "{UNITS_JSON}: none of the {listed} listed files is below {}",
            build.display()
        ));
    }
    Ok(Box::new(Folder { root, files }))
}

impl UnitSource for Folder {
    fn name(&self, path: &Path) -> Option<&str> {
        self.files.get(path).map(|e| e.file.as_str())
    }

    fn open(&self, path: &Path, text: &str) -> Option<Asked> {
        let entry = self.files.get(path)?;
        let bytes = match &entry.unit {
            None => Err((Outcome::Missing, "the build made no unit for it".into())),
            Some(unit) => match inside(&self.root, unit) {
                Ok(p) => read(&p),
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    Err((Outcome::Missing, "there is no unit file".into()))
                }
                Err(e) => Err((
                    Outcome::LoadError,
                    format!("the unit file cannot be read: {e}"),
                )),
            },
        };
        Some(open_unit(entry.file.clone(), bytes, text, MODULE_FLAGS))
    }
}

/// `dir` and the parts of the `/` name `name` ([`bad_name`] passed it).
fn join(dir: &Path, name: &str) -> PathBuf {
    let mut p = dir.to_path_buf();
    p.extend(name.split('/'));
    p
}

/// The canonical path of the file `name` of the folder `root` (a canonical path). An error when a
/// link leads out of the folder: nothing outside it is opened.
fn inside(root: &Path, name: &str) -> std::io::Result<PathBuf> {
    let path = std::fs::canonicalize(join(root, name))?;
    if path.starts_with(root) {
        Ok(path)
    } else {
        Err(std::io::Error::other("a link leads out of the unit folder"))
    }
}

/// True for `c:` and `c:x`, a path with a drive on Windows.
fn has_drive(part: &str) -> bool {
    let b = part.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// Why `name` is no relative path of `/` parts: the rule of `badRelPath` of
/// `tools/rolldown-plugin-ep9/lib/units.mjs` on every host, and 1 more on Windows: no part has a
/// drive, since a push of `c:x` there drops the path before it (`PathBuf::push`).
fn bad_name(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("is empty")
    } else if name.contains('\0') {
        Some("has a NUL character")
    } else if name.contains('\\') {
        Some("has a backslash")
    } else if name.starts_with('/') || has_drive(name) {
        Some("is an absolute path")
    } else if cfg!(windows) && name.split('/').any(has_drive) {
        Some("has a part with a drive")
    } else if name.split('/').any(|p| matches!(p, "" | "." | "..")) {
        Some("has an empty, . or .. part")
    } else {
        None
    }
}

/// Reads units.json, version 1. One bad value refuses the whole file. Unknown keys are passed over,
/// and so are the keys that this reader does not use (`sha256`, `entry`, `imports`,
/// `dynamicImports`).
fn parse_index(bytes: &[u8]) -> Result<Index, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("no JSON: {e}"))?;
    if v.get("format").and_then(Value::as_str) != Some("ep9-units") {
        return Err("its format is not \"ep9-units\"".into());
    }
    match v.get("version").and_then(Value::as_u64) {
        Some(1) => {}
        Some(n) => return Err(format!("version {n}, this ep9 reads version 1")),
        None => return Err("it has no version".into()),
    }
    if v.get("goal").and_then(Value::as_str) != Some("module") {
        return Err("its goal is not \"module\"".into());
    }
    let root = v.get("root").and_then(Value::as_str).unwrap_or("");
    if !root.split('/').all(|p| p == "..") {
        return Err("its root has a part that is not ..".into());
    }
    let Some(list) = v.get("units").and_then(Value::as_array) else {
        return Err("it has no units list".into());
    };
    let name = |i: usize, key: &str, v: &str| match bad_name(v) {
        None => Ok(v.to_string()),
        Some(why) => Err(format!("{key} of entry {i} {why}")),
    };
    let mut units = Vec::with_capacity(list.len());
    for (i, e) in list.iter().enumerate() {
        let file = match e.get("file") {
            Some(Value::String(s)) => name(i, "file", s)?,
            _ => return Err(format!("entry {i} has no file name")),
        };
        let unit = match e.get("unit") {
            Some(Value::String(s)) => Some(name(i, "unit", s)?),
            Some(Value::Null) => None,
            _ => return Err(format!("entry {i} has no unit name")),
        };
        units.push(Entry { file, unit });
    }
    Ok(Index {
        up: root.split('/').count(),
        units,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"{ "format": "ep9-units", "version": 1, "goal": "module", "root": "../..",
        "units": [
            { "file": "a.js", "unit": "a.js.ep9u", "sha256": "x", "entry": true, "imports": [] },
            { "file": "chunks/b.js", "unit": null, "later": 1 }
        ] }"#;

    #[test]
    fn units_json_version_1() {
        let want = Index {
            up: 2,
            units: vec![
                Entry {
                    file: "a.js".into(),
                    unit: Some("a.js.ep9u".into()),
                },
                Entry {
                    file: "chunks/b.js".into(),
                    unit: None,
                },
            ],
        };
        assert_eq!(parse_index(GOOD.as_bytes()), Ok(want));
        // CRLF line ends are JSON white space.
        let crlf = GOOD.replace('\n', "\r\n");
        assert!(parse_index(crlf.as_bytes()).is_ok());
    }

    #[test]
    fn a_bad_units_json_is_refused_as_a_whole() {
        for (from, to, why) in [
            ("{ \"format\"", "\"format\"", "no JSON: "),
            ("ep9-units", "other", "format"),
            ("\"version\": 1", "\"version\": 2", "version 2, "),
            ("\"version\": 1", "\"version\": \"1\"", "no version"),
            ("\"goal\": \"module\"", "\"goal\": \"script\"", "goal"),
            ("\"../..\"", "\"../x\"", "root"),
            ("\"../..\"", "\"\"", "root"),
            ("\"../..\"", "\"/\"", "root"),
            ("\"units\"", "\"unit\"", "no units list"),
            (
                "\"file\": \"a.js\"",
                "\"file\": 1",
                "entry 0 has no file name",
            ),
            ("\"unit\": null, ", "", "entry 1 has no unit name"),
            ("\"a.js\"", "\"../a.js\"", "file of entry 0 has an empty"),
            ("\"a.js.ep9u\"", "\"/a\"", "unit of entry 0 is an absolute"),
        ] {
            let text = GOOD.replacen(from, to, 1);
            assert_ne!(text, GOOD, "{from}");
            let e = parse_index(text.as_bytes()).expect_err(to);
            assert!(e.contains(why), "{to}: {e}");
        }
        for text in ["", "null", "[]", "\"ep9-units\"", "\u{feff}{}"] {
            assert!(parse_index(text.as_bytes()).is_err(), "{text:?}");
        }
        assert!(parse_index(b"\xff").is_err());
        // Deep nesting is an error of the JSON reader, not a stack overflow.
        assert!(parse_index("[".repeat(1 << 20).as_bytes()).is_err());
    }

    #[test]
    fn names_are_relative_paths_of_slash_parts() {
        for good in ["a.js", "chunks/a.js", "..a", "a..", "a b/ü.js", "1:x"] {
            assert_eq!(bad_name(good), None, "{good:?}");
        }
        for bad in [
            "", "/a", "//srv/a", "C:/a", "c:a", "a\\b", "..\\a", "a\0", "a//b", "a/", "./a", "..",
            "../a", "a/../b", "a/..",
        ] {
            assert!(bad_name(bad).is_some(), "{bad:?}");
        }
        // A drive in a later part: on Windows `join` would leave the folder. Elsewhere it is a name.
        for drive in ["chunks/c:x.js", "chunks/C:", "a/b/c:/d"] {
            assert_eq!(bad_name(drive).is_some(), cfg!(windows), "{drive:?}");
        }
    }

    #[test]
    fn flags_that_do_not_go_together() {
        let file = Source::File("a.js".into());
        let eval = Source::Eval("1".into());
        let unit = Flags {
            file: Some("a.ep9u".into()),
            ..Flags::default()
        };
        assert_eq!(unit.check(&file), Ok(()));
        assert!(unit.check(&eval).is_err());
        let strict = Flags {
            strict: true,
            ..Flags::default()
        };
        assert!(strict.check(&file).is_err());
        let both = Flags {
            strict: true,
            ..unit
        };
        assert_eq!(both.check(&file), Ok(()));
        assert_eq!(Flags::default().check(&eval), Ok(()));
    }
}

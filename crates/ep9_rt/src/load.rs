//! Where the code of a module file comes from: the bytecode units of a binary, the compile counts
//! and the `--load-stats` text (R40 W3-3).
//!
//! ```text
//!  the text of an ES module FILE (the entry in runtime.rs, the load hook in module/mod.rs)
//!    ask(path, text) ─► the unit source of the run ([`UnitSource`]; RuntimeOptions::units)
//!         not listed ─────────────► None: the compile of before, no line
//!         Asked { outcome, unit } ─► take(): one stats line, at most one warning for the file,
//!                                    then the unit, or None: the compile of before
//! ```
//!
//! `ep9_rt` opens no unit: it has no edge to `ep9_unit` (H40 rule A-2; rt-guards DEPS). The binary
//! gives the opener as a plain function pointer, so the front and the options stay plain data; the
//! body of `ep9 run --unit-dir` is in `crates/ep9_cli/src/units.rs`. Never asked: a CommonJS text
//! (its compile is of the wrapper text with a completion value: no unit has that form), the
//! facades, the boot script, the entry wrapper, `node:vm`, eval and `-e` text.
//!
//! The counts and the names are plain data in a thread-local (no JS value, rule G-1). The bare
//! engine of `ep9 <file>` uses the same counts and the same text.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use ep9_bytecode::VerifiedUnit;

use crate::state::{self, Out};

// ---- the unit source -----------------------------------------------------------------------------

/// The bytecode units of a run. It answers for the files of its index only.
pub trait UnitSource {
    /// The name that the index gives the file `path` (a [`real_path`]); `None`: not listed.
    fn name(&self, path: &Path) -> Option<&str>;

    /// Opens the unit of the file `path` (a [`real_path`]) for `text`, the text that the file has
    /// now, as an ES module; `None`: not listed. It runs no JS and never panics.
    fn open(&self, path: &Path, text: &str) -> Option<Asked>;
}

/// Opens a unit folder. An error is the reason of the one warning line: the run then compiles
/// every file.
pub type OpenUnits = fn(&Path) -> Result<Box<dyn UnitSource>, String>;

/// `RuntimeOptions::units`: the unit folder of a run and what opens it.
#[derive(Clone, Debug)]
pub struct UnitFolder {
    /// The folder as the caller names it; a relative one starts as a relative entry path does.
    pub dir: PathBuf,
    pub open: OpenUnits,
}

/// What became of a unit that was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The unit runs.
    Load,
    /// The unit runs; it has no native part, so a difference of a native contract drops nothing.
    NativeNa,
    /// The unit runs; its native part is not used.
    Bytecode,
    /// A unit of another engine build or bytecode ABI.
    Source,
    /// A damaged unit: no part of it is used.
    LoadError,
    /// The text of the file, or the flags, are not those of the unit.
    Stale,
    /// The index names the file, but there is no unit.
    Missing,
    /// The index names the file, but it runs as CommonJS or as a classic script.
    NotAModule,
}

impl Outcome {
    /// The word of the stats lines and the warnings.
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Load => "load",
            Outcome::NativeNa => "native-n/a",
            Outcome::Bytecode => "bytecode",
            Outcome::Source => "source",
            Outcome::LoadError => "load-error",
            Outcome::Stale => "stale",
            Outcome::Missing => "missing",
            Outcome::NotAModule => "not-a-module",
        }
    }

    /// Every part of the unit is used: no warning.
    pub fn is_full(self) -> bool {
        matches!(self, Outcome::Load | Outcome::NativeNa)
    }
}

/// The answer for one file.
#[derive(Debug)]
pub struct Asked {
    /// The file as the index names it.
    pub file: String,
    pub outcome: Outcome,
    /// Why the unit, or its native part, is not used; empty for a full load.
    pub reason: String,
    /// The unit, for the outcomes that run it.
    pub unit: Option<VerifiedUnit>,
}

impl Asked {
    /// The warning for the file shown as `file`; `None` when every part of the unit is used.
    pub fn warning(&self, file: &str) -> Option<String> {
        let (outcome, reason) = (self.outcome.name(), &self.reason);
        if self.outcome.is_full() {
            None
        } else if self.unit.is_some() {
            Some(format!(
                "warning: {file}: native part of the unit not used ({outcome}: {reason})"
            ))
        } else {
            Some(format!(
                "warning: {file}: bytecode unit not used ({outcome}: {reason}); compiled from its text"
            ))
        }
    }

    /// True when the unit can be used and has an `import` or `export` entry. The text then has a
    /// static `import` or `export` statement (BytecodeGen writes the entries for those only), so it
    /// is an ES module by node's syntax detection too: it never compiles as CommonJS.
    pub(crate) fn proves_module(&self) -> bool {
        let records = self.unit.as_ref().map(|u| &u.unit().module_records);
        records.and_then(Option::as_ref).is_some_and(|m| {
            !(m.requested_modules.is_empty()
                && m.import_entries.is_empty()
                && m.local_export_entries.is_empty()
                && m.indirect_export_entries.is_empty()
                && m.star_export_entries.is_empty())
        })
    }

    /// Reports the answer (a stats line, a warning); gives the unit if it can be used.
    pub(crate) fn take(self) -> Option<VerifiedUnit> {
        if let Some(rt) = state::current() {
            rt.units.report(&self, &rt.out);
        }
        self.unit
    }

    /// The same file, but it runs as CommonJS or as a classic script: reported, no unit.
    pub(crate) fn refuse(self) {
        not_a_module(self.file).take();
    }
}

fn not_a_module(file: String) -> Asked {
    Asked {
        file,
        outcome: Outcome::NotAModule,
        reason: "the file does not run as an ES module".to_string(),
        unit: None,
    }
}

/// The canonical path of `path` in the form of the module names: no link in it and, on Windows, no
/// `\\?\` prefix. The keys of a unit source have this form.
pub fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(crate::module::plain)
}

/// Asks the unit source of the runtime for the unit of the ES module file `path` with the text
/// `text`. The answer is not reported before [`Asked::take`] or [`Asked::refuse`].
pub(crate) fn ask(path: &Path, text: &str) -> Option<Asked> {
    let rt = state::current()?;
    let source = rt.units.source.borrow();
    source.as_ref()?.open(path, text)
}

/// Reports the file `path` if the index names it: it runs as CommonJS or as a classic script.
pub(crate) fn refuse(path: &Path) {
    let Some(rt) = state::current() else {
        return;
    };
    let name = match &*rt.units.source.borrow() {
        Some(source) => source.name(path).map(str::to_string),
        None => None,
    };
    if let Some(name) = name {
        not_a_module(name).take();
    }
}

// ---- the counts ----------------------------------------------------------------------------------

/// What a run of the front end reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compile {
    /// The text of a file: a compile, and each syntax check of node's detection.
    File,
    /// A string of the program: eval, the Function family, a run-time script, `node:vm`, `-e`.
    Text,
    /// A text inside the binary: the boot script, the entry wrapper, the facades, the JS files of
    /// the runtime.
    Host,
}

/// The front-end runs of this thread since [`reset`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub files: u64,
    pub strings: u64,
    pub host: u64,
}

struct Log {
    counts: Counts,
    /// Each unit asked for: the name and the outcome, each pair once (a second realm asks again).
    units: Vec<(String, Outcome)>,
}

thread_local! {
    static LOG: RefCell<Log> = const {
        RefCell::new(Log { counts: Counts { files: 0, strings: 0, host: 0 }, units: Vec::new() })
    };
}

/// Sets the counts of this thread to 0 (the start of a run).
pub fn reset() {
    LOG.with(|l| {
        let mut l = l.borrow_mut();
        l.counts = Counts::default();
        l.units.clear();
    });
}

/// The counts of this thread.
pub fn counts() -> Counts {
    LOG.with(|l| l.borrow().counts)
}

/// Counts one run of the front end; call it before the run.
pub fn count(what: Compile) {
    let files = LOG.with(|l| {
        let c = &mut l.borrow_mut().counts;
        match what {
            Compile::File => c.files += 1,
            Compile::Text => c.strings += 1,
            Compile::Host => c.host += 1,
        }
        c.files
    });
    if what == Compile::File
        && let Some(rt) = state::current()
    {
        rt.units.late_line(&rt.out, || compiles_line(files));
    }
}

/// Notes the outcome of the unit `name`; false when this pair is noted already.
pub fn note(name: &str, outcome: Outcome) -> bool {
    LOG.with(|l| {
        let units = &mut l.borrow_mut().units;
        let new = !units.iter().any(|(n, o)| n == name && *o == outcome);
        if new {
            units.push((name.to_string(), outcome));
        }
        new
    })
}

fn compiles_line(n: u64) -> String {
    format!("load-stats: compiles {n}")
}

fn units_line(n: usize) -> String {
    format!("load-stats: units {n}")
}

fn unit_line(name: &str, outcome: Outcome) -> String {
    format!("load-stats: unit {} {name}", outcome.name())
}

/// The `--load-stats` block of this thread, with no newline at its end. The text is stable: one
/// `load-stats: <key> <value>` per line, no times; a reader takes the last value of a key. `host`:
/// with the count of the texts inside the binary (the runtime only: the bare engine has none).
pub fn stats_text(host: bool) -> String {
    LOG.with(|l| {
        let l = l.borrow();
        let mut lines = vec![
            compiles_line(l.counts.files),
            format!("load-stats: string-compiles {}", l.counts.strings),
        ];
        if host {
            lines.push(format!("load-stats: host-compiles {}", l.counts.host));
        }
        lines.push(units_line(l.units.len()));
        lines.extend(l.units.iter().map(|(n, o)| unit_line(n, *o)));
        lines.join("\n")
    })
}

// ---- the state of a runtime ----------------------------------------------------------------------

/// The unit source and the stats state of one runtime (`state.rs`, `Shared::units`).
#[derive(Default)]
pub(crate) struct Units {
    source: RefCell<Option<Box<dyn UnitSource>>>,
    /// The files that have their warning.
    warned: RefCell<Vec<String>>,
    /// `RuntimeOptions::load_stats`.
    stats: bool,
    /// The counts that the last block showed; `None` before the first one.
    shown: Cell<Option<(Counts, usize)>>,
}

impl Units {
    pub(crate) fn new(stats: bool) -> Units {
        Units {
            stats,
            ..Units::default()
        }
    }

    /// Opens the unit folder `dir` with `open`. A folder that does not open gives one warning; the
    /// run then compiles every file.
    pub(crate) fn open(&self, open: OpenUnits, dir: &Path, out: &Out) {
        match open(dir) {
            Ok(source) => *self.source.borrow_mut() = Some(source),
            Err(reason) => out.error_line(&format!(
                "warning: {}: bytecode units not used ({reason}); every file is compiled from its text",
                dir.display()
            )),
        }
    }

    /// The stats line and the warning of one answer.
    fn report(&self, asked: &Asked, out: &Out) {
        if note(&asked.file, asked.outcome) {
            let units = LOG.with(|l| l.borrow().units.len());
            self.late_line(out, || {
                format!(
                    "{}\n{}",
                    units_line(units),
                    unit_line(&asked.file, asked.outcome)
                )
            });
        }
        if let Some(line) = asked.warning(&asked.file) {
            let mut warned = self.warned.borrow_mut();
            if !warned.contains(&asked.file) {
                warned.push(asked.file.clone());
                out.error_line(&line);
            }
        }
    }

    /// A stats line of something that came after the first block goes out at once: a server ends by
    /// a signal, so it never gets to a last block.
    fn late_line(&self, out: &Out, line: impl FnOnce() -> String) {
        if self.stats && self.shown.get().is_some() {
            out.error_line(&line());
        }
    }

    /// Prints the stats block, if it is on and something changed since the last one.
    pub(crate) fn print_stats(&self, out: &Out) {
        if !self.stats {
            return;
        }
        let now = LOG.with(|l| {
            let l = l.borrow();
            (l.counts, l.units.len())
        });
        if self.shown.replace(Some(now)) != Some(now) {
            out.error_line(&stats_text(true));
        }
    }
}

// ---- the JS files of the runtime as units --------------------------------------------------------

/// One JS file of the runtime that the build of the binary compiled (`node::run_lib` runs it).
#[derive(Debug)]
pub struct HostUnit {
    /// The length of its text in bytes.
    pub source_len: usize,
    /// The unit as `CompiledUnit::to_bytes` writes it, with no source inside.
    pub bytes: &'static [u8],
}

static HOST_UNITS: std::sync::OnceLock<Vec<HostUnit>> = std::sync::OnceLock::new();

/// Gives the process the compiled JS files of the runtime, before the first runtime; a second call
/// changes nothing. A binary that never calls it (`ep9rt`) compiles the texts.
pub fn set_host_units(units: Vec<HostUnit>) {
    let _ = HOST_UNITS.set(units);
}

/// The unit of the embedded text `source`, equal to the one that a compile gives; `None`: compile
/// it. The unit passes every check of a unit from outside: its content hash and structure, the
/// source hash against `source`, and the verifier.
pub(crate) fn host_unit(source: &str) -> Option<VerifiedUnit> {
    unit_in(HOST_UNITS.get()?, source)
}

/// [`host_unit`] in the table `units`.
fn unit_in(units: &[HostUnit], source: &str) -> Option<VerifiedUnit> {
    let same_length = |u: &&HostUnit| u.source_len == source.len();
    units.iter().filter(same_length).find_map(|u| {
        let mut unit = ep9_bytecode::decode_unit(u.bytes).ok()?;
        unit.source = Some(source.into());
        ep9_bytecode::verify(unit).ok()
    })
}

#[cfg(test)]
mod tests;

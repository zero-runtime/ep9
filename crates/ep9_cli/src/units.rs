//! Bytecode units (`.ep9u`) in the `ep9` binary (R40 W3-3; H35): one unit beside its file
//! (`ep9 --unit <u.ep9u> <file>`), the unit folder of a Rolldown build (`ep9 run --unit-dir <dir>
//! <file>`), and the compile counts of the bare engine (`--load-stats`).
//!
//! ```text
//!  read the unit file ─► ep9_unit::bunit::open ─► the unit's own source == the text?
//!     load, native-n/a ......... the unit runs: 0 compiles. The native code of a unit runs too with
//!                                --jitless and with --hybrid; else, in an ep9 with a JIT: as `bytecode`
//!     bytecode ................. the unit runs, its native part does not: a warning
//!     source, load-error, stale, missing
//!                                a warning, then the text is compiled as with no unit
//!                                (ep9 --unit-strict: one line and exit 1)
//! ```
//!
//! The text of the file is always read, and the unit's own source decides (`bunit::stale_reason`), never
//! the `sha256` of units.json. That finds a unit of another text, not a bad author: a unit is trusted
//! code, as a native addon is (H35), and it can hold the bytecode of any program. The usage texts say
//! so: give only units that you built. `ep9c build --bytecode` writes a unit;
//! `tools/rolldown-plugin-ep9` writes the folder and its units.json (version 1, its README). This
//! file writes nothing. A unit is opened only from a path of real folders below the canonical unit
//! folder, or from its canonical path when that is below the folder too, so no name and no link in the
//! folder reaches another place.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use ep9_bytecode::{CodeKind, EvalContext, FunctionCtorKind, VerifiedUnit, unit_flags};
use ep9_frontend::{CodegenError, CompileOptions, FileKind, SourceOpts};
use ep9_rt::load::{self, Asked, Compile, FileCode, Form, Outcome, UnitSource};
use ep9_unit::bunit::{self, Opened};
use ep9_unit::{HostInfo, UnitHeader, Verdict};
use ep9_vm::{CompileResult, CompilerHooks, Isolate};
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
    // The SHA-256 body of the CPU, before the first hash of a text or a unit: the isolate is made
    // later (`run.rs`).
    ep9_vm::prepare_process();
    if let Some(path) = &opts.unit.file {
        let flags = if opts.module {
            MODULE_FLAGS
        } else if opts.strict {
            CodeKind::Script as u32 | unit_flags::STRICT
        } else {
            CodeKind::Script as u32
        };
        let asked = open_unit(
            path.display().to_string(),
            read(path),
            source,
            Want::Js(flags),
        );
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
            if let Some(code) = asked.native {
                code.offer();
            }
            return Ok(unit);
        }
    }
    let compile = || ep9_frontend::compile(source, source_opts, CompileOptions::default());
    let unit = match &opts.source {
        Source::File(path) => {
            let strict = opts.strict;
            let script = Form::Script { strict };
            let form = if opts.module { Form::Module } else { script };
            let code = FileCode {
                form,
                types: None,
                text: source,
            };
            let path = load::code_cache_is_on().then(|| std::path::absolute(path).ok());
            let name = path
                .flatten()
                .map_or(String::new(), |p| p.display().to_string());
            load::file_code(&name, code, || match form {
                Form::Module => ep9_frontend::compile_file(source, FileKind::Module),
                _ if strict => compile(),
                _ => ep9_frontend::compile_file(source, FileKind::Script),
            })
        }
        Source::Eval(_) => {
            load::count(Compile::Text);
            if opts.module {
                ep9_frontend::compile_file(source, FileKind::Module)
            } else {
                compile()
            }
        }
    };
    unit.map_err(|e| {
        eprintln!("{}", run::compile_error_text(file, &e));
        if matches!(e, CodegenError::Internal(_)) {
            run::EXIT_INTERNAL
        } else {
            run::EXIT_JS_ERROR
        }
    })
}

/// The unit of the module file `name` that the bare engine imports.
pub fn compile_module(name: &str, source: &str) -> Result<VerifiedUnit, CodegenError> {
    let code = FileCode {
        form: Form::Module,
        types: None,
        text: source,
    };
    load::file_code(name, code, || {
        ep9_frontend::compile_file(source, FileKind::Module)
    })
}

/// Runs `run`, then prints the `--load-stats` block of this thread if the flag is set.
pub fn with_stats(flags: &Flags, run: impl FnOnce() -> u8) -> u8 {
    let status = run();
    let _ = std::io::stdout().flush();
    load::finish_code_cache();
    if flags.stats {
        eprintln!("{}", load::stats_text(false));
    }
    status
}

/// Notes the counts of the native unit code of `isolate` for `--load-stats`.
pub fn note_native(isolate: &mut Isolate) {
    let counts = isolate.with_cx(|cx| Ok(cx.unit_code_counts()));
    load::note_native(&counts.unwrap_or_default());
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
    read_file(path, MAX_UNIT).map_err(no_bytes)
}

/// Why the file of a unit gives no bytes.
fn no_bytes(e: std::io::Error) -> NoBytes {
    match e.kind() {
        ErrorKind::NotFound => (Outcome::Missing, "there is no unit file".into()),
        _ => (
            Outcome::LoadError,
            format!("the unit file cannot be read: {e}"),
        ),
    }
}

/// The bytes of the regular file `path` (a pipe or a device is not opened), at most `max`.
fn read_file(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    read_regular(path, &std::fs::metadata(path)?, max)
}

/// [`read_file`] with the metadata `meta` of the file. Its length is the first size of the buffer;
/// the file can have another length by now, and the bytes that are read count.
fn read_regular(path: &Path, meta: &std::fs::Metadata, max: u64) -> std::io::Result<Vec<u8>> {
    if !meta.is_file() {
        return Err(std::io::Error::other("it is not a file"));
    }
    // 1 byte more, so the read that finds the end needs no bigger buffer.
    let mut bytes = Vec::with_capacity(meta.len().min(max) as usize + 1);
    let file = std::fs::File::open(path)?;
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(std::io::Error::other(format!(
            "it has more than {max} bytes"
        )));
    }
    Ok(bytes)
}

/// What the text of a file is for a unit.
#[derive(Clone, Copy)]
enum Want {
    /// JavaScript with these unit flags.
    Js(u32),
    /// A TypeScript module. The loader compares the options of its project (`Asked::take_for`).
    TypeScript,
}

/// Opens the unit `bytes` for the text `text`, which is `want`. `file`: the name in the answer.
fn open_unit(file: String, bytes: Result<Vec<u8>, NoBytes>, text: &str, want: Want) -> Asked {
    let refused = |outcome, reason| Asked {
        file: file.clone(),
        outcome,
        reason,
        unit: None,
        native: None,
    };
    let bytes = match bytes {
        Ok(b) => b,
        Err((outcome, reason)) => return refused(outcome, reason),
    };
    let mut native = None;
    let (opened, made_from) = bunit::open_with_text(&bytes, host());
    let (outcome, verdict, unit) = match opened {
        Opened::Load(unit) => (Outcome::Load, Verdict::Load, unit),
        Opened::Native { unit, native: part } if run::exec_options().preset().runs_unit_code() => {
            native = Some(part);
            (Outcome::Load, Verdict::Load, unit)
        }
        Opened::Native { unit, .. } => (Outcome::Bytecode, Verdict::Load, unit),
        Opened::NativeNa { unit, verdict } => (Outcome::NativeNa, verdict, unit),
        Opened::Bytecode { unit, verdict } => (Outcome::Bytecode, verdict, unit),
        Opened::Source { verdict, .. } => {
            return refused(Outcome::Source, source_reason(&verdict, &bytes));
        }
        Opened::LoadError(e) => return refused(Outcome::LoadError, e.to_string()),
    };
    let stale = match want {
        Want::Js(flags) => bunit::stale_reason(&unit, text, flags),
        Want::TypeScript => bunit::stale_typescript(&unit, made_from, text),
    };
    if let Some(reason) = stale {
        return refused(Outcome::Stale, reason.into());
    }
    let (native, outcome) = match native.map(|part| part.code(&unit)) {
        Some(None) => (None, Outcome::Bytecode),
        native => (native.flatten(), outcome),
    };
    let reason = match (outcome, &verdict) {
        (Outcome::Load, _) => String::new(),
        (_, Verdict::Load) if run::exec_options().preset().runs_unit_code() => {
            "its function table does not fit its text".into()
        }
        (_, Verdict::Load) => {
            "the native code of a unit runs with --jitless or --hybrid only".into()
        }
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
        native,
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
///
/// ```text
///  the file `path` (a real path) ─► its name below `build` is listed? ─► that entry, no system call
///                                     no ─► the listed files by their real paths (1 time, the
///                                           first time that it is needed) ─► the entry, or none
/// ```
///
/// The path of a file has no link in it, so the name below `build` names the same file. Only a listed
/// name that is a link, or that the file system writes in another way (case), needs the second step.
struct Folder {
    /// The canonical path of the folder.
    root: PathBuf,
    /// The build directory, in the form of [`load::real_path`].
    build: PathBuf,
    /// The entries of units.json, in its order.
    entries: Vec<Entry>,
    /// The place in `entries` of each listed name (the first one of a name that is there twice).
    names: HashMap<String, usize>,
    /// The place in `entries` of each listed file, by [`load::real_path`] (the first one of a file
    /// with two names). Made when a file is asked for that `names` does not have.
    files: OnceCell<HashMap<PathBuf, usize>>,
    /// The folders below `root` that are no link, and no folder on their way is one.
    dirs: RefCell<HashSet<PathBuf>>,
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
    // The folder is not beside its build any more: say so, or each file compiles with no word.
    let there = |e: &Entry| load::real_path(&join(build, &e.file)).is_ok();
    if !index.units.is_empty() && !index.units.iter().any(there) {
        return Err(format!(
            "{UNITS_JSON}: none of the {} listed files is below {}",
            index.units.len(),
            build.display()
        ));
    }
    let mut names = HashMap::with_capacity(index.units.len());
    for (i, entry) in index.units.iter().enumerate() {
        names.entry(entry.file.clone()).or_insert(i);
    }
    // `root` is canonical, so `build` is too; this only gives it the form of the real paths.
    let build = load::real_path(build).unwrap_or_else(|_| build.to_path_buf());
    Ok(Box::new(Folder {
        root,
        build,
        entries: index.units,
        names,
        files: OnceCell::new(),
        dirs: RefCell::new(HashSet::new()),
    }))
}

impl Folder {
    /// The entry of the file `path` (a [`load::real_path`]); `None`: not listed.
    fn entry(&self, path: &Path) -> Option<&Entry> {
        let name = path.strip_prefix(&self.build).ok().and_then(slash_name);
        let place = match name.and_then(|n| self.names.get(&n)) {
            Some(i) => i,
            None => self.files.get_or_init(|| self.real_files()).get(path)?,
        };
        Some(&self.entries[*place])
    }

    /// The listed files by their real paths. A file that is not there is never asked for. Two names
    /// of one file: the first one stays (the hash of the unit decides in each case).
    fn real_files(&self) -> HashMap<PathBuf, usize> {
        let mut files = HashMap::with_capacity(self.entries.len());
        for (i, entry) in self.entries.iter().enumerate() {
            if let Ok(path) = load::real_path(&join(&self.build, &entry.file)) {
                files.entry(path).or_insert(i);
            }
        }
        files
    }

    /// The bytes of the unit `name`. As [`inside`] and [`read`], but the canonical path of a unit is
    /// asked for only when a part of its name is a link: `root` is canonical and [`bad_name`] passed
    /// the name, so a path of real folders and a real file is inside `root`.
    fn read_unit(&self, name: &str) -> Result<Vec<u8>, NoBytes> {
        let path = join(&self.root, name);
        if self.no_link_on_the_way(name) {
            let meta = std::fs::symlink_metadata(&path).map_err(no_bytes)?;
            if !meta.is_symlink() {
                return read_regular(&path, &meta, MAX_UNIT).map_err(no_bytes);
            }
        }
        read(&inside(&self.root, name).map_err(no_bytes)?)
    }

    /// Whether each folder of the unit name `name` is a real folder. Each one is looked at once.
    fn no_link_on_the_way(&self, name: &str) -> bool {
        let mut dirs = self.dirs.borrow_mut();
        let mut dir = self.root.clone();
        let Some((folders, _)) = name.rsplit_once('/') else {
            return true;
        };
        folders.split('/').all(|part| {
            dir.push(part);
            dirs.contains(&dir)
                || (std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir())
                    && dirs.insert(dir.clone()))
        })
    }
}

impl UnitSource for Folder {
    fn files(&self) -> usize {
        self.entries.len()
    }

    fn name(&self, path: &Path) -> Option<&str> {
        self.entry(path).map(|e| e.file.as_str())
    }

    fn open(&self, path: &Path, text: &str) -> Option<Asked> {
        let entry = self.entry(path)?;
        let bytes = match &entry.unit {
            None => Err((Outcome::Missing, "the build made no unit for it".into())),
            Some(unit) => self.read_unit(unit),
        };
        let want = match load::is_typescript(path) {
            true => Want::TypeScript,
            false => Want::Js(MODULE_FLAGS),
        };
        Some(open_unit(entry.file.clone(), bytes, text, want))
    }
}

/// `dir` and the parts of the `/` name `name` ([`bad_name`] passed it).
fn join(dir: &Path, name: &str) -> PathBuf {
    let mut p = dir.to_path_buf();
    p.extend(name.split('/'));
    p
}

/// The `/` name of the relative path `path`: the form of the names of units.json. `None` for a path
/// with another part than plain names, or a name that is not UTF-8.
fn slash_name(path: &Path) -> Option<String> {
    let mut name = String::with_capacity(path.as_os_str().len());
    for part in path.components() {
        let Component::Normal(part) = part else {
            return None;
        };
        if !name.is_empty() {
            name.push('/');
        }
        name.push_str(part.to_str()?);
    }
    Some(name)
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

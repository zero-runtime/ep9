//! `ep9c build --bytecode` (a1-design.md sections 4.1 and 4.3): one bytecode unit (`.ep9u`) per
//! file.
//!
//! ```text
//!  read_text(file)                  not readable, not UTF-8 (row I5) ------------> Io (exit 2)
//!  unit_bytes(name, text, mode, host)
//!    compile_unit: ep9_frontend::compile(text, goal + strict, { build id: host's, embed_source: false }), or
//!                  ep9_frontend::compile_typescript(text, goal, TS flags, ..) for .ts, .mts and .cts
//!                                   a compile error: the text `ep9` prints ------> Compile (exit 1)
//!    with native code: crate::native::native_part(unit, request)
//!    ep9_unit::blob::write_unit(unit, text, host), with the native part
//!                                   over the size limits (row X9), ... ----------> Compile (exit 1)
//!  write_file(out, bytes)           a new temp file beside `out`, then a rename -> Io (exit 2)
//! ```

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ep9_bytecode::{TsFlags, VerifiedUnit};
use ep9_frontend::{CodegenError, CompileError, CompileOptions, Position, SourceOpts, Strictness};
use ep9_unit::HostInfo;
use ep9_unit::blob::write_unit_with;

use crate::native::{Counts, Native, Request, native_part};
use crate::{EXIT_COMPILE, EXIT_USAGE};

/// The goal of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    /// A script (sloppy unless `--strict` or a directive).
    Script,
    /// A module (always strict).
    Module,
}

impl Goal {
    /// The goal by the file name: `.mjs` and `.mts` are modules, any other name a script (a1-design.md
    /// 4.1; the runtime's own detection is in `ep9_rt`, which stage 1 does not link).
    pub fn of(path: &Path) -> Goal {
        if path.extension().is_some_and(|e| e == "mjs" || e == "mts") {
            Goal::Module
        } else {
            Goal::Script
        }
    }
}

/// Is `path` a TypeScript file (`.ts`, `.mts`, `.cts`)? The rule of the runtime
/// (`ep9_rt::load::is_typescript`).
pub fn is_typescript(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e == "ts" || e == "mts" || e == "cts")
}

/// Why a file gave no unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// A file that cannot be read, is not UTF-8, or cannot be written: exit 2.
    Io(String),
    /// A compile error or a unit the writer refuses: exit 1.
    Compile(String),
}

impl Failure {
    /// The exit status of the failure.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Io(_) => EXIT_USAGE,
            Self::Compile(_) => EXIT_COMPILE,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(m) | Self::Compile(m) => f.write_str(m),
        }
    }
}

/// The text of `path`: a file that cannot be read or is not UTF-8 is an [`Failure::Io`] (the
/// `ep9` lines and exit status for the same file).
pub fn read_text(path: &Path) -> Result<String, Failure> {
    let bytes = fs::read(path)
        .map_err(|e| Failure::Io(format!("ep9c: cannot read {}: {e}", path.display())))?;
    String::from_utf8(bytes).map_err(|_| {
        Failure::Io(format!(
            "ep9c: {}: the file is not valid UTF-8",
            path.display()
        ))
    })
}

/// How a file is compiled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileMode {
    /// Module or script.
    pub goal: Goal,
    /// A strict script.
    pub strict: bool,
    /// The text is TypeScript, with these options of its project.
    pub types: Option<TsFlags>,
}

impl FileMode {
    /// A sloppy script of JavaScript.
    pub const SCRIPT: FileMode = FileMode {
        goal: Goal::Script,
        strict: false,
        types: None,
    };
    /// A module of JavaScript.
    pub const MODULE: FileMode = FileMode {
        goal: Goal::Module,
        strict: false,
        types: None,
    };
}

/// What a command line says about its files.
#[derive(Clone, Copy, Debug, Default)]
pub struct FileModes {
    /// `--module`, `--script`; else by the name ([`Goal::of`]).
    pub goal: Option<Goal>,
    /// `--strict`.
    pub strict: bool,
    /// The options of a TypeScript file.
    pub types: TsFlags,
}

impl FileModes {
    /// How the file at `path` is compiled.
    pub fn of(&self, path: &Path) -> FileMode {
        FileMode {
            goal: self.goal.unwrap_or_else(|| Goal::of(path)),
            strict: self.strict,
            types: is_typescript(path).then_some(self.types),
        }
    }
}

/// The verified unit of `text`, compiled as `ep9` compiles the file. `embed`: with the source inside, so its
/// content hash is the one that the facts of a run name. A TypeScript unit always has its text inside: the one
/// without the types.
pub fn compile_unit(
    name: &str,
    text: &str,
    mode: FileMode,
    host: &HostInfo,
    embed: bool,
) -> Result<VerifiedUnit, Failure> {
    let options = CompileOptions {
        engine_build_id: host.engine_build_id,
        embed_source: embed || mode.types.is_some(),
    };
    let unit = match (mode.types, mode.goal) {
        (Some(_), Goal::Script) if mode.strict => {
            let text = format!("ep9c: {name}: --strict is not for a TypeScript script");
            return Err(Failure::Compile(text));
        }
        (Some(flags), goal) => {
            let goal = match goal {
                Goal::Script => ep9_frontend::Goal::Script,
                Goal::Module => ep9_frontend::Goal::Module,
            };
            ep9_frontend::compile_typescript(text, goal, flags, options)
        }
        (None, goal) => {
            let opts = match goal {
                Goal::Script if mode.strict => SourceOpts::script(Strictness::Strict),
                Goal::Script => SourceOpts::script(Strictness::Sloppy),
                Goal::Module => SourceOpts::module(),
            };
            ep9_frontend::compile(text, opts, options)
        }
    };
    unit.map_err(|e| Failure::Compile(compile_error_text(name, &e)))
}

/// The bytecode unit of `text` (the file `name`) for `host`: the front-end compile of the text
/// with no source inside, then the A1 writer (a `bytecode` and a `source` section). [`compile_unit`] has the one
/// compile call of `ep9c` for JavaScript; no eval or `Function()` string is ever compiled (KR-2). The unit of a
/// TypeScript file has the text without the types too (`write_unit`).
pub fn unit_bytes(
    name: &str,
    text: &str,
    mode: FileMode,
    host: &HostInfo,
) -> Result<Vec<u8>, Failure> {
    unit_bytes_with(name, text, mode, host, None).map(|(bytes, _)| bytes)
}

/// [`unit_bytes`]; with `native`, the unit also has native code ([`native_part`]), and the counts say
/// what went in.
pub fn unit_bytes_with(
    name: &str,
    text: &str,
    mode: FileMode,
    host: &HostInfo,
    native: Option<&Request<'_>>,
) -> Result<(Vec<u8>, Counts), Failure> {
    // The facts of a run and of the link step name the unit by its hash with the source in it. The file has one
    // copy of the source in each case (`write_unit_with`).
    let embed = native.is_some_and(|r| !r.facts.is_empty());
    let unit = compile_unit(name, text, mode, host, embed)?;
    let native = native.map_or_else(Native::default, |r| native_part(&unit, r));
    write_unit_with(&unit, text, host, Some(native.sections()))
        .map(|bytes| (bytes, native.counts))
        .map_err(|e| Failure::Compile(format!("ep9c: {name}: cannot write the unit: {e}")))
}

/// The temp names [`write_file`] tries after the first one when a name is taken.
const TEMP_TRIES: u32 = 8;

/// The counter in the temp names of this process.
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// The temp path number `n` of `out` (the file name `name`): `.<name>.<pid>.<n>.tmp` beside it.
fn temp_path(out: &Path, name: &OsStr, n: u64) -> PathBuf {
    let mut t = OsString::from(".");
    t.push(name);
    t.push(format!(".{}.{n}.tmp", std::process::id()));
    out.with_file_name(t)
}

/// Writes `bytes` to `out` through a temp file in the same directory and a rename, so a reader
/// sees the whole unit or the file that was there before, never a part.
///
/// The temp file is a new file (`create_new`: never an existing file, never through a link at
/// the name). A name that is taken (another writer's file or link, for example a writer in
/// another pid space) is never opened or removed: the next name, at most 8 more (`TEMP_TRIES`).
/// When no new file can be made, nothing is removed. Only the temp file of this call is removed
/// when the write or the rename fails. This is the form of the A1 cache writer
/// (`ep9_unit::cache`, `Cache::write`).
pub fn write_file(out: &Path, bytes: &[u8]) -> Result<(), Failure> {
    let fail = |e: io::Error| Failure::Io(format!("ep9c: cannot write {}: {e}", out.display()));
    let name = out
        .file_name()
        .ok_or_else(|| Failure::Io(format!("ep9c: {}: not a file name", out.display())))?;
    let mut tries = 0;
    let (tmp, mut file) = loop {
        let tmp = temp_path(out, name, NEXT_TEMP.fetch_add(1, Ordering::Relaxed));
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < TEMP_TRIES => {
                tries += 1;
            }
            Err(e) => return Err(fail(e)),
        }
    };
    // The file is closed before the rename.
    let written = file.write_all(bytes);
    drop(file);
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(fail(e));
    }
    fs::rename(&tmp, out).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        fail(e)
    })
}

/// `file:line:col: ` for a compile error position (1-based line, 1-based UTF-16 column).
fn at(file: &str, p: Option<Position>) -> String {
    match p {
        Some(p) => format!("{file}:{}:{}: ", p.line, p.column),
        None => format!("{file}: "),
    }
}

/// The text of a compile error, with the file name in front of the position: the lines that
/// `ep9` prints for the same file (`crates/ep9_cli/src/run.rs`, `compile_error_text`).
pub fn compile_error_text(file: &str, e: &CodegenError) -> String {
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            let first = errors.first();
            format!("{}SyntaxError: {}", at(file, first.position), first.message)
        }
        CodegenError::Compile(CompileError::Range(r)) => {
            format!("{}RangeError: {}", at(file, r.position), r.message)
        }
        CodegenError::Unsupported(u) => format!(
            "{}SyntaxError: ep9 BytecodeGen v0 does not support {} yet",
            at(file, Some(u.position)),
            u.feature
        ),
        CodegenError::Limit(m) => format!("{}RangeError: {m}", at(file, None)),
        CodegenError::Internal(m) => format!("{}internal BytecodeGen error: {m}", at(file, None)),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    /// A new empty directory under this build's `OUT_DIR` (in the target dir, never `/tmp`).
    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("OUT_DIR")).join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn is_link(p: &Path) -> bool {
        fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
    }

    /// The names in `dir`, sorted.
    fn names(dir: &Path) -> Vec<OsString> {
        let mut v: Vec<OsString> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        v.sort();
        v
    }

    /// A temp name that is taken (a regular file, a link to another file, a dangling link) is
    /// never written through, truncated or removed; the unit goes to `out` as a new regular file
    /// (Codex round 1 on PR-B, F1). When every name is taken, the write fails and leaves each
    /// file as it was. When the rename fails, the write fails, the temp file of this call is
    /// removed and no other name. One test: the names come from the one process counter.
    ///
    /// The write failure branch (`write_all` on the new temp file) has no test: no portable way
    /// makes that write fail (for example, macOS has no full-disk device).
    #[test]
    fn a_taken_temp_name_is_never_written_or_removed() {
        let dir = scratch("write-file");
        let victim = dir.join("victim");
        fs::write(&victim, "keep").unwrap();
        let out = dir.join("a.ep9u");
        let name = out.file_name().unwrap();
        // The name form before the fix (`.<name>.<pid>.tmp`) and the next 3 names of this
        // process: a regular file, a link to `victim`, a dangling link.
        let old = dir.join(format!(".a.ep9u.{}.tmp", std::process::id()));
        symlink(&victim, &old).unwrap();
        let n = NEXT_TEMP.load(Ordering::Relaxed);
        let (file, link, dangling) = (
            temp_path(&out, name, n),
            temp_path(&out, name, n + 1),
            temp_path(&out, name, n + 2),
        );
        fs::write(&file, "other").unwrap();
        symlink(&victim, &link).unwrap();
        symlink(dir.join("ghost"), &dangling).unwrap();

        assert_eq!(write_file(&out, b"unit"), Ok(()));
        assert_eq!(fs::read(&victim).unwrap(), b"keep");
        assert_eq!(fs::read(&file).unwrap(), b"other");
        assert!(is_link(&old) && is_link(&link) && is_link(&dangling));
        assert!(!dir.join("ghost").exists());
        assert!(fs::symlink_metadata(&out).unwrap().is_file());
        assert_eq!(fs::read(&out).unwrap(), b"unit");
        // The 4th name was this call's temp file: renamed, so not there now.
        assert!(!temp_path(&out, name, n + 3).exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 6);

        // Every name taken: the first one and TEMP_TRIES more.
        let out = dir.join("b.ep9u");
        let name = out.file_name().unwrap();
        let n = NEXT_TEMP.load(Ordering::Relaxed);
        let taken: Vec<PathBuf> = (0..=u64::from(TEMP_TRIES))
            .map(|i| temp_path(&out, name, n + i))
            .collect();
        for t in &taken {
            fs::write(t, "taken").unwrap();
        }
        match write_file(&out, b"unit") {
            Err(Failure::Io(m)) => assert!(m.starts_with("ep9c: cannot write "), "{m}"),
            other => panic!("want an Io failure, got {other:?}"),
        }
        assert!(!out.exists());
        for t in &taken {
            assert_eq!(fs::read(t).unwrap(), b"taken", "{}", t.display());
        }
        assert_eq!(
            NEXT_TEMP.load(Ordering::Relaxed),
            n + u64::from(TEMP_TRIES) + 1
        );

        // The rename fails: `out` is a directory with a file in it (a file cannot replace a
        // directory: EISDIR on Linux and macOS). The open and the write of the temp file work.
        let out = dir.join("c.ep9u");
        let name = out.file_name().unwrap();
        fs::create_dir(&out).unwrap();
        fs::write(out.join("keep"), "keep").unwrap();
        // The error of a rename onto `out` on this host, from a file made only for this.
        let probe = dir.join("probe");
        fs::write(&probe, "").unwrap();
        let want = fs::rename(&probe, &out).expect_err("a rename onto a directory fails");
        fs::remove_file(&probe).unwrap();
        let before = names(&dir);
        let n = NEXT_TEMP.load(Ordering::Relaxed);
        assert_eq!(
            write_file(&out, b"unit"),
            Err(Failure::Io(format!(
                "ep9c: cannot write {}: {want}",
                out.display()
            )))
        );
        // One name used; this call's temp file is gone, every other name stays.
        assert_eq!(NEXT_TEMP.load(Ordering::Relaxed), n + 1);
        assert!(fs::symlink_metadata(temp_path(&out, name, n)).is_err());
        assert_eq!(names(&dir), before);
        assert!(fs::symlink_metadata(&out).unwrap().is_dir());
        assert_eq!(names(&out), [OsString::from("keep")]);
        assert_eq!(fs::read(out.join("keep")).unwrap(), b"keep");
        fs::remove_dir_all(&dir).unwrap();
    }
}

//! `ep9c build --bytecode` (a1-design.md sections 4.1 and 4.3): one bytecode unit (`.ep9u`) per
//! file.
//!
//! ```text
//!  read_text(file)                  not readable, not UTF-8 (row I5) ------------> Io (exit 2)
//!  unit_bytes(name, text, goal, strict, host)
//!    ep9_frontend::compile(text, goal + strict, { build id: host's, embed_source: false })
//!                                   a compile error: the text `ep9` prints ------> Compile (exit 1)
//!    ep9_unit::blob::write_unit(unit, text, host)
//!                                   over the size limits (row X9), ... ----------> Compile (exit 1)
//!  write_file(out, bytes)           a temp file beside `out`, then a rename ----> Io (exit 2)
//! ```

use std::fmt;
use std::path::Path;

use ep9_frontend::{CodegenError, CompileError, CompileOptions, Position, SourceOpts, Strictness};
use ep9_unit::HostInfo;
use ep9_unit::blob::write_unit;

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
    /// The goal by the file name: `.mjs` is a module, any other name a script (a1-design.md
    /// 4.1; the runtime's own detection is in `ep9_rt`, which stage 1 does not link).
    pub fn of(path: &Path) -> Goal {
        if path.extension().is_some_and(|e| e == "mjs") {
            Goal::Module
        } else {
            Goal::Script
        }
    }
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
    let bytes = std::fs::read(path)
        .map_err(|e| Failure::Io(format!("ep9c: cannot read {}: {e}", path.display())))?;
    String::from_utf8(bytes).map_err(|_| {
        Failure::Io(format!(
            "ep9c: {}: the file is not valid UTF-8",
            path.display()
        ))
    })
}

/// The bytecode unit of `text` (the file `name`) for `host`: the front-end compile of the text
/// with no source inside, then the A1 writer (a `bytecode` and a `source` section). This is the
/// one compile call of `ep9c`; no eval or `Function()` string is ever compiled (KR-2).
pub fn unit_bytes(
    name: &str,
    text: &str,
    goal: Goal,
    strict: bool,
    host: &HostInfo,
) -> Result<Vec<u8>, Failure> {
    let opts = match goal {
        Goal::Script if strict => SourceOpts::script(Strictness::Strict),
        Goal::Script => SourceOpts::script(Strictness::Sloppy),
        Goal::Module => SourceOpts::module(),
    };
    let options = CompileOptions {
        engine_build_id: host.engine_build_id,
        embed_source: false,
    };
    let unit = ep9_frontend::compile(text, opts, options)
        .map_err(|e| Failure::Compile(compile_error_text(name, &e)))?;
    write_unit(&unit, text, host)
        .map_err(|e| Failure::Compile(format!("ep9c: {name}: cannot write the unit: {e}")))
}

/// Writes `bytes` to `out` through a temp file in the same directory and a rename, so a reader
/// sees the whole unit or the file that was there before, never a part.
pub fn write_file(out: &Path, bytes: &[u8]) -> Result<(), Failure> {
    let io = |e: std::io::Error| Failure::Io(format!("ep9c: cannot write {}: {e}", out.display()));
    let name = out
        .file_name()
        .ok_or_else(|| Failure::Io(format!("ep9c: {}: not a file name", out.display())))?;
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(".{}.tmp", std::process::id()));
    let tmp = out.with_file_name(tmp_name);
    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(e));
    }
    std::fs::rename(&tmp, out).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io(e)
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

//! The `ep9c` binary: the command line of `src/lib.rs` (A1 stage 1, a1-design.md 4.1).
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ep9_facts::FactSnapshot;
use ep9_unit::{CodegenOptions, HostInfo};
use ep9c::build::{self, Goal};
use ep9c::choice::Choice;
use ep9c::native::Request;
use ep9c::{EXIT_COMPILE, EXIT_OK, EXIT_USAGE};

const USAGE: &str = "\
usage: ep9c build --bytecode <file> [--module | --script] [--strict] -o <out.ep9u>
       ep9c build --bytecode <file>... [--module | --script] [--strict] --out-dir <dir>
       ep9c build --baseline ... [--facts <file>]... [--report]
       ep9c inspect <unit.ep9u>
       ep9c --help

build    one bytecode unit per file: the bytecode and the source text, for this engine build.
         --out-dir names each unit <file stem>.ep9u. Goal: --module or --script; else a .mjs
         file is a module and any other file a script. --strict makes a script strict.
         --baseline: the unit also has the native code of the baseline tier for this target. An ep9
         that runs with no JIT (ep9 --jitless) runs it; any other ep9 runs the bytecode. --report
         prints the sizes of each unit to stderr.
         --facts <file>: what a run did (ep9 run --facts-out <file> <program>: all files of the
         program). Only functions of that run get native code. An input takes the facts of its text.
inspect  the outcome of the unit on this host (load, native-n/a, bytecode, source or
         load-error), then its header, versions, sections and function count.

exit: 0 done; 1 a compile error, or (inspect) a unit that does not load; 2 usage or I/O
";

/// Where the units go.
#[derive(Debug)]
enum Out {
    File(PathBuf),
    Dir(PathBuf),
}

#[derive(Debug)]
struct Build {
    files: Vec<PathBuf>,
    goal: Option<Goal>,
    strict: bool,
    /// `--baseline`: units with native code.
    native: bool,
    report: bool,
    /// `--facts`: files of `ep9 --facts-out`.
    facts: Vec<PathBuf>,
    out: Out,
}

#[derive(Debug)]
enum Command {
    Help,
    Build(Build),
    Inspect(PathBuf),
}

fn parse(args: &[String]) -> Result<Command, String> {
    match args.first().map(String::as_str) {
        None => Err("no command".into()),
        Some("-h" | "--help") if args.len() == 1 => Ok(Command::Help),
        Some("build") => parse_build(&args[1..]).map(Command::Build),
        Some("inspect") => match &args[1..] {
            [unit] if !unit.starts_with('-') => Ok(Command::Inspect(PathBuf::from(unit))),
            _ => Err("inspect takes one unit file".into()),
        },
        Some(other) => Err(format!("unknown command {other:?}")),
    }
}

fn parse_build(args: &[String]) -> Result<Build, String> {
    let (mut bytecode, mut native, mut report) = (false, false, false);
    let (mut files, mut facts) = (Vec::new(), Vec::new());
    let mut goal = None;
    let mut strict = false;
    let mut out: Option<Out> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |what: &str| {
            it.next()
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| format!("{a} needs {what}"))
        };
        match a.as_str() {
            "--bytecode" => bytecode = true,
            "--baseline" => native = true,
            "--report" => report = true,
            "--facts" => facts.push(value("a file")?),
            "--module" | "--script" => {
                let g = if a == "--module" {
                    Goal::Module
                } else {
                    Goal::Script
                };
                if goal.is_some_and(|old| old != g) {
                    return Err("--module and --script exclude each other".into());
                }
                goal = Some(g);
            }
            "--strict" => strict = true,
            "-o" | "--out-dir" => {
                if out.is_some() {
                    return Err("give one -o or one --out-dir".into());
                }
                out = Some(if a == "-o" {
                    Out::File(value("a file")?)
                } else {
                    Out::Dir(value("a directory")?)
                });
            }
            s if s.starts_with('-') => return Err(format!("unknown option {s:?}")),
            s => files.push(PathBuf::from(s)),
        }
    }
    if bytecode == native {
        return Err("build: give --bytecode or --baseline".into());
    }
    if report && !native {
        return Err("build: --report needs --baseline".into());
    }
    if !facts.is_empty() && !native {
        return Err("build: --facts needs --baseline".into());
    }
    if files.is_empty() {
        return Err("build: no input file".into());
    }
    let out = out.ok_or("build: give -o <out.ep9u> or --out-dir <dir>")?;
    if matches!(out, Out::File(_)) && files.len() > 1 {
        return Err("build: -o takes one input file; use --out-dir for more".into());
    }
    Ok(Build {
        files,
        goal,
        strict,
        native,
        report,
        facts,
        out,
    })
}

/// The unit path of each input: `-o`, or `<dir>/<file stem>.ep9u`. Two inputs with one unit
/// path are a usage error, also when the two unit names differ only in case (one file on a
/// file system that ignores case, the macOS and Windows default): the check is the same on every
/// host.
fn unit_paths(b: &Build) -> Result<Vec<PathBuf>, String> {
    let paths: Vec<PathBuf> = match &b.out {
        Out::File(p) => vec![p.clone()],
        Out::Dir(dir) => b
            .files
            .iter()
            .map(|f| {
                let stem = f
                    .file_stem()
                    .ok_or_else(|| format!("build: {}: no file name", f.display()))?;
                let mut name = stem.to_os_string();
                name.push(".ep9u");
                Ok(dir.join(name))
            })
            .collect::<Result<_, String>>()?,
    };
    // The key: the unit's file name in lower case (all units of a build share the directory).
    let key = |p: &Path| -> OsString {
        let name = p.file_name().unwrap_or_default();
        name.to_str()
            .map_or_else(|| name.to_os_string(), |n| n.to_lowercase().into())
    };
    let mut seen = BTreeMap::new();
    for (p, f) in paths.iter().zip(&b.files) {
        if let Some((first, first_unit)) = seen.insert(key(p), (f, p)) {
            let unit = if first_unit == p {
                p.display().to_string()
            } else {
                format!(
                    "{} ({} is the same file when names ignore case)",
                    first_unit.display(),
                    p.display()
                )
            };
            return Err(format!(
                "build: {} and {} would both write {unit}",
                first.display(),
                f.display()
            ));
        }
    }
    Ok(paths)
}

fn run_build(b: &Build) -> u8 {
    let outs = match unit_paths(b) {
        Ok(o) => o,
        Err(msg) => return usage_error(&msg),
    };
    if let Out::Dir(dir) = &b.out
        && let Err(e) = std::fs::create_dir_all(dir)
    {
        eprintln!("ep9c: cannot make {}: {e}", dir.display());
        return EXIT_USAGE;
    }
    if let Some(line) = ep9c::warning(&ep9c::tree(), ep9_unit::snapshot::build_id_is_pinned()) {
        eprintln!("{line}");
    }
    let facts = match read_facts(&b.facts) {
        Ok(f) => f,
        Err(msg) => {
            eprintln!("ep9c: {msg}");
            return EXIT_USAGE;
        }
    };
    let host = HostInfo::current();
    let mut status = EXIT_OK;
    for (file, out) in b.files.iter().zip(&outs) {
        if let Err(f) = build_one(file, out, b, &facts, &host) {
            eprintln!("{f}");
            status = status.max(f.exit_code());
        }
    }
    status
}

/// The facts of runs in `files`.
fn read_facts(files: &[PathBuf]) -> Result<Vec<FactSnapshot>, String> {
    let mut facts = Vec::new();
    for f in files {
        let bytes = std::fs::read(f).map_err(|e| format!("cannot read {}: {e}", f.display()))?;
        let set = ep9_facts::decode_set(&bytes);
        facts.extend(set.map_err(|e| format!("{}: no facts of a run: {e}", f.display()))?);
    }
    Ok(facts)
}

fn build_one(
    file: &Path,
    out: &Path,
    b: &Build,
    facts: &[FactSnapshot],
    host: &HostInfo,
) -> Result<(), build::Failure> {
    let text = build::read_text(file)?;
    let goal = b.goal.unwrap_or_else(|| Goal::of(file));
    let options = CodegenOptions::current();
    let request = Request {
        options,
        choice: Choice::Gain,
        facts,
    };
    let native = b.native.then_some(&request);
    let name = file.display().to_string();
    let (bytes, n) = build::unit_bytes_with(&name, &text, goal, b.strict, host, native)?;
    if !facts.is_empty() && !n.run {
        eprintln!(
            "ep9c: warning: {name}: --facts not used: no file is of this text and goal, or its run had few \
             records (an ep9 built without a JIT)"
        );
    }
    if b.report {
        eprintln!(
            "ep9c: {name}: {} functions, {} native, {} refused; bytecode {} B, code {} B, \
             shared code {} B; unit {} B",
            n.functions,
            n.native,
            n.refused,
            n.bytecode,
            n.code,
            n.shared,
            bytes.len()
        );
    }
    build::write_file(out, &bytes)
}

fn run_inspect(unit: &Path) -> u8 {
    let bytes = match std::fs::read(unit) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("ep9c: cannot read {}: {e}", unit.display());
            return EXIT_USAGE;
        }
    };
    let (text, loads) = ep9c::inspect::report(&bytes, &HostInfo::current());
    print!("unit: {}\n{text}", unit.display());
    if loads { EXIT_OK } else { EXIT_COMPILE }
}

fn usage_error(msg: &str) -> u8 {
    eprintln!("ep9c: {msg}\n\n{USAGE}");
    EXIT_USAGE
}

fn main() -> ExitCode {
    // `args_os`: an argument that is not UTF-8 (a Unix file name can be any bytes) is a usage
    // error, not a panic in `std::env::args`.
    let args = match std::env::args_os()
        .skip(1)
        .map(OsString::into_string)
        .collect::<Result<Vec<String>, OsString>>()
    {
        Ok(a) => a,
        Err(bad) => {
            let msg = format!("an argument is not UTF-8: {}", Path::new(&bad).display());
            return ExitCode::from(usage_error(&msg));
        }
    };
    let status = match parse(&args) {
        Ok(Command::Help) => {
            print!("{USAGE}");
            EXIT_OK
        }
        Ok(Command::Build(b)) => run_build(&b),
        Ok(Command::Inspect(unit)) => run_inspect(&unit),
        Err(msg) => usage_error(&msg),
    };
    ExitCode::from(status)
}

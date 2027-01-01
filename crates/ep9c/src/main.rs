//! The `ep9c` binary: the command line of `src/lib.rs` (A1 stage 1, a1-design.md 4.1).
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use ep9_aot::LinkOptions;
use ep9_facts::FactSnapshot;
use ep9_unit::{CodegenOptions, HostInfo};
use ep9c::build::{self, FileModes, Goal};
use ep9c::choice::Choice;
use ep9c::link;
use ep9c::native::{Optimize, Request};
use ep9c::opt::Take;
use ep9c::{EXIT_COMPILE, EXIT_OK, EXIT_USAGE};

const USAGE: &str = "\
usage: ep9c build --bytecode <file> [--module | --script] [--strict] [--set-class-fields] -o <out.ep9u>
       ep9c build --bytecode <file>... [--module | --script] [--strict] [--set-class-fields]
                                       --out-dir <dir>
       ep9c build --baseline ... [--facts <file>]... [--report]
       ep9c build --opt [--facts <file>]... [--no-link] ... [--report]
       ep9c link <entry> [--module | --script] [--strict] [--set-class-fields] [--facts <file>]...
                         [--budget-ms <n>] -o <out.facts>
       ep9c facts <file.facts>
       ep9c inspect <unit.ep9u>
       ep9c --help

build    one bytecode unit per file: the bytecode and the source text, for this engine build.
         --out-dir names each unit <file stem>.ep9u. Goal: --module or --script; else a .mjs
         or .mts file is a module and any other file a script. --strict makes a script strict.
         A .ts, .mts or .cts file is TypeScript: its types are taken out, not checked. If its
         tsconfig.json has useDefineForClassFields false (or a target before es2022), give
         --set-class-fields: ep9 does not use a unit that was made with the other rule.
         --baseline: the unit also has the native code of the baseline tier for this target. An ep9
         that runs with no JIT (ep9 --jitless) runs it; any other ep9 runs the bytecode. --report
         prints the sizes of each unit to stderr.
         --facts <file>: what a run did (ep9 run --facts-out <file> <program>: all files of the
         program). Only functions of that run get native code. An input takes the facts of its text.
         --opt: as --baseline, and optimized code for the functions that gain by it. The program
         starts in the optimized code of a function; where a guess is wrong it goes on in the
         interpreter, and after 16 wrong guesses the function has its other code. The guesses
         come from the bytecode of the whole program, as for link; the first file is the entry.
         With --facts also from that run, which is right where it saw something. --no-link: from
         the run only. --force-opt: optimized code for each function, also where it is slower
         (for tests). A wrong or old facts file costs time and never changes a result.
link     what --opt assumes about the program that starts at the file: kinds, places of fields
         and call targets. A module that is no file beside the others is outside of the program.
         --facts: joined with a training run, which is right where it saw something. The step
         stops after --budget-ms (5000) with what it has.
facts    the text of a facts file.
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
    modes: FileModes,
    /// `--baseline`: units with native code.
    native: bool,
    /// `--opt`, `--force-opt`: units with optimized code too.
    opt: Option<Take>,
    /// Not `--no-link`: the guesses of `--opt` come from the bytecode of the whole program too.
    link: bool,
    report: bool,
    /// `--facts`: files of `ep9 --facts-out`.
    facts: Vec<PathBuf>,
    out: Out,
}

#[derive(Debug)]
enum Command {
    Help,
    Build(Build),
    Link(link::Request, Vec<PathBuf>, PathBuf),
    Facts(PathBuf),
    Inspect(PathBuf),
}

fn parse(args: &[String]) -> Result<Command, String> {
    match args.first().map(String::as_str) {
        None => Err("no command".into()),
        Some("-h" | "--help") if args.len() == 1 => Ok(Command::Help),
        Some("build") => parse_build(&args[1..]).map(Command::Build),
        Some("link") => parse_link(&args[1..]),
        Some("facts") => match &args[1..] {
            [file] if !file.starts_with('-') => Ok(Command::Facts(PathBuf::from(file))),
            _ => Err("facts takes one facts file".into()),
        },
        Some("inspect") => match &args[1..] {
            [unit] if !unit.starts_with('-') => Ok(Command::Inspect(PathBuf::from(unit))),
            _ => Err("inspect takes one unit file".into()),
        },
        Some(other) => Err(format!("unknown command {other:?}")),
    }
}

fn parse_link(args: &[String]) -> Result<Command, String> {
    let (mut entry, mut modes) = (None, FileModes::default());
    let (mut profile, mut out) = (Vec::new(), None);
    let mut options = LinkOptions::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |what: &str| {
            let v = it.next().filter(|v| !v.is_empty());
            v.ok_or_else(|| format!("{a} needs {what}"))
        };
        match a.as_str() {
            "--module" => modes.goal = Some(Goal::Module),
            "--script" => modes.goal = Some(Goal::Script),
            "--strict" => modes.strict = true,
            "--set-class-fields" => modes.types.use_define_for_class_fields = false,
            "--facts" => profile.push(PathBuf::from(value("a facts file")?)),
            "--budget-ms" => {
                let ms = value("a number")?.parse();
                let ms = ms.map_err(|_| "--budget-ms needs a number".to_string())?;
                options.budget = Duration::from_millis(ms);
            }
            "-o" => out = Some(PathBuf::from(value("a file")?)),
            s if s.starts_with('-') => return Err(format!("unknown option {s:?}")),
            s if entry.is_none() => entry = Some(PathBuf::from(s)),
            _ => return Err("link takes one entry file".into()),
        }
    }
    let request = link::Request {
        entry: entry.ok_or("link: no entry file")?,
        modes,
        profile: Vec::new(),
        options,
    };
    let out = out.ok_or("link: give -o <out.facts>")?;
    Ok(Command::Link(request, profile, out))
}

fn parse_build(args: &[String]) -> Result<Build, String> {
    let (mut bytecode, mut native, mut report) = (false, false, false);
    let (mut opt, mut link) = (None, true);
    let (mut files, mut facts) = (Vec::new(), Vec::new());
    let mut modes = FileModes::default();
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
            "--opt" => opt = opt.or(Some(Take::Worth)),
            "--force-opt" => opt = Some(Take::All),
            "--no-link" => link = false,
            "--report" => report = true,
            "--facts" => facts.push(value("a file")?),
            "--module" | "--script" => {
                let g = if a == "--module" {
                    Goal::Module
                } else {
                    Goal::Script
                };
                if modes.goal.is_some_and(|old| old != g) {
                    return Err("--module and --script exclude each other".into());
                }
                modes.goal = Some(g);
            }
            "--strict" => modes.strict = true,
            "--set-class-fields" => modes.types.use_define_for_class_fields = false,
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
    if !link && (opt.is_none() || facts.is_empty()) {
        return Err("build: --no-link needs --opt and --facts <file>".into());
    }
    native |= opt.is_some();
    if bytecode == native {
        return Err("build: give --bytecode, --baseline or --opt".into());
    }
    if report && !native {
        return Err("build: --report needs --baseline or --opt".into());
    }
    if !facts.is_empty() && !native {
        return Err("build: --facts needs --baseline or --opt".into());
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
        modes,
        native,
        opt,
        link,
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
        Err(f) => return failed(f),
    };
    let host = HostInfo::current();
    let guesses = match (b.opt, b.link) {
        (None, _) => Vec::new(),
        (Some(_), false) => facts.clone(),
        (Some(_), true) => match whole_program(b, &facts, &host) {
            Ok(g) => g,
            Err(f) => return failed(f),
        },
    };
    let mut status = EXIT_OK;
    for (file, out) in b.files.iter().zip(&outs) {
        if let Err(f) = build_one(file, out, b, (&facts, &guesses), &host) {
            eprintln!("{f}");
            status = status.max(f.exit_code());
        }
    }
    status
}

/// The facts of runs in `files`.
fn read_facts(files: &[PathBuf]) -> Result<Vec<FactSnapshot>, build::Failure> {
    let mut facts = Vec::new();
    for f in files {
        facts.extend(link::read_facts(f)?);
    }
    Ok(facts)
}

/// What `--opt` assumes: the facts of the programs that the files are, joined with those of runs. The first file is
/// the entry of a program; a later one that no program before it has is the entry of another.
fn whole_program(
    b: &Build,
    runs: &[FactSnapshot],
    host: &HostInfo,
) -> Result<Vec<FactSnapshot>, build::Failure> {
    let mut facts = Vec::new();
    let mut known = Vec::new();
    for file in &b.files {
        if known.contains(&link::real(file)) {
            continue;
        }
        let request = link::Request {
            entry: file.clone(),
            modes: b.modes,
            profile: runs.to_vec(),
            options: LinkOptions::default(),
        };
        let out = link::program(&request, host)?;
        if b.report {
            eprintln!("{}", out.line);
        }
        known.extend(out.files);
        facts.extend(out.facts);
    }
    Ok(facts)
}

fn build_one(
    file: &Path,
    out: &Path,
    b: &Build,
    (runs, guesses): (&[FactSnapshot], &[FactSnapshot]),
    host: &HostInfo,
) -> Result<(), build::Failure> {
    let text = build::read_text(file)?;
    let options = CodegenOptions::current();
    let request = Request {
        options,
        choice: Choice::Gain,
        facts: runs,
        opt: b.opt.map(|take| Optimize {
            facts: guesses,
            take,
            explain: b.report,
        }),
    };
    let native = b.native.then_some(&request);
    let name = file.display().to_string();
    let (bytes, n) = build::unit_bytes_with(&name, &text, b.modes.of(file), host, native)?;
    if !runs.is_empty() && !n.run {
        let why = if n.known {
            "its run wrote down properties only, and nothing of numbers, loops and calls (an ep9 built without a JIT)"
        } else {
            "no file is of this text and goal"
        };
        eprintln!("ep9c: warning: {name}: --facts not used: {why}");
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
        if b.opt.is_some() {
            let o = &n.opt;
            let known = if o.facts {
                ""
            } else {
                " (no facts of this file)"
            };
            eprintln!(
                "ep9c: {name}: optimized: {} functions, bytecode {} B, code {} B, deopt {} B, {} checks, \
                 {} generic steps; {} loops, code {} B; refused by cause {:?}{known}",
                o.functions,
                o.bytecode,
                o.code,
                o.deopt,
                o.guards,
                o.generic,
                o.loops,
                o.loop_code,
                o.refused
            );
            for line in &o.lines {
                eprintln!("ep9c:   {line}");
            }
        }
    }
    build::write_file(out, &bytes)
}

fn run_link(mut r: link::Request, facts: &[PathBuf], out: &Path) -> u8 {
    r.profile = match read_facts(facts) {
        Ok(f) => f,
        Err(f) => return failed(f),
    };
    let done = link::program(&r, &HostInfo::current()).and_then(|l| {
        build::write_file(out, &link::bytes(&l.facts)?)?;
        eprintln!("{}", l.line);
        Ok(())
    });
    done.map_or_else(failed, |()| EXIT_OK)
}

fn run_facts(file: &Path) -> u8 {
    link::text(file).map_or_else(failed, |text| {
        print!("{text}");
        EXIT_OK
    })
}

fn failed(f: build::Failure) -> u8 {
    eprintln!("{f}");
    f.exit_code()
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
        Ok(Command::Link(r, facts, out)) => run_link(r, &facts, &out),
        Ok(Command::Facts(file)) => run_facts(&file),
        Ok(Command::Inspect(unit)) => run_inspect(&unit),
        Err(msg) => usage_error(&msg),
    };
    ExitCode::from(status)
}

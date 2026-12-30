//! `ep9 check [arguments]`: checks the types of a project with the program tsrs. ep9 links nothing of
//! the checker (docs/plan/07-runtime.md, the row TypeScript): this file finds the program and gives it
//! the place of this process.
//!
//! ```text
//!  1. EP9_TSRS      the path of the program. If it is set and wrong, that is the error: no other place
//!  2. beside ep9    in the folder of the real file, behind links
//!  3. PATH          its absolute folders. An empty entry, `.` or `bin` would be a folder of the project,
//!                   and a file there must not run because it has the right name
//!        |  none             -> a text with the way to get it, status 127
//!        v
//!  the program, with `--noEmit true` (`without_files`) and the arguments as they came, the folder,
//!  stdin, stdout, stderr
//!        |  does not start   -> a text, status 126
//!        v
//!  its status (`ep9_platform::hand_over`)
//! ```
//!
//! 127 and 126 are what a shell gives in these two cases. 2 is what tsrs gives for type errors, as tsc.
//!
//! On Windows the program is a file .exe. A .cmd or .bat runs in cmd.exe, which reads some characters of
//! an argument as commands.
//!
//! The word wins over a file: `ep9 check` never runs a file with the name check, `ep9 ./check` does, as
//! for the word run.

use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// There is no program.
const NOT_FOUND: u8 = 127;
/// There is a file, but it does not start.
const NO_START: u8 = 126;

/// The file name of the program.
const TSRS: &str = if cfg!(windows) { "tsrs.exe" } else { "tsrs" };

/// How a user gets the program. What npm puts into `PATH` on Windows is a .cmd.
const GET: &str = if cfg!(windows) {
    "Get it with `npm install -g tsrs`, and set EP9_TSRS to the path of its tsrs.exe (ep9 does not start the\n\
     tsrs.cmd of npm): tsrs\\node_modules\\@tsrs\\win32-x64\\tsrs.exe in the folder that `npm root -g` prints."
} else {
    "Get it with `npm install -g tsrs`, or set EP9_TSRS to the path of the program."
};

const USAGE: &str = "\
usage: ep9 check [arguments...]

Checks the types of a TypeScript project. ep9 starts the type checker tsrs with the arguments, and gives
its output and its status. The arguments are those of tsc:

  ep9 check                    the project of the tsconfig.json of this folder or of one above it
  ep9 check -p <tsconfig.json> this project
  ep9 check --version          the version of tsrs (`tsc --help --all` lists all arguments)

A check writes no JavaScript: ep9 puts `--noEmit true` in front of the arguments, because tsrs alone writes
a.js beside a.ts, also over an a.js that is there. `--noEmit false` and -b (a build) do write files. If the
project says \"incremental\" or \"composite\", tsrs keeps its .tsbuildinfo file up to date, as tsc does.

ep9 looks for the program in the environment variable EP9_TSRS (its path), then beside ep9, then in the
folders of PATH, but not in a relative one (as `.` or `node_modules/.bin`).
The status is that of tsrs, 127 if there is no tsrs, and 126 if it does not start.
";

/// The arguments of the checker, if `argv` (the command line without the program) begins with the word.
pub fn arguments(argv: &[OsString]) -> Option<&[OsString]> {
    match argv.split_first() {
        Some((word, rest)) if word == "check" => Some(rest),
        _ => None,
    }
}

/// `ep9 check <argv>`. It comes back with an error only, or for the help.
pub fn main(argv: &[OsString]) -> ExitCode {
    // Alone, it is a question to ep9, which must have an answer on a machine with no checker too.
    if let [only] = argv
        && (only == "--help" || only == "-h")
    {
        let _ = write!(std::io::stdout(), "{USAGE}\n{GET}\n");
        return ExitCode::SUCCESS;
    }
    let ep9 = env::current_exe().ok().map(real_file);
    let (status, error) = match find(env::var_os("EP9_TSRS"), ep9.as_deref(), env::var_os("PATH")) {
        Ok(program) => {
            let error = ep9_platform::hand_over(&program, &without_files(argv));
            let text = format!("{} does not start: {error}", program.display());
            (NO_START, text)
        }
        Err(error) => error,
    };
    let _ = writeln!(std::io::stderr(), "ep9 check: {error}");
    ExitCode::from(status)
}

/// What tsrs gets for `argv`. A check writes no JavaScript, but tsrs alone writes a.js beside a.ts, as tsc
/// does, also over an a.js that somebody wrote by hand. So `--noEmit` goes in front.
///
/// - The user says `--noEmit`, with a value or without: nothing is added. In a file `@...` it comes later
///   than the added one, and the last one counts.
/// - `-b` must stay the first argument, and with `--noEmit` behind it tsrs refuses each project that
///   another one refers to (TS6310). No form of it only checks, so this call says that it builds.
/// - Left as it is: the .tsbuildinfo file of a project that is `incremental` or `composite`. It is what
///   tsrs remembers for its next run, and a build after a check still writes all its files.
fn without_files(argv: &[OsString]) -> Vec<OsString> {
    // As tsrs reads a name: one or two dashes, in any case of the letters.
    let is = |argument: &OsString, names: &[&str]| {
        let text = argument.to_str().unwrap_or("");
        let name = text.strip_prefix("--").or(text.strip_prefix('-'));
        name.is_some_and(|name| names.iter().any(|n| name.eq_ignore_ascii_case(n)))
    };
    let mut all = Vec::with_capacity(argv.len() + 2);
    if argv.iter().any(|a| is(a, &["noEmit"])) {
        // as the user says
    } else if argv.first().is_some_and(|a| is(a, &["b", "build"])) {
        let text = "ep9 check: with -b tsrs builds the projects, so this call can write files";
        let _ = writeln!(std::io::stderr(), "{text}");
    } else {
        // With its value: the next argument could be the word false.
        all.extend(["--noEmit".into(), "true".into()]);
    }
    all.extend_from_slice(argv);
    all
}

/// The path of the program, absolute, or the status and the text. `named` is `EP9_TSRS`, `ep9` the file of
/// this program, `path` is `PATH`.
fn find(
    named: Option<OsString>,
    ep9: Option<&Path>,
    path: Option<OsString>,
) -> Result<PathBuf, (u8, String)> {
    if let Some(named) = named.filter(|v| !v.is_empty()) {
        let named = Path::new(&named);
        if named.parent() == Some(Path::new("")) {
            let text = format!(
                "EP9_TSRS is \"{0}\", but it must be a path (a file of this folder: ./{0})",
                named.display()
            );
            return Err((NOT_FOUND, text));
        }
        // (on Windows this also takes a space from the end, which `set EP9_TSRS=... && ep9 check` puts there)
        let program = std::path::absolute(named).unwrap_or_else(|_| named.into());
        return match refusal(&program) {
            None => Ok(program),
            Some((status, why)) => {
                let text = format!("EP9_TSRS is \"{}\", but {why}", named.display());
                Err((status, text))
            }
        };
    }
    let beside = ep9.and_then(Path::parent);
    let path = path.unwrap_or_default();
    let in_path = || env::split_paths(&path).filter(|dir| dir.is_absolute());
    let folders = beside.map(Path::to_path_buf).into_iter().chain(in_path());
    folders
        .map(|dir| dir.join(TSRS))
        .find(|file| refusal(file).is_none())
        .ok_or_else(|| {
            let folder = beside.map_or(String::new(), |dir| format!(" ({})", dir.display()));
            let get = match in_path().find_map(|dir| behind_npm(&dir)) {
                Some(exe) => format!(
                    "npm has it here: {}\n\
                     Set EP9_TSRS to this path (ep9 does not start the tsrs.cmd of npm).",
                    exe.display()
                ),
                None => GET.into(),
            };
            let text = format!(
                "the type checker tsrs was not found.\n\
                 ep9 looked for {TSRS} beside ep9{folder} and in the absolute folders of PATH; EP9_TSRS is not set.\n{get}"
            );
            (NOT_FOUND, text)
        })
}

/// Why `file` cannot be the program, with the status for that; `None` = it can.
fn refusal(file: &Path) -> Option<(u8, String)> {
    // `set EP9_TSRS="C:\..."` in cmd.exe keeps the quotes, and no file name of Windows has one.
    if cfg!(windows) && file.as_os_str().to_string_lossy().contains('"') {
        let why = "a path has no quotes: set it without them";
        return Some((NOT_FOUND, why.into()));
    }
    let exe = |e: &OsStr| e.eq_ignore_ascii_case("exe");
    if cfg!(windows) && !file.extension().is_some_and(exe) {
        return Some((NO_START, "on Windows ep9 starts only a file .exe".into()));
    }
    let about = match file.metadata() {
        Ok(about) => about,
        Err(error) => {
            let none = error.kind() == ErrorKind::NotFound;
            let status = if none { NOT_FOUND } else { NO_START };
            return Some((status, format!("that gives an error: {error}")));
        }
    };
    if !about.is_file() {
        return Some((NO_START, "that is not a file".into()));
    }
    #[cfg(unix)]
    if std::os::unix::fs::PermissionsExt::mode(&about.permissions()) & 0o111 == 0 {
        return Some((NO_START, "that file is not executable".into()));
    }
    None
}

/// On Windows: the program of the npm package whose `tsrs.cmd` npm puts into `dir`, a folder of `PATH`.
/// Its packages are below that folder (`npm install -g`) or around it (`node_modules\.bin` of a project).
fn behind_npm(dir: &Path) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let packages = match dir.parent() {
        Some(packages) if dir.ends_with(".bin") => packages.to_path_buf(),
        _ => dir.join("node_modules"),
    };
    // npm puts the package of the system beside tsrs, or into it.
    [packages.join("tsrs").join("node_modules"), packages]
        .iter()
        .flat_map(|dir| ["win32-x64", "win32-arm64"].map(|name| dir.join("@tsrs").join(name)))
        .map(|dir| dir.join(TSRS))
        .find(|exe| exe.is_file())
}

/// The file behind `file`, if that is a link: an installer puts a link to ep9 into a folder of `PATH`.
/// (`canonicalize` gives a form `\\?\C:\` on Windows, which not every program takes.)
fn real_file(mut file: PathBuf) -> PathBuf {
    // As many links as Linux follows.
    for _ in 0..40 {
        let Ok(target) = file.read_link() else { break };
        file.pop();
        file.push(target);
    }
    file
}

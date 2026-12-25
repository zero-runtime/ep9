//! TypeScript programs through `ep9rt`, against node (H03; `src/module/typescript.rs`).
//!
//! ```text
//! tests/typescript/<group>.txt   the programs of a group, each after a line `//--- <file name>`;
//!                                `//+++ <file name>` starts one more file of the same program
//! tests/typescript/<group>.out   what node 24.22 prints for each of them, with
//!                                `--experimental-transform-types`, after the same line
//! ```
//!
//! Leading `// key: value` lines of a program:
//!
//! | Key | Meaning |
//! |---|---|
//! | `exit: N` | the exit status (default 0) |
//! | `stderr: TEXT` | stderr has TEXT |
//! | `error-at: L:C` | the first line of stderr names line L, column C of the file |
//! | `node: no (reason)` | node does something else; the reason says what |
//!
//! A program stands in its own directory under the target directory. The test
//! `node_prints_the_expected_output` runs the reference node; it needs node 24.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// At least this many programs (a walk that finds none fails).
const MIN_PROGRAMS: usize = 150;
/// One run of one program.
const LIMIT: Duration = Duration::from_secs(300);
/// `--gc-stress=<n>`: a collection before every n-th allocation. In a debug build the start of a
/// runtime alone makes a collection take longer than a program.
const STRESS: u32 = if cfg!(debug_assertions) { 512 } else { 16 };

struct Program {
    group: String,
    name: String,
    /// The program itself comes first.
    files: Vec<(String, String)>,
    out: String,
}

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn source_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/typescript")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The parts of `text`, each with its name.
fn parts(text: &str) -> Vec<(&str, String)> {
    let mut parts: Vec<(&str, String)> = Vec::new();
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("//--- ") {
            parts.push((name, String::new()));
        } else if let Some((_, part)) = parts.last_mut() {
            part.push_str(line);
            part.push('\n');
        }
    }
    parts
}

fn programs() -> Vec<Program> {
    let mut groups: Vec<PathBuf> = std::fs::read_dir(source_dir())
        .expect("tests/typescript")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "txt"))
        .collect();
    groups.sort();
    let mut programs = Vec::new();
    for path in groups {
        let group = path.file_stem().expect("a name").to_string_lossy();
        let expected = read(&path.with_extension("out"));
        let expected = parts(&expected);
        let text = read(&path);
        let sources = parts(&text);
        assert_eq!(sources.len(), expected.len(), "{group}.out");
        for ((name, source), (other, out)) in sources.into_iter().zip(expected) {
            assert_eq!(name, other, "{group}.out");
            let mut files = vec![(name.to_string(), String::new())];
            for line in source.lines() {
                if let Some(file) = line.strip_prefix("//+++ ") {
                    files.push((file.to_string(), String::new()));
                } else if let Some((_, text)) = files.last_mut() {
                    text.push_str(line);
                    text.push('\n');
                }
            }
            programs.push(Program {
                group: group.to_string(),
                name: name.to_string(),
                files,
                out,
            });
        }
    }
    assert!(programs.len() >= MIN_PROGRAMS, "{}", programs.len());
    programs
}

impl Program {
    fn directives(&self, key: &str) -> Vec<&str> {
        let lines = self.files[0].1.lines();
        lines
            .map_while(|line| line.strip_prefix("// "))
            .filter_map(|line| line.split_once(": "))
            .filter_map(|(k, value)| (k == key).then_some(value))
            .collect()
    }

    fn exit(&self) -> i32 {
        let exit = self.directives("exit");
        exit.first().map_or(0, |n| n.parse().expect("exit: N"))
    }

    /// Writes the files under `top`; the path of the program.
    fn write(&self, top: &Path) -> PathBuf {
        let dir: String = self.name.replace('.', "_");
        let dir = top.join(&self.group).join(dir);
        let _ = std::fs::remove_dir_all(&dir);
        for (name, text) in &self.files {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
            std::fs::write(&path, text).expect("a file");
        }
        dir.join(&self.name)
    }
}

/// A new directory. Its package.json has no `type` and its tsconfig.json no option, so none above it
/// counts. One program is in no project at all: its test needs an entry that no tsconfig.json lists.
fn directory(test: &str) -> PathBuf {
    let top = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("typescript-{test}"));
    let _ = std::fs::remove_dir_all(&top);
    std::fs::create_dir_all(&top).expect("a directory");
    std::fs::write(top.join("package.json"), "{}\n").expect("package.json");
    let project = r#"{ "exclude": ["*/the_entry_is_in_no_project*"] }"#;
    std::fs::write(top.join("tsconfig.json"), project).expect("tsconfig.json");
    top
}

/// Runs `cmd`; past [`LIMIT`] the run is stopped, and has no exit status.
fn run(mut cmd: Command, scratch: &Path) -> Output {
    let (out, err) = (scratch.with_extension("1"), scratch.with_extension("2"));
    let file = |path: &Path| Stdio::from(std::fs::File::create(path).expect("a file"));
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(file(&out))
        .stderr(file(&err))
        .spawn()
        .expect("the program starts");
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("a status") {
            break status.code();
        }
        if start.elapsed() > LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let text = |path: &Path| {
        let bytes = std::fs::read(path).expect("the output");
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Output {
        code: status,
        stdout: text(&out),
        stderr: text(&err),
    }
}

/// Runs `check` for each program on a few threads, and fails with all texts that it gives.
fn each(programs: &[Program], check: impl Fn(&Program) -> String + Sync) {
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(String::new());
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(program) = programs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let failure = check(program);
                    if !failure.is_empty() {
                        let mut all = failures.lock().expect("no panic");
                        let _ = write!(all, "\n==== {}/{}\n{failure}", program.group, program.name);
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().expect("no panic");
    assert!(failures.is_empty(), "{failures}");
}

fn through_ep9rt(test: &str, args: &[&str]) {
    let top = directory(test);
    each(&programs(), |program| {
        let path = program.write(&top);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ep9rt"));
        cmd.args(args).arg(&path);
        let out = run(cmd, &path);
        let mut failure = String::new();
        if out.code != Some(program.exit()) {
            let _ = writeln!(failure, "exit {:?}\n{}", out.code, out.stderr);
        }
        if out.stdout != program.out {
            let _ = writeln!(
                failure,
                "--- expected\n{}--- got\n{}--- stderr\n{}",
                program.out, out.stdout, out.stderr
            );
        }
        for text in program.directives("stderr") {
            if !out.stderr.contains(text) {
                let _ = writeln!(failure, "no {text:?} in stderr: {}", out.stderr);
            }
        }
        for at in program.directives("error-at") {
            if !out
                .stderr
                .starts_with(&format!("{}:{at}: ", path.display()))
            {
                let _ = writeln!(failure, "not at {at}: {}", out.stderr);
            }
        }
        if out.stderr.contains("panicked") || out.stderr.contains("internal error") {
            let _ = writeln!(failure, "{}", out.stderr);
        }
        failure
    });
}

#[test]
fn programs_print_what_node_prints() {
    through_ep9rt("plain", &[]);
}

#[test]
fn programs_print_the_same_under_gc_stress() {
    through_ep9rt("stress", &[&format!("--gc-stress={STRESS}")]);
}

#[test]
fn node_prints_the_expected_output() {
    let node = std::env::var("EP9_NODE").unwrap_or_else(|_| "node".into());
    let version = Command::new(&node).arg("--version").output();
    let version = version.map_or_else(
        |_| "not installed".into(),
        |out| String::from_utf8_lossy(&out.stdout).trim().to_string(),
    );
    println!("node {version}");
    if !version.starts_with("v24.") {
        println!("skip: the check needs node 24 (set EP9_NODE to its path)");
        return;
    }
    let top = directory("node");
    each(&programs(), |program| {
        if program
            .directives("node")
            .iter()
            .any(|v| v.starts_with("no"))
        {
            return String::new();
        }
        let path = program.write(&top);
        let mut cmd = Command::new(&node);
        cmd.args(["--no-warnings", "--experimental-transform-types"]);
        cmd.arg(&path).env_remove("NODE_OPTIONS");
        let out = run(cmd, &path);
        if out.code == Some(program.exit()) && out.stdout == program.out {
            return String::new();
        }
        format!(
            "exit {:?}\n--- node\n{}{}",
            out.code, out.stdout, out.stderr
        )
    });
}

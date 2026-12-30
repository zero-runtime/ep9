//! The end of the process of a run (`src/run.rs` `main`, `ep9_rt::cli`): the thread of the isolate
//! ends the process itself, and a release build gives the memory of the run back as a whole. So each
//! way out of a run is here: all of the output is written first, also to a reader that is slow, the
//! `exit` listeners run, the exit status is that of the run, and the report of `--tier-report` comes
//! once, as the last line. (The client of a server that ends is in `run.rs`: CI runs that file in a
//! release build too, on Windows also.)

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

fn command(args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ep9"));
    c.args(args)
        .env_remove("EP9_CLI_FAULT")
        .env_remove("EP9_RT_FAULT")
        .env_remove("EP9_RT_TRACE")
        .env_remove("RUST_BACKTRACE")
        .env("PORT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

fn file(name: &str, text: &str) -> String {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("end_of_run");
    std::fs::create_dir_all(&dir).expect("a folder");
    let path = dir.join(name);
    std::fs::write(&path, text).expect("a program");
    path.display().to_string()
}

/// Where the output of a run goes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum To {
    /// A pipe that is read at once.
    Pipe,
    /// A pipe that is full before the first read, and again and again after that.
    SlowPipe,
    File,
    /// A pipe that nobody reads: the reader closed it.
    ClosedPipe,
}

/// Runs `ep9` with `args`: the exit status, stdout (empty for [`To::ClosedPipe`]) and stderr. Two
/// tests that run at the same time give 2 different `name`s.
fn run(name: &str, args: &[&str], to: To) -> (Option<i32>, String, String) {
    let mut c = command(args);
    let out = file(&format!("{name}.out"), "");
    if to == To::File {
        c.stdout(std::fs::File::create(&out).expect("a file"));
    }
    let mut child = c.spawn().expect("ep9 starts");
    let mut stdout = Vec::new();
    match to {
        To::Pipe | To::File => {}
        To::SlowPipe => {
            let mut pipe = child.stdout.take().expect("stdout");
            let mut part = vec![0; 48 << 10];
            loop {
                std::thread::sleep(Duration::from_millis(3));
                match pipe.read(&mut part).expect("a read") {
                    0 => break,
                    n => stdout.extend_from_slice(&part[..n]),
                }
            }
        }
        To::ClosedPipe => drop(child.stdout.take()),
    }
    let o = child.wait_with_output().expect("the end of the run");
    stdout.extend_from_slice(&o.stdout);
    if to == To::File {
        stdout = std::fs::read(&out).expect("the file");
    }
    (
        o.status.code(),
        String::from_utf8(stdout).expect("text"),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// (name, text of a program, exit status, a part of stderr): it ends with 1 MB of output behind it.
const ENDS: [(&str, &str, i32, &str); 6] = [
    ("ends", "", 0, ""),
    ("throws", "throw new RangeError('the end');", 1, "the end"),
    (
        "throws_in_a_job",
        "Promise.resolve().then(() => { throw new RangeError('in a job'); });",
        1,
        "in a job",
    ),
    (
        "rejects",
        "Promise.reject(new RangeError('no handler'));",
        1,
        "no handler",
    ),
    (
        "keeps_memory",
        "globalThis.kept = Array.from({ length: 50000 }, (_, i) => ({ i, s: 'x' + i }));",
        0,
        "",
    ),
    (
        "with_eval_and_buffers",
        "globalThis.f = new Function('a', 'return a + 1'); eval('f(1)');
         globalThis.b = new Float64Array(100000).fill(1);",
        0,
        "",
    ),
];

#[test]
fn the_output_and_the_status_of_a_run_come_before_the_end_of_the_process() {
    for (name, text, status, error) in ENDS {
        let path = file(
            &format!("{name}.js"),
            &format!("for (let i = 0; i < 16000; i++) print(String(i).padStart(63, '.'));\n{text}"),
        );
        for args in [&[path.as_str()][..], &["run", path.as_str()]] {
            for to in [To::Pipe, To::SlowPipe, To::File, To::ClosedPipe] {
                let (code, stdout, stderr) = run(name, args, to);
                assert_eq!(code, Some(status), "{args:?} {to:?}: {stderr}");
                assert!(stderr.contains(error), "{args:?} {to:?}: {stderr}");
                // (A build with counts prints them there too.)
                let failed = stderr.contains("Error");
                assert_eq!(failed, !error.is_empty(), "{args:?} {to:?}: {stderr}");
                if to != To::ClosedPipe {
                    assert_eq!(stdout.len(), 16000 * 64, "{args:?} {to:?}");
                    assert!(stdout.ends_with("15999\n"), "{args:?} {to:?}");
                }
            }
        }
    }
}

/// (text of a program, the code that an `exit` listener gets, exit status): the values of node 24.
const EXITS: [(&str, u8, i32); 12] = [
    ("", 0, 0),
    ("process.exitCode = 5;", 5, 5),
    ("process.exit(4);", 4, 4),
    ("Promise.resolve().then(() => process.exit(6));", 6, 6),
    (
        "setTimeout(() => process.exit(7), 1); setInterval(() => {}, 1000);",
        7,
        7,
    ),
    ("throw new RangeError('the end');", 1, 1),
    (
        "setTimeout(() => { throw new RangeError('in a timer'); }, 1);",
        1,
        1,
    ),
    ("Promise.reject(new RangeError('no handler'));", 1, 1),
    (
        "process.exitCode = 5; throw new RangeError('the end');",
        1,
        1,
    ),
    (
        "process.exitCode = 5; setImmediate(() => process.exit());",
        5,
        5,
    ),
    ("process.on('exit', () => { process.exitCode = 9; });", 0, 9),
    ("process.on('exit', () => process.exit(8));", 0, 8),
];

/// The `exit` listener writes 1 MB, and the reader is slow.
#[test]
fn the_exit_listeners_and_the_exit_status_of_each_end() {
    for (i, (text, code, status)) in EXITS.into_iter().enumerate() {
        let name = format!("exits_{i}");
        let path = file(
            &format!("{name}.js"),
            &format!(
                "process.on('exit', (code) => {{
                    console.log('x'.repeat(1 << 20));
                    console.log('exit', code);
                 }});
                 {text}"
            ),
        );
        let (got, stdout, stderr) = run(&name, &["run", &path], To::SlowPipe);
        assert_eq!(got, Some(status), "{text}: {stderr}");
        let end = format!("x\nexit {code}\n");
        assert!(stdout.ends_with(&end), "{text}: {stderr}");
        assert_eq!(stdout.len(), (1 << 20) - 1 + end.len(), "{text}");
        let failed = stderr.contains("RangeError");
        assert_eq!(failed, text.contains("RangeError"), "{text}: {stderr}");
    }
}

#[test]
fn process_exit_ends_a_run_with_a_timer_and_a_server() {
    let text = "
        const server = Ep9.serve({ port: 0, fetch: () => new Response('') });
        setInterval(() => {}, 1000);
        process.on('exit', (code) => console.log('exit', code, typeof server));
        setTimeout(() => { console.log('timer'); process.exit(7); }, 1);";
    let path = file("process_exit.js", text);
    let (code, stdout, stderr) = run("process_exit", &["run", &path], To::Pipe);
    assert_eq!(code, Some(7), "{stdout}{stderr}");
    assert_eq!(stdout.trim_end(), "timer\nexit 7 object", "{stderr}");
}

/// A run, a throw, a text that does not compile and a file that is not there: each has 1 report.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn the_tier_report_is_the_last_line_of_each_end() {
    let missing = file("missing.js", "");
    std::fs::remove_file(&missing).expect("the file was made");
    for (args, status) in [
        (&["-e", "print(1)"][..], 0),
        (&["-e", "throw 1"], 1),
        (&["-e", "let let"], 1),
        (&[missing.as_str()], 2),
    ] {
        let mut all = vec!["--tier=baseline", "--tier-report"];
        all.extend(args);
        let (code, _, stderr) = run("report", &all, To::Pipe);
        assert_eq!(code, Some(status), "{args:?}: {stderr}");
        let last = stderr.lines().last().expect("a report");
        assert!(last.starts_with("ep9: t1 compiled="), "{args:?}: {stderr}");
        let same = stderr.matches("ep9: t1 compiled=").count();
        assert_eq!(same, 1, "{args:?}: {stderr}");
    }
}

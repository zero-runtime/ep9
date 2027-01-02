//! `ep9 run`: the runtime `ep9_rt` in the `ep9` binary (H40 stage 6).
//!
//! `ep9 run` and the dev binary `ep9rt` are one command line (`ep9_rt::cli`) in 2 binaries, so they
//! must give the same results. The tests of `ep9_rt` hold `ep9rt`; here `ep9 run` runs the same
//! programs against the same `.out` files:
//!
//! ```text
//! crates/ep9_rt/tests/e2e/<group>/*.js|.mjs|.cjs   programs in node's format
//! crates/ep9_rt/tests/hono/*.mjs                   the HONO-SET programs
//! ```
//!
//! with the directives of `crates/ep9_rt/tests/e2e.rs` (`exit: N`, `stderr: TEXT`). One more test
//! runs each hono program through `ep9 run` and through an `ep9rt` binary: stdout, stderr and the
//! exit status must be equal. A test of this crate cannot build `ep9rt`, so that test is ignored by
//! default, and it fails with no env var `EP9_RT_BIN` (the path of the binary, from the repo root if
//! it is relative). The rt job of CI runs it in each leg (debug, jitless, release):
//!
//! ```text
//! cargo build --locked -p ep9_rt --bin ep9rt
//! EP9_RT_BIN=target/debug/ep9rt cargo test --locked -p ep9_cli --test run -- --include-ignored
//! ```
//!
//! Limits, so no test waits for ever: a child process is killed after 120 s; a socket has 10 s for
//! each read and write. Every child gets its own `PORT` (0: a free port, if the test says no other
//! one), so no test binds port 3000.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const LIFE: Duration = Duration::from_secs(120);
const SOCKET: Duration = Duration::from_secs(10);

/// At least this many programs of each set (a walk that finds none fails).
const MIN_E2E: usize = 20;
const MIN_HONO: usize = 73;

#[derive(Debug, PartialEq, Eq)]
struct Out {
    /// `None`: killed (also at the time limit).
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// `<bin> <args>` with `PORT` = 0 and then `env`.
fn command(bin: &Path, args: &[&str], env: &[(&str, &str)]) -> Command {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .env_remove("EP9_RT_TRACE")
        .env_remove("EP9_RT_FAULT")
        .env_remove("NODE_DEBUG")
        .env_remove("RUST_BACKTRACE")
        .env("PORT", "0")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn read_all(from: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = from {
            let _ = r.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    })
}

/// Waits for the end of `child`; kills it after [`LIFE`].
fn exit_code(child: &mut Child) -> Option<i32> {
    let t0 = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.code(),
            Ok(None) if t0.elapsed() < LIFE => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                eprintln!("time guard: the process is killed");
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn output(mut cmd: Command) -> Out {
    let mut child = cmd.spawn().expect("the binary starts");
    let stdout = read_all(child.stdout.take());
    let stderr = read_all(child.stderr.take());
    Out {
        code: exit_code(&mut child),
        stdout: stdout.join().expect("stdout"),
        stderr: stderr.join().expect("stderr"),
    }
}

fn ep9_bin() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_ep9"))
}

fn ep9(args: &[&str]) -> Out {
    output(command(ep9_bin(), args, &[]))
}

fn ep9_env(args: &[&str], env: &[(&str, &str)]) -> Out {
    output(command(ep9_bin(), args, env))
}

// ---- the programs of ep9_rt --------------------------------------------------------------------

/// `crates/ep9_rt/tests`, with no `..`: programs compare their path with `__filename`.
fn rt_tests() -> PathBuf {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent();
    crates.expect("crates/").join("ep9_rt/tests")
}

/// The program files of `dir` (depth 1: deeper files are helpers).
fn programs(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|e| e.expect("a dir entry").path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .is_some_and(|e| e == "js" || e == "mjs" || e == "cjs")
        })
        .collect();
    files.sort();
    files
}

/// Runs `f` over `items` on a few threads; returns the failure texts.
fn par_check(items: &[PathBuf], f: impl Fn(&Path) -> Vec<String> + Sync) -> Vec<String> {
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let errs = f(item);
                    failures.lock().expect("lock").extend(errs);
                }
            });
        }
    });
    failures.into_inner().expect("lock")
}

/// The failures of `got`, a run of `file`, against its `.out` file and its directives.
fn check(file: &Path, got: &Out) -> Vec<String> {
    let src = std::fs::read_to_string(file).expect("read the program");
    let want = std::fs::read_to_string(file.with_extension("out")).expect("read the .out file");
    let mut exit = 0;
    let mut errs = Vec::new();
    for line in src.lines().map_while(|l| l.strip_prefix("// ")) {
        match line.split_once(':') {
            Some(("exit", v)) => exit = v.trim().parse().expect("exit: <number>"),
            Some(("stderr", v)) => {
                let text = v.strip_prefix(' ').unwrap_or(v);
                if !got.stderr.contains(text) {
                    errs.push(format!("stderr has no {text:?}"));
                }
            }
            _ => {}
        }
    }
    if got.code != Some(exit) {
        errs.push(format!("exit {:?}, want {exit}", got.code));
    }
    if got.stdout != want {
        errs.push(format!("stdout differs; want\n{want}"));
    }
    if errs.is_empty() {
        return errs;
    }
    vec![format!(
        "{}: {}\n--- stdout\n{}--- stderr\n{}",
        file.display(),
        errs.join("; "),
        got.stdout,
        got.stderr
    )]
}

fn run(bin: &Path, sub: &[&str], file: &Path) -> Out {
    let path = file.display().to_string();
    let args: Vec<&str> = sub.iter().copied().chain([path.as_str()]).collect();
    output(command(bin, &args, &[]))
}

#[test]
fn the_programs_of_ep9rt_give_the_same_results() {
    let e2e = rt_tests().join("e2e");
    let mut files = Vec::new();
    for group in std::fs::read_dir(&e2e).expect("read tests/e2e") {
        let group = group.expect("a dir entry").path();
        if group.is_dir() {
            files.extend(programs(&group));
        }
    }
    assert!(files.len() >= MIN_E2E, "{} programs", files.len());
    let failures = par_check(&files, |f| check(f, &run(ep9_bin(), &["run"], f)));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    println!("{} programs passed", files.len());
}

/// Each function compiles at its first call (`--lazy-files=force`) and runs in T1 from the start:
/// the feedback, the positions and the frames of a function that compiled alone are those of a
/// whole unit.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn lazy_files_give_the_same_results_in_t1() {
    let e2e = rt_tests().join("e2e");
    let mut files = Vec::new();
    for group in ["lazy_files", "cjs", "node", "stack", "timers", "turn"] {
        files.extend(programs(&e2e.join(group)));
    }
    assert!(files.len() >= 20, "{} programs", files.len());
    let args = ["run", "--force-tier=baseline", "--lazy-files=force"];
    let failures = par_check(&files, |f| check(f, &run(ep9_bin(), &args, f)));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn hono_programs() -> Vec<PathBuf> {
    let files = programs(&rt_tests().join("hono"));
    assert!(files.len() >= MIN_HONO, "{} programs", files.len());
    files
}

#[test]
fn the_hono_programs_give_the_same_results() {
    let files = hono_programs();
    let failures = par_check(&files, |f| check(f, &run(ep9_bin(), &["run"], f)));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    println!("{} hono programs passed", files.len());
}

#[test]
#[ignore = "needs EP9_RT_BIN, the path of an ep9rt of the same build"]
fn ep9_run_is_equal_to_ep9rt_on_the_hono_programs() {
    let bin = std::env::var_os("EP9_RT_BIN").expect("EP9_RT_BIN: the path of an ep9rt binary");
    let bin = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(bin);
    let files = hono_programs();
    let failures = par_check(&files, |f| {
        let (got, want) = (run(ep9_bin(), &["run"], f), run(&bin, &[], f));
        if got == want {
            return Vec::new();
        }
        vec![format!(
            "{}: ep9 run and ep9rt differ\n--- ep9 run\n{got:?}\n--- ep9rt\n{want:?}",
            f.display()
        )]
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    println!("{} programs: equal to {}", files.len(), bin.display());
}

// ---- the command line --------------------------------------------------------------------------

/// A directory of one test, with files; removed at the end.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[(&str, &str)]) -> Dir {
        let dir = std::env::temp_dir().join(format!("ep9-run-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a test directory");
        for (file, text) in files {
            std::fs::write(dir.join(file), text).expect("a test file");
        }
        Dir(dir)
    }

    fn path(&self, file: &str) -> String {
        self.0.join(file).display().to_string()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_script_gets_its_arguments_and_gives_its_exit_code() {
    let dir = Dir::new(
        "args",
        &[
            (
                "args.js",
                "console.log(typeof require, process.argv.length, ...process.argv.slice(2));\n",
            ),
            ("exit.js", "setTimeout(() => process.exit(3), 1);\n"),
            ("code.mjs", "process.exitCode = 4;\n"),
        ],
    );
    let file = dir.path("args.js");
    // Behind the file, every argument is the program's.
    let o = ep9(&["run", &file, "--port", "x", "run", "--help"]);
    assert_eq!(
        (o.code, o.stdout.as_str(), o.stderr.as_str()),
        (Some(0), "function 6 --port x run --help\n", "")
    );
    assert_eq!(ep9(&["run", &dir.path("exit.js")]).code, Some(3));
    assert_eq!(ep9(&["run", &dir.path("code.mjs")]).code, Some(4));
    let o = ep9(&["run", "-e", "console.log(process.argv.slice(1))", "a"]);
    assert_eq!((o.code, o.stdout.as_str()), (Some(0), "[ 'a' ]\n"));
}

#[test]
fn a_thrown_error_is_exit_1_with_its_place() {
    let dir = Dir::new(
        "throw",
        &[
            (
                "throw.js",
                "console.log('before');\nthrow new TypeError('boom');\n",
            ),
            (
                "reject.mjs",
                "await 0;\nawait Promise.reject(new Error('no'));\n",
            ),
            ("syntax.js", "let;;\nlet let = 1;\n"),
        ],
    );
    let o = ep9(&["run", &dir.path("throw.js")]);
    assert_eq!((o.code, o.stdout.as_str()), (Some(1), "before\n"));
    // The path of the report is the real path (a temp dir can be a link).
    let first = o.stderr.lines().next().unwrap_or("");
    assert!(
        first.ends_with("throw.js:2:7: Uncaught TypeError: boom"),
        "{}",
        o.stderr
    );
    let o = ep9(&["run", &dir.path("reject.mjs")]);
    assert_eq!((o.code, o.stdout.as_str()), (Some(1), ""));
    assert!(o.stderr.contains("Uncaught Error: no"), "{}", o.stderr);
    let o = ep9(&["run", &dir.path("syntax.js")]);
    assert_eq!((o.code, o.stdout.as_str()), (Some(1), ""));
    assert!(o.stderr.contains("SyntaxError"), "{}", o.stderr);
}

#[test]
fn usage_and_io_errors_are_exit_2_and_a_panic_is_70() {
    for (args, text) in [
        (&["run"][..], "ep9 run: no file and no -e\n"),
        (&["run", "--nope", "a.js"], "ep9 run: unknown flag "),
        (
            &["run", "--port", "x", "a.js"],
            "ep9 run: bad --port value ",
        ),
        (
            &["run", "--port=65536", "a.js"],
            "ep9 run: bad --port value ",
        ),
    ] {
        let o = ep9(args);
        assert_eq!((o.code, o.stdout.as_str()), (Some(2), ""), "{args:?}");
        assert!(o.stderr.starts_with(text), "{args:?}: {}", o.stderr);
        assert!(o.stderr.contains("usage: ep9 run "), "{}", o.stderr);
    }
    let o = ep9(&["run", "no-such-file-for-ep9-run.js"]);
    assert_eq!((o.code, o.stdout.as_str()), (Some(2), ""), "{}", o.stderr);
    assert!(
        o.stderr.contains("no-such-file-for-ep9-run.js"),
        "{}",
        o.stderr
    );
    let o = ep9_env(&["run", "-e", "print(1)"], &[("EP9_RT_FAULT", "panic")]);
    assert_eq!((o.code, o.stdout.as_str()), (Some(70), ""));
    assert!(
        o.stderr
            .starts_with("ep9 run: internal error: injected panic (EP9_RT_FAULT=panic)"),
        "{}",
        o.stderr
    );
}

/// The forms with no `run` word do not change: one script in the bare engine, with no runtime.
#[test]
fn the_script_forms_have_no_runtime() {
    let src = "print(typeof process, typeof setTimeout, typeof require, typeof Ep9);\n";
    let dir = Dir::new("bare", &[("run", src)]);
    let want = "undefined undefined undefined undefined\n";
    let o = ep9(&["-e", src]);
    assert_eq!((o.code, o.stdout.as_str()), (Some(0), want));
    let o = ep9(&[&dir.path("run")]);
    assert_eq!((o.code, o.stdout.as_str()), (Some(0), want));
    // In its directory, the script `run` needs `./`.
    let mut cmd = command(ep9_bin(), &["./run"], &[]);
    cmd.current_dir(&dir.0);
    let o = output(cmd);
    assert_eq!((o.code, o.stdout.as_str()), (Some(0), want));
    let o = ep9(&["run", "-e", src]);
    let want = "object function function object\n";
    assert_eq!((o.code, o.stdout.as_str()), (Some(0), want));
}

// ---- the default export ------------------------------------------------------------------------

/// A module with a default `fetch`: /stop ends the process with exit code 5.
const APP: &str = "\
export default {
  fetch(req) {
    const { pathname } = new URL(req.url);
    if (pathname === '/stop') setImmediate(() => process.exit(5));
    return new Response(`${req.method} ${pathname}`, { headers: { 'x-app': 'yes' } });
  },
};
";

/// The status line, the header lines and the body of GET `path` (the server closes).
fn get(port: u16, path: &str) -> String {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut s = TcpStream::connect_timeout(&addr, SOCKET).expect("connect");
    s.set_read_timeout(Some(SOCKET)).expect("a read timeout");
    s.set_write_timeout(Some(SOCKET)).expect("a write timeout");
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n").as_bytes())
        .expect("a write");
    // To the end of the connection. A reset counts as the end, as in the harness of ep9rt
    // (crates/ep9_rt/tests/serve.rs `rest`): /stop ends the process before ep9 closes the socket,
    // and the OS may then send a reset (Windows).
    let mut answer = Vec::new();
    let mut part = [0; 4096];
    loop {
        match s.read(&mut part) {
            Ok(0) => break,
            Ok(n) => answer.extend_from_slice(&part[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                ) =>
            {
                break;
            }
            Err(e) => panic!("no end of the answer: {e}"),
        }
    }
    String::from_utf8(answer).expect("UTF-8")
}

/// Kills the process (a test that failed leaves none).
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts `ep9 run <args>` with the env var `PORT`, asks 2 paths and stops it; gives the port.
fn serves(args: &[&str], port_var: &str) -> u16 {
    let args: Vec<&str> = ["run"].iter().chain(args).copied().collect();
    let mut server = Server(
        command(ep9_bin(), &args, &[("PORT", port_var)])
            .spawn()
            .expect("ep9 starts"),
    );
    // The watchdog: a server that never prints its line is killed, which ends the read below.
    let mut err = BufReader::new(server.0.stderr.take().expect("stderr"));
    let (line_tx, line_rx) = std::sync::mpsc::channel();
    let rest = std::thread::spawn(move || {
        let mut line = String::new();
        let _ = err.read_line(&mut line);
        let _ = line_tx.send(line);
        let mut rest = String::new();
        let _ = err.read_to_string(&mut rest);
        rest
    });
    let line = line_rx.recv_timeout(LIFE).expect("a line on stderr");
    let port: u16 = line
        .strip_prefix("ep9rt: listening on http://127.0.0.1:")
        .and_then(|p| p.trim_end().parse().ok())
        .unwrap_or_else(|| panic!("{args:?}: no listening line: {line:?}"));
    let answer = get(port, "/a/b");
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
    assert!(answer.contains("\r\nx-app: yes\r\n"), "{answer}");
    assert!(answer.ends_with("\r\n\r\nGET /a/b"), "{answer}");
    assert!(get(port, "/stop").ends_with("\r\n\r\nGET /stop"));
    assert_eq!(exit_code(&mut server.0), Some(5), "{args:?}");
    assert_eq!(rest.join().expect("stderr"), "", "{args:?}");
    port
}

#[test]
fn a_default_fetch_is_served_at_port_then_port_var() {
    let dir = Dir::new("serve", &[("app.mjs", APP)]);
    let app = dir.path("app.mjs");
    // A port that is in use: a run that takes it fails.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a listener");
    let busy = listener.local_addr().expect("its address").port();
    let busy_var = busy.to_string();
    // --port wins over PORT.
    assert_ne!(serves(&["--port", "0", &app], &busy_var), busy);
    assert_ne!(serves(&["--port=0", &app], &busy_var), busy);
    // PORT, if there is no --port.
    assert_ne!(serves(&[&app], "0"), 0);
    let o = ep9_env(&["run", &app], &[("PORT", &busy_var)]);
    assert_eq!((o.code, o.stdout.as_str()), (Some(1), ""), "{}", o.stderr);
    assert!(o.stderr.contains("EADDRINUSE"), "{}", o.stderr);
    // -e code is not served: the run ends.
    let o = ep9(&["run", "--module", "--port", "0", "-e", APP]);
    assert_eq!(
        o,
        Out {
            code: Some(0),
            stdout: String::new(),
            stderr: String::new()
        }
    );
}

/// The order --port, PORT, 3000, with no listen: the usage text names the default port.
#[test]
fn the_default_port_is_port_var_then_3000() {
    for (var, want) in [
        ("8080", "default 8080"),
        ("0", "default 0"),
        ("", "default 3000"),
        ("x", "default 3000"),
        ("65536", "default 3000"),
    ] {
        let o = ep9_env(&["run", "--help"], &[("PORT", var)]);
        assert_eq!((o.code, o.stderr.as_str()), (Some(0), ""));
        assert!(o.stdout.starts_with("usage: ep9 run "), "{}", o.stdout);
        assert!(o.stdout.contains(want), "PORT={var:?}: {}", o.stdout);
    }
    let mut cmd = command(ep9_bin(), &["run", "--help"], &[]);
    cmd.env_remove("PORT");
    let o = output(cmd);
    assert!(o.stdout.contains("default 3000"), "{}", o.stdout);
    let o = ep9(&["--help"]);
    assert!(
        o.stdout.contains("ep9 run [options] <file>"),
        "{}",
        o.stdout
    );
}

// ---- the T1 flags of `ep9 run` -----------------------------------------------------------------

/// The count `compiled=N` of the T1 report line, if the last stderr line is one.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
fn t1_compiled(stderr: &str) -> Option<u64> {
    let last = stderr.lines().last()?;
    let rest = last.strip_prefix("ep9: t1 compiled=")?;
    rest.split(' ').next()?.parse().ok()
}

#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn tier_flags_compile_t1_and_report() {
    let forced_src =
        "function f(x) { return x + 1; } let s = 0; for (let i = 0; i < 5; i++) s = f(s); print(s)";
    for args in [
        &[
            "run",
            "--force-tier=baseline",
            "--tier-report",
            "-e",
            forced_src,
        ][..],
        &[
            "run",
            "--force-tier",
            "baseline",
            "--tier-report",
            "-e",
            forced_src,
        ][..],
    ] {
        let o = ep9(args);
        assert_eq!(o.code, Some(0), "{args:?}: {}", o.stderr);
        assert_eq!(o.stdout, "5\n", "{args:?}");
        let n = t1_compiled(&o.stderr);
        assert!(n.is_some_and(|n| n >= 1), "{args:?}: {n:?}: {}", o.stderr);
    }

    let hot_src = "function f(n) { let s = 0; for (let i = 0; i < n; i++) s += i; return s; }
                   let r = 0; for (let k = 0; k < 20; k++) r = (r + f(5000)) | 0; print(r)";
    let plain = ep9(&["run", "-e", hot_src]);
    assert_eq!(plain.code, Some(0), "{}", plain.stderr);
    for args in [
        &["run", "--tier=baseline", "--tier-report", "-e", hot_src][..],
        &["run", "--tier", "baseline", "--tier-report", "-e", hot_src][..],
    ] {
        let o = ep9(args);
        assert_eq!(o.code, Some(0), "{args:?}: {}", o.stderr);
        assert_eq!(o.stdout, plain.stdout, "{args:?}");
        let n = t1_compiled(&o.stderr);
        assert!(n.is_some_and(|n| n >= 1), "{args:?}: {n:?}: {}", o.stderr);
    }
}

#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn tier_report_prints_when_js_calls_process_exit() {
    let o = ep9(&[
        "run",
        "--tier=baseline",
        "--tier-report",
        "-e",
        "process.exit(3)",
    ]);
    assert_eq!((o.code, o.stdout.as_str()), (Some(3), ""), "{}", o.stderr);
    assert!(
        t1_compiled(&o.stderr).is_some(),
        "no T1 report line: {}",
        o.stderr
    );

    let o = ep9(&[
        "run",
        "--force-tier=baseline",
        "--tier-report",
        "-e",
        "function f(x) { return x + 1; } f(1); process.exit(3)",
    ]);
    assert_eq!((o.code, o.stdout.as_str()), (Some(3), ""), "{}", o.stderr);
    assert!(
        t1_compiled(&o.stderr).is_some_and(|n| n >= 1),
        "{}",
        o.stderr
    );

    // Even with EP9_RT_TRACE=startup, the T1 summary stays the final stderr line.
    let traced = ep9_env(
        &[
            "run",
            "--force-tier=baseline",
            "--tier-report",
            "-e",
            "function f(x) { return x + 1; } f(1);",
        ],
        &[("EP9_RT_TRACE", "startup")],
    );
    assert_eq!(traced.code, Some(0), "{}", traced.stderr);
    assert!(
        traced.stderr.contains("ep9rt-trace: exit "),
        "{}",
        traced.stderr
    );
    assert!(
        t1_compiled(&traced.stderr).is_some_and(|n| n >= 1),
        "T1 report not final stderr line with EP9_RT_TRACE=startup:\n{}",
        traced.stderr
    );
}

#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn tier_report_preserves_exit_status_with_closed_stderr() {
    for (src, want_code, want_out) in [
        ("print('done')", 0, "done\n"),
        ("print('done'); process.exit(3)", 3, "done\n"),
    ] {
        let (reader, writer) = std::io::pipe().expect("pipe");
        drop(reader);
        let mut cmd = command(
            ep9_bin(),
            &["run", "--force-tier=baseline", "--tier-report", "-e", src],
            &[],
        );
        cmd.stderr(Stdio::from(writer));
        let mut child = cmd.spawn().expect("the binary starts");
        drop(cmd);
        let stdout = read_all(child.stdout.take());
        let code = exit_code(&mut child);
        let stdout = stdout.join().expect("stdout");
        assert_eq!(
            (code, stdout.as_str()),
            (Some(want_code), want_out),
            "{src}"
        );
    }
}

#[cfg(not(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
)))]
#[test]
fn tier_flags_fail_in_a_build_with_no_t1() {
    for args in [
        &["run", "--tier=baseline", "-e", "print(1)"][..],
        &["run", "--tier=baseline", "--tier-report", "-e", "print(1)"][..],
        &["run", "--force-tier=baseline", "-e", "print(1)"][..],
        &[
            "run",
            "--force-tier=baseline",
            "--tier-report",
            "-e",
            "print(1)",
        ][..],
    ] {
        let o = ep9(args);
        assert_eq!(
            (o.code, o.stdout.as_str()),
            (Some(2), ""),
            "{args:?}: {}",
            o.stderr
        );
        assert!(o.stderr.contains("jit"), "{args:?}: {}", o.stderr);
    }
}

#[test]
fn tier_flags_after_entry_go_to_process_argv() {
    let dir = Dir::new(
        "tier-argv",
        &[("argv.js", "console.log(process.argv.slice(2).join(' '));\n")],
    );
    let file = dir.path("argv.js");
    // Works in both jit and jitless builds because flags after <file> do not enable T1.
    let o = ep9(&[
        "run",
        &file,
        "--tier=baseline",
        "--force-tier=baseline",
        "--tier-report",
    ]);
    assert_eq!(
        (o.code, o.stdout.as_str(), o.stderr.as_str()),
        (
            Some(0),
            "--tier=baseline --force-tier=baseline --tier-report\n",
            ""
        )
    );
    let o = ep9(&[
        "run",
        "-e",
        "console.log(process.argv.slice(1).join(' '))",
        "--tier=baseline",
        "--tier-report",
    ]);
    assert_eq!(
        (o.code, o.stdout.as_str(), o.stderr.as_str()),
        (Some(0), "--tier=baseline --tier-report\n", "")
    );
}

#[test]
fn tier_flag_usage_help_and_default_off() {
    for args in [
        &["run", "--tier-report", "-e", "1"][..],
        &["run", "--tier=interpreter", "--tier-report", "-e", "1"][..],
        &["run", "--tier=x", "-e", "1"][..],
        &["run", "--force-tier=x", "-e", "1"][..],
        &["run", "--tier"][..],
        &["run", "--force-tier"][..],
    ] {
        let o = ep9(args);
        assert_eq!(
            (o.code, o.stdout.as_str()),
            (Some(2), ""),
            "{args:?}: {}",
            o.stderr
        );
        assert!(
            o.stderr.contains("usage: ep9 run "),
            "{args:?}: {}",
            o.stderr
        );
        assert!(
            o.stderr.contains("--tier=baseline"),
            "{args:?}: {}",
            o.stderr
        );
    }

    for args in [
        &["run", "--help"][..],
        &["run", "--tier-report", "--help"][..],
    ] {
        let o = ep9(args);
        assert_eq!((o.code, o.stderr.as_str()), (Some(0), ""), "{args:?}");
        assert!(
            o.stdout.contains("--tier=baseline"),
            "{args:?}: {}",
            o.stdout
        );
        assert!(
            o.stdout.contains("--force-tier=baseline"),
            "{args:?}: {}",
            o.stdout
        );
        assert!(o.stdout.contains("--tier-report"), "{args:?}: {}", o.stdout);
    }

    let o = ep9(&[
        "run",
        "-e",
        "function f(x) { return x; } f(1); f(2); print(3)",
    ]);
    assert_eq!(
        (o.code, o.stdout.as_str(), o.stderr.as_str()),
        (Some(0), "3\n", "")
    );
}

/// A server that ends right after its answer: a client that reads after the end of the process still
/// gets the whole answer and a clean end. (Windows resets a connection that the end of a process
/// closes, and the client then loses the bytes that it did not read yet. A release build does not
/// drop the runtime at the end, so it closes the sockets by itself: `ep9_rt::cli`.)
#[test]
fn a_client_gets_the_answer_of_a_run_that_ends() {
    for (end, status) in [
        ("process.exit(3)", 3),
        ("throw new RangeError('the end')", 1),
    ] {
        let text = format!(
            "const server = Ep9.serve({{ port: 0, fetch() {{
                setTimeout(() => {{ {end}; }}, 0);
                return new Response('x'.repeat(60000));
             }} }});
             console.log(server.port);"
        );
        for header in ["", "Connection: close\r\n"] {
            for _ in 0..5 {
                let mut server = Server(
                    command(ep9_bin(), &["run", "-e", &text], &[])
                        .spawn()
                        .expect("ep9 starts"),
                );
                let mut port = String::new();
                BufReader::new(server.0.stdout.take().expect("stdout"))
                    .read_line(&mut port)
                    .expect("the port");
                let port: u16 = port.trim().parse().expect("a port");
                let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
                let mut client = TcpStream::connect_timeout(&addr, SOCKET).expect("connect");
                client.set_read_timeout(Some(SOCKET)).expect("a timeout");
                client
                    .write_all(format!("GET / HTTP/1.1\r\nHost: h\r\n{header}\r\n").as_bytes())
                    .expect("a write");
                assert_eq!(exit_code(&mut server.0), Some(status), "{end}");
                let mut got = Vec::new();
                let read = client.read_to_end(&mut got);
                assert!(
                    read.is_ok() && got.len() > 60000 && got.ends_with(b"xxxx"),
                    "{end} {header:?}: {read:?} after {} bytes",
                    got.len()
                );
            }
        }
    }
}

/// `--force-tier=opt`: a program of `ep9 run` has T2 code, and the programs of the runtime give the same results.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn programs_give_the_same_results_in_t2() {
    let src = "function f(n) { let s = 0; for (let i = 0; i < n; i++) s = (s + i * 3) | 0; return s; } let r; for (let k = 0; k < 9; k++) r = f(50); console.log(r)";
    let o = ep9(&["run", "--force-tier=opt", "--tier-report", "-e", src]);
    assert_eq!(
        (o.code, o.stdout.as_str()),
        (Some(0), "3675\n"),
        "{}",
        o.stderr
    );
    let made = o
        .stderr
        .lines()
        .find_map(|l| l.strip_prefix("ep9: t2 compiled="));
    assert!(made.is_some_and(|m| !m.starts_with("0 ")), "{}", o.stderr);

    let e2e = rt_tests().join("e2e");
    let mut files = Vec::new();
    for group in ["cjs", "node", "stack", "timers", "turn"] {
        files.extend(programs(&e2e.join(group)));
    }
    assert!(files.len() >= 20, "{} programs", files.len());
    let failures = par_check(&files, |f| {
        check(f, &run(ep9_bin(), &["run", "--force-tier=opt"], f))
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    println!(
        "{} programs passed in ep9 run --force-tier=opt",
        files.len()
    );
}

/// `ep9 run -- <file>` accepts `--`, `spawnSync(process.execPath, ['run'])` runs a script named
/// `run` instead of re-dispatching the `ep9 run` subcommand, and ep9-only flags (`--tier`,
/// `--lazy-files`) never leak into `process.execArgv`.
#[test]
fn double_dash_script_named_run_and_clean_exec_argv() {
    let dir = Dir::new(
        "cli-fixes",
        &[
            (
                "dd.js",
                "console.log('DOUBLE_DASH_OK', process.argv.slice(2).join(','));\n",
            ),
            ("run", "console.log('RAN_FILE_OK');\n"),
            (
                "spawn_run.js",
                "const cp = require('node:child_process');\n\
                 const r = cp.spawnSync(process.execPath, ['run'], { encoding: 'utf8' });\n\
                 console.log(r.status, r.stdout.trim());\n",
            ),
            (
                "tier_child.mjs",
                "import { fork } from 'node:child_process';\n\
                 import { Worker } from 'node:worker_threads';\n\
                 if (process.argv[2] === 'child') {\n\
                   process.send(process.execArgv);\n\
                   process.exit(0);\n\
                 }\n\
                 const c = fork(process.argv[1], ['child']);\n\
                 const cm = await new Promise((r) => c.once('message', r));\n\
                 await new Promise((r) => c.once('exit', r));\n\
                 const w = new Worker('const { parentPort } = require(\"node:worker_threads\"); parentPort.postMessage(process.execArgv);', { eval: true, execArgv: process.execArgv });\n\
                 const wm = await new Promise((r) => w.once('message', r));\n\
                 await new Promise((r) => w.once('exit', r));\n\
                 console.log(JSON.stringify({ parent: process.execArgv, child: cm, worker: wm }));\n",
            ),
        ],
    );

    let o = ep9(&["run", "--", &dir.path("dd.js"), "--extra"]);
    assert_eq!(
        (o.code, o.stdout.as_str()),
        (Some(0), "DOUBLE_DASH_OK --extra\n"),
        "{}",
        o.stderr
    );

    let mut cmd = command(ep9_bin(), &["run", &dir.path("spawn_run.js")], &[]);
    cmd.current_dir(&dir.0);
    let o = output(cmd);
    assert_eq!(
        (o.code, o.stdout.as_str()),
        (Some(0), "0 RAN_FILE_OK\n"),
        "{}",
        o.stderr
    );

    let o = ep9_env(
        &["--lazy-files=force", &dir.path("tier_child.mjs")],
        &[("EP9_AS_NODE", "1")],
    );
    assert_eq!(
        (o.code, o.stdout.as_str()),
        (Some(0), "{\"parent\":[],\"child\":[],\"worker\":[]}\n"),
        "{}",
        o.stderr
    );

    #[cfg(feature = "jit")]
    {
        let o = ep9(&["run", "--tier=baseline", &dir.path("tier_child.mjs")]);
        assert_eq!(
            (o.code, o.stdout.as_str()),
            (Some(0), "{\"parent\":[],\"child\":[],\"worker\":[]}\n"),
            "{}",
            o.stderr
        );
    }
}

//! End-to-end tests of the `ep9rt` binary (lane L5 design 12.1 T1.5, T1.6).
//!
//! ```text
//! tests/e2e/<group>/<name>.js|.mjs|.cjs  a program in node's format (rule R4; only at this
//!                                   depth: deeper files are helpers and packages that the
//!                                   programs load); leading `// key: value` lines are directives
//! tests/e2e/package.json            "type": "commonjs", so no package.json above the tree
//!                                   changes the format of a program
//! tests/e2e/<group>/<name>.out      expected stdout of plain node with the preload
//!                                   tests/node_driver.cjs (print, gc; RT call R5)
//! tests/plain/<name>.js, .out       a program that is too slow for a --gc-stress run, with
//!                                   its own test (plain mode only; node checks its .out)
//! tests/hono/<name>.mjs, .out       a HONO-SET program (R40 W2-3): hono 5.0.3 from the
//!                                   vendored tests/hono/node_modules/hono (VENDOR.md);
//!                                   tests/hono/lib/ holds the helper show.mjs (not a program),
//!                                   tests/hono/serve/ the programs of tests/serve.rs
//!
//! directives   exit: N        expected exit status (default 0)
//!              stderr: TEXT   stderr contains TEXT (repeatable)
//!              error-at: L:C  the uncaught error is reported at line L, UTF-16 column C
//!              stress-every: N  the stress run collects before every Nth allocation, not before
//!                             each one (a program with tens of thousands of allocations)
//!              node-flag: F   node runs with the flag F (repeatable; one of NODE_FLAGS;
//!                             ep9rt does not read it): `--expose-internals` for a program
//!                             that reads node's internal modules (ep9rt gives the same
//!                             records through `K`), `--expose-gc` for one that needs node's
//!                             real `gc()`
//!              node: V        the output has texts that change from one node to the next
//!                             (messages): only a node of the version V checks the .out file
//! ```
//!
//! T1.5: every program runs once as is and once with `--gc-stress` (a collection before every
//! allocation, or before every N-th one with `stress-every: N`; the heap verifier after each one). `expected_outputs_match_node` checks every
//! `.out` file and exit status against node (it prints node's version; it fails if node is older
//! than the setup-node pin of ci.yml, and skips with a `skip:` line if node is not installed).
//! A `.out` file is written by the node rule and proven on the VM; a mismatch prints node's
//! stdout. T1.6: every program of `crates/ep9_cli/tests/e2e` runs through `ep9rt --script` (a
//! classic script, the form of the ep9 CLI and of its node driver) and must give its `.out`,
//! exit status and stderr directives (ep9rt adds the timer globals, the keep table, the lazy
//! globals `process` and `console`, the lazy web globals of map M4 W6, such as `EventTarget`
//! (`node/event_target.rs`), those of M4 exit 3 (`Buffer`, `AbortController`, `AbortSignal`:
//! `node/buffer/`, `node/abort.rs`), of the message ports (`MessageChannel`, `MessagePort`,
//! `BroadcastChannel`: `node/worker_threads.rs`), `crypto` (`node/crypto.rs`), the 3 stack trace properties of `Error`
//! (`node/stack.rs`) and
//! the web globals of map M4 W7 and research 38 (`web/`: `TextEncoder`, `TextDecoder`,
//! `URLSearchParams`, `URL`, `URLPattern`), of R40 W2-2 (`atob`, `btoa`, `performance`;
//! `global` in `node/`) and of R40 W2-1 (the lazy globals `Headers`, `Request` and `Response`,
//! `web/fetch/`) to the ep9 CLI's globals, and nothing else).
//!
//! Time guard: every child process (ep9rt and node) runs under [`run_guarded`]: it is killed
//! (its own `Child` handle) after the limit, `EP9_RT_E2E_LIMIT_S` seconds (default
//! [`DEFAULT_LIMIT_S`]; node: at most [`NODE_LIMIT_S`]), and the run is a failure line "timed out after N s".
//!
//! Time budget (a margin check, off when `EP9_RT_E2E_BUDGET_S` is not set): an ep9rt run of
//! [`check_run`] that ends, but after more than `EP9_RT_E2E_BUDGET_S` seconds, is a failure
//! line "took N s, over the budget of B s". The limit stops a run; the budget checks on a known
//! machine (the arm64 VM) that each run ends well inside the limit. CI does not set it: the
//! speed of its runners differs by up to 2x. The gc-stress tests print the time of each run.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The node flags that a `node-flag:` directive can name (any other one fails the walk).
const NODE_FLAGS: [&str; 2] = ["--expose-internals", "--expose-gc"];

/// At least this many ep9rt programs (a walk that finds none fails).
const MIN_PROGRAMS: usize = 20;
/// At least this many ep9 CLI programs (its M0 gate).
const MIN_CLI_PROGRAMS: usize = 150;
/// At least this many HONO-SET programs (R40 W2-3: programs 1-73).
const MIN_HONO: usize = 73;
/// The `--gc-stress=<n>` of the hono programs in a debug build (a collection before every n-th
/// allocation); a release build uses n = 1. The rule of the fetch plan (VM job ff-05): the sum
/// of the debug program times / the 4 test threads of a CI runner <= 360 s, else the smallest n
/// of 4, 16, 64 under it. A CI runner is slower than a VM lane (8 threads). Measured with 20
/// programs at n = 1: the lane sums are 1,795 s (jit) and 1,666 s (jitless; VM job ff-11), / 4 =
/// 449 s and 417 s; this test took 898-1151 s on the linux and windows debug legs of PR #131
/// (macOS: 642 s and 941 s). So linux and windows CI takes 2.0-2.2 times the lane value, and 2.8
/// times on one slow runner.
///
/// With 73 programs at n = 16 the lane sums are 716 s (jit) and 702 s (jitless; VM jobs hset-b
/// and hset-c). With the CI times above that gives about 360-400 s on most legs and 485 s on
/// the slow runner (calculated, not measured): over the 360 s of the rule. 16 stays, because 64
/// tests 4 times fewer allocations and the limit of a CI leg is 151 min.
const HONO_DEBUG_STRESS: u32 = 16;
/// The time limit of one child process in seconds, when `EP9_RT_E2E_LIMIT_S` is not set.
const DEFAULT_LIMIT_S: u64 = 1200;
/// The limit of node, if the other one is not lower: node runs with no GC stress, and all programs together take it
/// less than a minute. On macOS a run of node itself hung once until the end of its limit (`node/child_sync.js`).
const NODE_LIMIT_S: u64 = 180;
/// So long the rest of the output of a killed program can come.
const DRAIN: Duration = Duration::from_secs(5);

fn e2e_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/e2e")
}

fn cli_e2e_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ep9_cli/tests/e2e")
}

fn hono_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/hono")
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|e| e.expect("dir entry").path())
        .collect();
    entries.sort();
    entries
}

/// The ep9rt programs: `tests/e2e/<group>/*.js|*.mjs|*.cjs`.
fn programs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for group in sorted_entries(&e2e_dir()) {
        if !group.is_dir() {
            continue;
        }
        for p in sorted_entries(&group) {
            if p.is_file()
                && p.extension()
                    .is_some_and(|e| e == "js" || e == "mjs" || e == "cjs")
            {
                out.push(p);
            }
        }
    }
    out
}

/// The HONO-SET programs: `tests/hono/*.mjs` (depth 1 only: `lib/` holds helpers and
/// `node_modules/` the vendored hono).
fn hono_programs() -> Vec<PathBuf> {
    sorted_entries(&hono_dir())
        .into_iter()
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "mjs"))
        .collect::<Vec<PathBuf>>()
}

/// The ep9 CLI programs: every `.js` file under its `tests/e2e`.
fn cli_programs() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for p in sorted_entries(dir) {
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|e| e == "js") {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(&cli_e2e_dir(), &mut out);
    out
}

#[derive(Debug, Default)]
struct Directives {
    exit: i32,
    stderr: Vec<String>,
    error_at: Option<String>,
    stress_every: Option<u32>,
    node_flags: Vec<String>,
    node: Option<String>,
}

/// The directives of `src` (the form of `crates/ep9_cli/tests/e2e.rs`).
fn directives(src: &str) -> Directives {
    let mut d = Directives::default();
    for line in src.lines() {
        let Some(rest) = line.strip_prefix("// ") else {
            break;
        };
        let Some((key, value)) = rest.split_once(':') else {
            continue;
        };
        let value = value.strip_prefix(' ').unwrap_or(value);
        match key {
            "exit" => d.exit = value.trim().parse().expect("exit: <number>"),
            "stderr" => d.stderr.push(value.to_string()),
            "error-at" => d.error_at = Some(value.trim().to_string()),
            "node" => d.node = Some(value.trim().to_string()),
            "stress-every" => {
                d.stress_every = Some(value.trim().parse().expect("stress-every: <number>"));
            }
            "node-flag" => {
                let flag = value.trim();
                assert!(
                    NODE_FLAGS.contains(&flag),
                    "node-flag: {flag} is not one of {NODE_FLAGS:?}"
                );
                d.node_flags.push(flag.to_string());
            }
            _ => {}
        }
    }
    d
}

fn rel(p: &Path) -> String {
    p.strip_prefix(e2e_dir())
        .or_else(|_| p.strip_prefix(cli_e2e_dir()))
        .or_else(|_| p.strip_prefix(hono_dir()))
        .unwrap_or(p)
        .display()
        .to_string()
}

/// Runs `f` over `items` on a few threads; returns the failure texts.
fn par_check<T: Sync>(items: &[T], f: impl Fn(&T) -> Vec<String> + Sync) -> Vec<String> {
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism()
        .map_or(2, std::num::NonZero::get)
        .min(8);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else { return };
                    let errs = f(item);
                    if !errs.is_empty() {
                        failures.lock().expect("lock").extend(errs);
                    }
                }
            });
        }
    });
    let mut f = failures.into_inner().expect("lock");
    f.sort();
    f
}

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    /// The run passed the time limit and was killed.
    timed_out: bool,
}

/// The time limit of one child process: `EP9_RT_E2E_LIMIT_S` seconds, else
/// [`DEFAULT_LIMIT_S`].
fn limit() -> Duration {
    let s = std::env::var("EP9_RT_E2E_LIMIT_S")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_LIMIT_S);
    Duration::from_secs(s)
}

/// [`limit`] of node.
fn node_limit() -> Duration {
    limit().min(Duration::from_secs(NODE_LIMIT_S))
}

/// The time budget of one ep9rt run of [`check_run`]: `EP9_RT_E2E_BUDGET_S` seconds; `None`
/// when it is not set. Any other value than a whole number above 0 fails the test (a typo must
/// not turn the check off).
fn budget() -> Option<Duration> {
    let v = std::env::var("EP9_RT_E2E_BUDGET_S").ok()?;
    let s = v
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|s| *s > 0)
        .unwrap_or_else(|| {
            panic!("EP9_RT_E2E_BUDGET_S={v:?}: want a whole number of seconds above 0")
        });
    Some(Duration::from_secs(s))
}

/// Runs `cmd` (stdin null, stdout and stderr piped, each read by its own thread) and waits for
/// it, polling every 20 ms. At `limit` it kills the child through its own `Child` handle (never
/// by name) and marks the output `timed_out`; when the poll itself fails, it kills and waits the
/// same way (so the pipe readers end). A child of the program can have the pipes too and live on: after a kill the
/// output so far counts, [`DRAIN`] later. An `Err` is a spawn failure (node not installed).
fn run_guarded(mut cmd: Command, limit: Duration) -> std::io::Result<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    type Reader = (std::thread::JoinHandle<()>, Arc<Mutex<Vec<u8>>>);
    fn reader<R: Read + Send + 'static>(r: Option<R>) -> Reader {
        let all = Arc::new(Mutex::new(Vec::new()));
        let to = Arc::clone(&all);
        let thread = std::thread::spawn(move || {
            let Some(mut r) = r else { return };
            let mut piece = vec![0; 1 << 16];
            loop {
                match r.read(&mut piece) {
                    Ok(0) => return,
                    Ok(n) => to.lock().expect("lock").extend_from_slice(&piece[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => return,
                }
            }
        });
        (thread, all)
    }
    let out = reader(child.stdout.take());
    let err = reader(child.stderr.take());
    let start = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {}
            Err(_) => {
                let _ = child.kill();
                break child.wait().ok();
            }
        }
        if start.elapsed() >= limit {
            timed_out = true;
            let _ = child.kill();
            break child.wait().ok();
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let killed = Instant::now();
    let read = |(thread, all): Reader| {
        while timed_out && !thread.is_finished() && killed.elapsed() < DRAIN {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !timed_out {
            let _ = thread.join();
        }
        std::mem::take(&mut *all.lock().expect("lock"))
    };
    let (stdout, stderr) = (read(out), read(err));
    Ok(Output {
        code: status.and_then(|s| s.code()),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        timed_out,
    })
}

fn run_ep9rt(args: &[&str], file: &Path) -> Output {
    run_ep9rt_within(args, file, limit())
}

/// [`run_ep9rt`] with the time limit `within` (`a_hung_program_is_stopped` gives 10 s).
fn run_ep9rt_within(args: &[&str], file: &Path, within: Duration) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ep9rt"));
    cmd.args(args)
        .arg(file)
        .env_remove("EP9_RT_TRACE")
        .env_remove("EP9_RT_FAULT");
    run_guarded(cmd, within).expect("run ep9rt")
}

/// Runs `file` through node with the preload `tests/node_driver.cjs` and `flags` (under the
/// time guard); `Err` when node cannot be started.
fn run_node(node: &str, flags: &[String], file: &Path) -> std::io::Result<Output> {
    run_node_within(node, flags, file, node_limit())
}

/// [`run_node`] with the time limit `within` (`a_hung_program_is_stopped` gives 10 s).
fn run_node_within(
    node: &str,
    flags: &[String],
    file: &Path,
    within: Duration,
) -> std::io::Result<Output> {
    let driver = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/node_driver.cjs");
    let mut cmd = Command::new(node);
    cmd.args(flags).arg("--require").arg(&driver).arg(file);
    run_guarded(cmd, within)
}

/// Runs `file` through ep9rt with `args`; the failures against its `.out` and directives (and
/// against the time [`budget`], when it is set).
fn check_run(file: &Path, mode: &str, args: &[&str]) -> Vec<String> {
    check_run_within(file, mode, args, limit(), budget())
}

/// [`check_run`] with the time limit `within` and the time budget `budget`
/// (`a_run_over_the_budget_fails` gives its own).
fn check_run_within(
    file: &Path,
    mode: &str,
    args: &[&str],
    within: Duration,
    budget: Option<Duration>,
) -> Vec<String> {
    let src = std::fs::read_to_string(file).expect("read program");
    let d = directives(&src);
    let expected = std::fs::read_to_string(file.with_extension("out"))
        .unwrap_or_else(|_| panic!("{}: no .out file", rel(file)));
    let t0 = Instant::now();
    let out = run_ep9rt_within(args, file, within);
    let took = t0.elapsed();
    let name = format!("{} [{mode}]", rel(file));
    if out.timed_out {
        return vec![format!("{name}: timed out after {} s", within.as_secs())];
    }
    let mut errs = Vec::new();
    if let Some(b) = budget
        && took > b
    {
        errs.push(format!(
            "{name}: took {:.1} s, over the budget of {} s (EP9_RT_E2E_BUDGET_S)",
            took.as_secs_f64(),
            b.as_secs()
        ));
    }
    if out.code != Some(d.exit) {
        errs.push(format!(
            "{name}: exit {:?}, expected {}; stderr: {}",
            out.code, d.exit, out.stderr
        ));
    }
    if out.stdout != expected {
        errs.push(format!(
            "{name}: stdout differs\n--- expected\n{expected}--- got\n{}--- stderr\n{}",
            out.stdout, out.stderr
        ));
    }
    for want in &d.stderr {
        if !out.stderr.contains(want.as_str()) {
            errs.push(format!(
                "{name}: stderr does not contain {want:?}: {}",
                out.stderr
            ));
        }
    }
    if let Some(at) = &d.error_at {
        let first = out.stderr.lines().next().unwrap_or("");
        let want = format!("{}:{at}: ", file.display());
        if !first.starts_with(&want) {
            errs.push(format!(
                "{name}: first stderr line {first:?} does not start with {want:?}"
            ));
        }
    }
    for bad in ["panicked", "internal error", "heap verifier failed"] {
        if out.stderr.contains(bad) {
            errs.push(format!("{name}: stderr has {bad:?}: {}", out.stderr));
        }
    }
    errs
}

fn assert_all_pass(what: &str, files: &[PathBuf], args: &[&str], mode: &str) {
    let failures = par_check(files, |f| check_run(f, mode, args));
    report(what, files, mode, failures);
}

/// [`assert_all_pass`] that also prints `"<name> <ms> ms"` for each program (the gc-stress
/// tests).
fn assert_all_pass_timed(what: &str, files: &[PathBuf], args: &[&str], mode: &str) {
    let failures = par_check(files, |f| {
        let t0 = Instant::now();
        let src = std::fs::read_to_string(f).expect("read program");
        // The program names its own number of allocations between two collections.
        let own = directives(&src).stress_every;
        let own = own.map(|n| format!("--gc-stress={n}"));
        let errs = match &own {
            Some(own) => check_run(f, mode, &[own]),
            None => check_run(f, mode, args),
        };
        println!("{} {} ms", rel(f), t0.elapsed().as_millis());
        errs
    });
    report(what, files, mode, failures);
}

fn report(what: &str, files: &[PathBuf], mode: &str, failures: Vec<String>) {
    assert!(
        failures.is_empty(),
        "{} of {} {what} failed:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
    println!("{} {what} passed [{mode}]", files.len());
}

/// T1.5, plain.
#[test]
fn programs_print_the_expected_output() {
    let files = programs();
    assert!(
        files.len() >= MIN_PROGRAMS,
        "{} programs, want at least {MIN_PROGRAMS}",
        files.len()
    );
    assert_all_pass("programs", &files, &[], "plain");
}

/// The programs of `fs.watch` alone, whose code differs on each system: `cargo test -p ep9_rt --test e2e fs_watch`.
#[test]
fn fs_watch_programs() {
    let mut files = programs();
    files.retain(|f| f.parent().is_some_and(|d| d.ends_with("fs")) && rel(f).contains("watch"));
    assert!(files.len() >= 5, "{files:?}");
    assert_all_pass("programs of fs.watch", &files, &[], "plain");
}

/// T1.5, with a collection before every allocation and the heap verifier (each run's time is
/// printed).
#[test]
fn programs_pass_under_gc_stress() {
    assert_all_pass_timed("programs", &programs(), &["--gc-stress"], "gc-stress");
}

/// The debugger's copies of the functions (`ep9_vm/src/debug/`), the runtime's own JS too: every
/// instruction runs behind a trap, and nothing pauses.
#[test]
fn programs_run_the_same_in_the_debug_copies() {
    assert_all_pass("programs", &programs(), &["--debug-stress"], "debug-stress");
}

/// T1.6: the ep9 CLI's programs through ep9rt. ep9rt also makes the web globals of map M4 W7
/// at the bootstrap, as data properties (`web/`: `TextEncoder`, `TextDecoder`, `URLSearchParams`,
/// `URL`, `URLPattern`), the globals of R40 W2-2 (`atob`, `btoa`, `global`: data
/// properties; `performance`: an accessor) and the lazy globals `Headers`, `Request` and
/// `Response` of R40 W2-1 (accessors until their first read); no CLI program reads them.
#[test]
fn ep9_cli_programs_give_the_same_results() {
    let files = cli_programs();
    assert!(
        files.len() >= MIN_CLI_PROGRAMS,
        "{} ep9 CLI programs, want at least {MIN_CLI_PROGRAMS}",
        files.len()
    );
    assert_all_pass("ep9 CLI programs", &files, &["--script"], "plain");
}

/// `--lazy-files=force`: each function of a script or a CommonJS file of any size compiles at its
/// first call, and every program gives what it gives with eager files.
#[test]
fn lazy_files_give_the_same_results() {
    let lazy = "--lazy-files=force";
    assert_all_pass("ep9rt programs", &programs(), &[lazy], "lazy");
    assert_all_pass(
        "ep9 CLI programs",
        &cli_programs(),
        &[lazy, "--script"],
        "lazy script",
    );
    assert_all_pass("hono programs", &hono_programs(), &[lazy], "lazy");
}

/// The first call of a function where the stack ends is a RangeError, and the function runs later.
/// (Too slow for a --gc-stress run: each collection reads the whole stack.)
#[test]
fn a_first_call_at_the_end_of_the_stack() {
    plain_program_matches("stack_end.js");
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/plain/stack_end.js");
    for stack in ["8", "64"] {
        let errs = check_run(&file, stack, &["--lazy-files=force", "--stack-size", stack]);
        assert!(errs.is_empty(), "{}", errs.join("\n"));
    }
}

/// The same with a collection before every allocation, for the programs about it.
#[test]
fn lazy_files_pass_under_gc_stress() {
    let mut files = programs();
    files.retain(|f| f.parent().is_some_and(|d| d.ends_with("lazy_files")));
    assert!(files.len() >= 3, "the group lazy_files");
    let args = ["--lazy-files=force", "--gc-stress"];
    assert_all_pass_timed("lazy_files programs", &files, &args, "lazy gc-stress");
}

#[test]
fn expected_outputs_match_node() {
    let Some((node, v)) = reference_node() else {
        return;
    };
    let mut files = programs();
    files.retain(|file| {
        let d = directives(&std::fs::read_to_string(file).expect("read program"));
        d.node.is_none_or(|n| v == format!("v{n}"))
    });
    let count = files.len();
    let mut failures = node_failures(&node, &files, false);
    // Up to 8 programs run at a time here, beside the other tests: on a slow machine a timer or a worker of node
    // itself comes too late. So a program that fails runs again, up to two times and alone.
    for _ in 0..2 {
        files.retain(|file| {
            let name = format!("{}: ", rel(file));
            failures.iter().any(|f| f.starts_with(&name))
        });
        // (the first failure stays in the log, also if the program passes now)
        failures.iter().for_each(|f| println!("node: {f}"));
        let again = files.iter().flat_map(|file| {
            println!("node again, alone: {}", rel(file));
            node_failures(&node, std::slice::from_ref(file), false)
        });
        failures = again.collect();
    }
    assert!(
        failures.is_empty(),
        "node {v} disagrees with {} expectations:\n{}",
        failures.len(),
        failures.join("\n")
    );
    println!("node {v} agrees with all {count} expectations");
}

/// The node of the node checks (`EP9_NODE`, else `node`) and its version; `None` (a `skip:`
/// line) when node is not installed. It fails if node is older than the CI pin.
fn reference_node() -> Option<(String, String)> {
    let node = std::env::var("EP9_NODE").unwrap_or_else(|_| "node".into());
    let Ok(version) = Command::new(&node).arg("--version").output() else {
        println!("skip: node is not installed (set EP9_NODE to its path)");
        return None;
    };
    let v = String::from_utf8_lossy(&version.stdout).trim().to_string();
    // The proof line of VC-RT-3 (plan PC-5): the node that checked the `.out` files.
    println!("node {v}");
    let major = |s: &str| {
        s.trim_start_matches('v')
            .split('.')
            .next()?
            .parse::<u32>()
            .ok()
    };
    let ci = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/ci.yml");
    let ci = std::fs::read_to_string(&ci).expect("read .github/workflows/ci.yml");
    let pin = match ci_node_pin(&ci) {
        Ok(pin) => pin,
        Err(e) => panic!("{e}"),
    };
    assert!(
        major(&v).is_some_and(|m| m >= pin),
        "node {v} is older than the CI pin {pin} (setup-node did not install it?)"
    );
    Some((node, v))
}

/// Runs each of `files` through node: the failures against its `.out` file and exit directive
/// (with `timed`, a line `"<name> <ms> ms"` for each run).
fn node_failures(node: &str, files: &[PathBuf], timed: bool) -> Vec<String> {
    par_check(files, |file| {
        let src = std::fs::read_to_string(file).expect("read program");
        let d = directives(&src);
        let t0 = Instant::now();
        let out = run_node(node, &d.node_flags, file).expect("run node");
        let name = rel(file);
        if timed {
            println!("{name} {} ms (node)", t0.elapsed().as_millis());
        }
        if out.timed_out {
            return vec![format!(
                "{name}: node timed out after {} s\n--- stdout until then\n{}--- stderr\n{}",
                node_limit().as_secs(),
                out.stdout,
                out.stderr
            )];
        }
        let Output {
            code,
            stdout,
            stderr,
            ..
        } = out;
        let mut errs = Vec::new();
        if code != Some(d.exit) {
            errs.push(format!(
                "{name}: node exit {code:?}, directive {}; stderr: {stderr}",
                d.exit
            ));
        }
        if d.exit == 0 && stdout.is_empty() {
            errs.push(format!("{name}: node prints nothing"));
        }
        let expected = std::fs::read_to_string(file.with_extension("out")).unwrap_or_default();
        if expected != stdout {
            // node's stdout, to copy into the `.out` file (no bless mode: the files are proven
            // on the VM, never written from a local node).
            errs.push(format!(
                "{name}: .out differs from node\n--- .out\n{expected}--- node\n{stdout}"
            ));
        }
        errs
    })
}

/// R40 W2-3, plain: the HONO-SET programs print their `.out`.
#[test]
fn hono_programs_print_the_expected_output() {
    let files = hono_programs();
    assert!(
        files.len() >= MIN_HONO,
        "{} hono programs, want at least {MIN_HONO}",
        files.len()
    );
    assert_all_pass_timed("hono programs", &files, &[], "plain");
}

/// R40 W2-3 under GC stress: release `--gc-stress` (n = 1); debug `--gc-stress=<n>` with n =
/// [`HONO_DEBUG_STRESS`] (the CI debug legs are slower).
#[test]
fn hono_programs_pass_under_gc_stress() {
    let n = if cfg!(debug_assertions) {
        HONO_DEBUG_STRESS
    } else {
        1
    };
    let flag = format!("--gc-stress={n}");
    let files = hono_programs();
    assert!(
        files.len() >= MIN_HONO,
        "{} hono programs, want at least {MIN_HONO}",
        files.len()
    );
    assert_all_pass_timed("hono programs", &files, &[flag.as_str()], &flag);
}

/// The `.out` files of the HONO-SET programs are node's output (the vendored hono is the same
/// for both).
#[test]
fn hono_outputs_match_node() {
    let Some((node, v)) = reference_node() else {
        return;
    };
    let files = hono_programs();
    let failures = node_failures(&node, &files, true);
    assert!(
        failures.is_empty(),
        "node {v} disagrees with {} hono expectations:\n{}",
        failures.len(),
        failures.join("\n")
    );
    println!("node {v} agrees with all {} hono expectations", files.len());
}

/// Codex rt-s2 F3: a symbolic link runs in the format of the file it names, as in node (the
/// format is read at the real path): a `.cjs` link to an `.mjs` file is an ES module under
/// import and as the entry, and `require.resolve` gives the real path. git on Windows keeps a
/// link as a text file, so this test writes its files and the link itself (unix only). node
/// runs the same files when it is installed (as `expected_outputs_match_node`).
#[cfg(unix)]
#[test]
fn a_link_runs_in_the_format_of_its_target() {
    let dir = std::env::temp_dir().join(format!("ep9-rt-e2e-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("real")).expect("dirs");
    let write = |rel: &str, text: &str| std::fs::write(dir.join(rel), text).expect("a file");
    // `this` at the top level: undefined in an ES module, `module.exports` in CommonJS.
    write(
        "real/t.mjs",
        "print('t', typeof this);\nexport const k = 'esm';\n",
    );
    write(
        "main.mjs",
        "import { k } from './link.cjs';\nprint('main', k);\n",
    );
    write(
        "req.cjs",
        "print('resolve', require.resolve('./link.cjs').endsWith('t.mjs'));\n",
    );
    std::os::unix::fs::symlink("real/t.mjs", dir.join("link.cjs")).expect("a link");
    let cases = [
        ("main.mjs", "t undefined\nmain esm\n"),
        ("link.cjs", "t undefined\n"),
        ("req.cjs", "resolve true\n"),
    ];
    let node = std::env::var("EP9_NODE").unwrap_or_else(|_| "node".into());
    let has_node = Command::new(&node).arg("--version").output().is_ok();
    let mut errs = Vec::new();
    for (file, want) in cases {
        let p = dir.join(file);
        let out = run_ep9rt(&[], &p);
        if out.code != Some(0) || out.stdout != want {
            errs.push(format!(
                "ep9rt {file}: exit {:?}, stdout {:?}, want {want:?}; stderr: {}",
                out.code, out.stdout, out.stderr
            ));
        }
        if has_node {
            let out = run_node(&node, &[], &p).expect("run node");
            if out.timed_out || out.code != Some(0) || out.stdout != want {
                errs.push(format!(
                    "node {file}: exit {:?} (timed out: {}), stdout {:?}, want {want:?}; stderr: {}",
                    out.code, out.timed_out, out.stdout, out.stderr
                ));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(errs.is_empty(), "{}", errs.join("\n"));
    if has_node {
        println!("ep9rt and node agree on the {} link cases", cases.len());
    } else {
        println!(
            "skip: node is not installed; ep9rt passed the {} link cases",
            cases.len()
        );
    }
}

/// Codex r1 #2 on map M4 W6 piece P2 EVT: `events.on` past many rings of its 2 queues (node's
/// FixedQueue), `tests/plain/events_on_rings.js`. Plain mode only: with `--gc-stress` (a
/// collection before each allocation) a backlog past one ring of 2047 items took 812 s in a
/// debug run (3100 events); `web/events_on_backlog.js` has the small cases in both modes. The
/// `.out` file is node's stdout; node runs the file too when it is installed.
#[test]
fn events_on_queues_past_many_rings() {
    plain_program_matches("events_on_rings.js");
}

/// The row "All of the 16-bit UTF-16 chars" of node's `test-url-pathtofileurl.js` (research 38
/// phase U4b), `tests/plain/url_path_all_chars.js`: with `--gc-stress` its 0x7FFF strings took
/// minutes in a debug run; `web/test-url-pathtofileurl.js` has the other rows in both modes.
#[test]
fn url_path_of_all_16_bit_chars() {
    plain_program_matches("url_path_all_chars.js");
}

/// R40 W2-1: the 300 Headers, Requests and Responses of `tests/plain/fetch_many.js`, kept across
/// 3 collections. With `--gc-stress` its 900 kept objects took 680 s of a debug run;
/// `src/web/fetch/tests.rs` has 30 rounds of the same kinds under GC stress, and
/// `tests/e2e/web/fetch_*.js` the single cases in both modes.
#[test]
fn many_fetch_objects_keep_their_state() {
    plain_program_matches("fetch_many.js");
}

/// `tests/plain/readline_paste.js`: 100,000 keys in one line of `node:readline`. With `--gc-stress` a collection for
/// each of them takes minutes; `tests/e2e/readline/terminal.js` has a short paste in both modes.
#[test]
fn a_paste_of_100_kb_shares_the_text_of_the_line() {
    plain_program_matches("readline_paste.js");
}

/// `tests/plain/fetch_many.js` under `--gc-stress` in release builds only (about 17 s there):
/// its 900 objects alive at once, a Request made from a Headers object and a Response made
/// from a Request's headers are in no other GC-stress run. Debug builds skip it (680 s).
#[test]
fn many_fetch_objects_keep_their_state_under_gc_stress() {
    if cfg!(debug_assertions) {
        println!("skip: debug build; release runs tests/plain/fetch_many.js under --gc-stress");
        return;
    }
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/plain/fetch_many.js");
    let errs = check_run(&file, "gc-stress", &["--gc-stress"]);
    assert!(errs.is_empty(), "{}", errs.join("\n"));
}

/// Runs `tests/plain/<name>` in plain mode: exit 0 and its `.out` (node's stdout with the
/// preload); node runs the file too when it is installed.
fn plain_program_matches(name: &str) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/plain")
        .join(name);
    let expected = std::fs::read_to_string(file.with_extension("out")).expect("read the .out");
    let out = run_ep9rt(&[], &file);
    assert!(
        !out.timed_out && out.code == Some(0) && out.stdout == expected,
        "ep9rt: exit {:?} (timed out: {})\n--- expected\n{expected}--- got\n{}--- stderr\n{}",
        out.code,
        out.timed_out,
        out.stdout,
        out.stderr
    );
    let node = std::env::var("EP9_NODE").unwrap_or_else(|_| "node".into());
    let Ok(out) = run_node(&node, &[], &file) else {
        println!("skip: node is not installed; ep9rt gave the .out");
        return;
    };
    assert!(
        !out.timed_out && out.code == Some(0) && out.stdout == expected,
        "node: exit {:?} (timed out: {})\n--- .out\n{expected}--- node\n{}--- stderr\n{}",
        out.code,
        out.timed_out,
        out.stdout,
        out.stderr
    );
    println!("ep9rt and node agree on tests/plain/{name}");
}

/// The time guard of every child process: a program that never ends is killed at the limit (10 s
/// here), and the run ends well before the default limit. ep9rt and node (when it is installed)
/// run through the inner forms of the paths that the other tests use ([`run_ep9rt_within`],
/// [`run_node_within`]). The program has a child with the same output, which lives longer: the guard does not
/// wait for it, and it has what came before the kill.
#[test]
fn a_hung_program_is_stopped() {
    let dir = std::env::temp_dir().join(format!("ep9-rt-e2e-hung-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp dir");
    let file = dir.join("hung.js");
    let text = "const { spawn } = require('child_process');
if (process.argv[2] === 'child') setTimeout(() => {}, 60000);
else {
  const run = /ep9rt/.test(process.execPath) ? [] : process.execArgv;
  spawn(process.execPath, [...run, __filename, 'child'], { stdio: 'inherit' });
  require('fs').writeSync(1, 'begun\\n');
  for (;;) {}
}
";
    std::fs::write(&file, text).expect("a file");
    let within = Duration::from_secs(10);
    let check = |who: &str, out: Output, took: Duration| {
        assert!(
            out.timed_out,
            "{who}: the program ended: exit {:?}; stderr: {}",
            out.code, out.stderr
        );
        assert_eq!(out.stdout, "begun\n", "{who}; stderr: {}", out.stderr);
        assert!(
            took < Duration::from_secs(40),
            "{who}: the guard took {} ms",
            took.as_millis()
        );
        println!(
            "{who}: a hung program was stopped after {} ms",
            took.as_millis()
        );
    };
    let t0 = Instant::now();
    let out = run_ep9rt_within(&[], &file, within);
    check("ep9rt", out, t0.elapsed());
    if let Some((node, _)) = reference_node() {
        let t0 = Instant::now();
        let out = run_node_within(&node, &[], &file, within).expect("run node");
        check("node", out, t0.elapsed());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The time budget: a run that ends after more than the budget is one failure line; the same
/// run passes with a larger budget and with none. It runs through [`check_run_within`], the path
/// of every [`check_run`].
#[test]
fn a_run_over_the_budget_fails() {
    let dir = std::env::temp_dir().join(format!("ep9-rt-e2e-budget-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp dir");
    let file = dir.join("slow.js");
    std::fs::write(&file, "setTimeout(() => print('done'), 1500);\n").expect("a file");
    std::fs::write(dir.join("slow.out"), "done\n").expect("an .out file");
    let within = Duration::from_secs(60);
    let over = check_run_within(&file, "plain", &[], within, Some(Duration::from_secs(1)));
    assert!(
        over.len() == 1 && over[0].contains("over the budget of 1 s"),
        "{over:?}"
    );
    for budget in [Some(Duration::from_secs(50)), None] {
        let errs = check_run_within(&file, "plain", &[], within, budget);
        assert!(errs.is_empty(), "budget {budget:?}: {errs:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn directive_parsing_and_the_program_walk() {
    let d = directives(
        "// exit: 1\n// stderr: a: b\n// error-at: 3:4\n// stress-every: 7\n\
         // node-flag: --expose-gc\nprint(1);\n// exit: 9\n",
    );
    assert_eq!(d.exit, 1);
    assert_eq!(d.stderr, ["a: b"]);
    assert_eq!(d.error_at.as_deref(), Some("3:4"));
    assert_eq!(d.stress_every, Some(7));
    assert_eq!(d.node_flags, ["--expose-gc"]);
    // A helper module under a group's subdirectory is not a program.
    let files = programs();
    let dir = e2e_dir();
    assert!(
        files
            .iter()
            .all(|f| f.parent().and_then(Path::parent) == Some(dir.as_path())),
        "{files:?}"
    );
    assert!(files.iter().all(|f| f.with_extension("out").is_file()));
    // Every hono program has an .out file, and no .mjs file sits below depth 1 of tests/hono
    // outside lib/, serve/ and node_modules/ (the walk would skip it with no error).
    let hono = hono_programs();
    assert!(hono.len() >= MIN_HONO, "{hono:?}");
    assert!(
        hono.iter().all(|f| f.with_extension("out").is_file()),
        "{hono:?}"
    );
    let deep = hono_deep_mjs();
    assert!(
        deep.is_empty(),
        "programs below depth 1 of tests/hono: {deep:?}"
    );
}

/// The `.mjs` files below depth 1 of `tests/hono`, outside `lib/`, `serve/` (the programs of
/// `tests/serve.rs`) and `node_modules/`.
fn hono_deep_mjs() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for p in sorted_entries(dir) {
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|e| e == "mjs") {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    for p in sorted_entries(&hono_dir()) {
        let skip = p
            .file_name()
            .is_some_and(|n| n == "lib" || n == "serve" || n == "node_modules");
        if p.is_dir() && !skip {
            walk(&p, &mut out);
        }
    }
    out
}

/// The major of the first `node-version:` pin in ci.yml (the form of
/// `crates/ep9_cli/tests/e2e.rs`).
fn ci_node_pin(ci: &str) -> Result<u32, String> {
    let Some(raw) = ci
        .lines()
        .find_map(|l| l.trim().strip_prefix("node-version:"))
    else {
        return Err("ci.yml has no node-version pin line".into());
    };
    let v = raw.split(" #").next().unwrap_or_default().trim();
    let v = [('\'', '\''), ('"', '"')]
        .iter()
        .find_map(|&(a, b)| v.strip_prefix(a)?.strip_suffix(b))
        .unwrap_or(v);
    v.trim_start_matches('v')
        .split('.')
        .next()
        .and_then(|m| m.parse::<u32>().ok())
        .ok_or_else(|| format!("ci.yml node-version pin is not a number: {}", raw.trim()))
}

#[test]
fn ci_node_pin_parsing() {
    let pin = |v: &str| ci_node_pin(&format!("jobs:\n  steps:\n          node-version: {v}\n"));
    assert_eq!(pin("'24.22.1'"), Ok(24));
    assert_eq!(pin("24.22.1"), Ok(24));
    assert_eq!(
        pin("${{ matrix.node }}"),
        Err("ci.yml node-version pin is not a number: ${{ matrix.node }}".into())
    );
    assert_eq!(
        ci_node_pin("jobs:\n  build: {}\n"),
        Err("ci.yml has no node-version pin line".into())
    );
}

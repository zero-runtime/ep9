//! End-to-end tests: every `tests/e2e/**/*.js` program runs through the built `ep9` binary,
//! once as is and once with `--gc-stress` (a collection before every allocation, the heap
//! verifier after each one). Both runs must print the expected output.
//!
//! ```text
//! tests/e2e/<group>/<name>.js    the program; leading `// key: value` lines are directives
//! tests/e2e/<group>/<name>.out   expected stdout, written from node (EP9_E2E_BLESS=1)
//!
//! directives   exit: N        expected exit status (default 0)
//!              stderr: TEXT   stderr contains TEXT (repeatable)
//!              error-at: L:C  the uncaught error is reported at line L, UTF-16 column C
//!              stress-every: N  the stress run collects before every Nth allocation, not before
//!                               each one (a program with tens of thousands of allocations)
//!              node: V        the output has texts that change from one node to the next (messages
//!                             of V8): only a node of the version V checks the .out file
//! ```
//!
//! `expected_outputs_match_node` checks every `.out` file, exit status and `error-at` against
//! node (`tests/node_driver.cjs`), so the expectations are right by construction. It skips
//! with a message when node is not installed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// M0 gate: at least this many programs.
const MIN_PROGRAMS: usize = 150;

fn e2e_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/e2e")
}

fn programs() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .expect("read tests/e2e")
            .map(|e| e.expect("dir entry").path())
            .collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|e| e == "js") {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(&e2e_dir(), &mut out);
    out
}

#[derive(Debug, Default)]
struct Directives {
    exit: i32,
    stderr: Vec<String>,
    error_at: Option<String>,
    stress_every: Option<u32>,
    node: Option<String>,
}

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
            _ => {}
        }
    }
    d
}

fn rel(p: &Path) -> String {
    p.strip_prefix(e2e_dir()).unwrap_or(p).display().to_string()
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
}

/// A run in T0: T1 has its own arms ([`run_ep9_guarded`]).
fn run_ep9(args: &[&str], file: &Path) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .arg("--tier=interpreter")
        .args(args)
        .arg(file)
        .output()
        .expect("run ep9");
    Output {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn check_run(file: &Path, mode: &str, args: &[&str]) -> (Vec<String>, Output) {
    check_output(file, mode, run_ep9(args, file))
}

/// The failures of the run `out` of `file` against its `.out` file and its directives.
fn check_output(file: &Path, mode: &str, out: Output) -> (Vec<String>, Output) {
    let src = std::fs::read_to_string(file).expect("read program");
    let d = directives(&src);
    let expected = std::fs::read_to_string(file.with_extension("out")).unwrap_or_else(|_| {
        panic!(
            "{}: no .out file (run with EP9_E2E_BLESS=1 and node installed)",
            rel(file)
        )
    });
    let name = format!("{} [{mode}]", rel(file));
    let mut errs = Vec::new();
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
    (errs, out)
}

#[test]
fn programs_print_the_expected_output() {
    let files = programs();
    assert!(
        files.len() >= MIN_PROGRAMS,
        "{} programs, want at least {MIN_PROGRAMS}",
        files.len()
    );
    let failures = par_check(&files, |f| check_run(f, "plain", &[]).0);
    assert!(
        failures.is_empty(),
        "{} of {} programs failed:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
    println!("{} programs passed", files.len());
}

/// The debugger's copies of the functions (`ep9_vm/src/debug/`): every instruction runs behind a trap,
/// and nothing pauses. In both dispatch forms the program must not see it.
#[test]
fn programs_run_the_same_in_the_debug_copies() {
    let files = programs();
    let failures = par_check(&files, |f| {
        let mut errs = check_run(f, "debug-stress", &["--debug-stress"]).0;
        errs.extend(
            check_run(
                f,
                "debug-stress, match",
                &["--debug-stress", "--dispatch=match"],
            )
            .0,
        );
        errs
    });
    assert!(
        failures.is_empty(),
        "{} of {} programs failed under --debug-stress:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
}

/// The collection count that `--gc-stats` prints, if any.
fn collections(stderr: &str) -> Option<u64> {
    let line = stderr
        .lines()
        .find(|l| l.starts_with("ep9: gc collections="))?;
    line["ep9: gc collections=".len()..]
        .split(' ')
        .next()?
        .parse()
        .ok()
}

#[test]
fn programs_pass_under_gc_stress() {
    let files = programs();
    let total = AtomicUsize::new(0);
    let failures = par_check(&files, |f| {
        let every = std::fs::read_to_string(f)
            .ok()
            .and_then(|src| directives(&src).stress_every);
        let stress = every.map_or("--gc-stress".to_string(), |n| format!("--gc-stress={n}"));
        let (mut errs, out) = check_run(f, "gc-stress", &[&stress, "--gc-stats"]);
        // A program with an early error never gets an isolate, so it has no GC stats.
        let early_error = std::fs::read_to_string(f)
            .is_ok_and(|src| directives(&src).stderr.iter().any(|s| s == "SyntaxError"));
        match collections(&out.stderr) {
            Some(n) if n > 0 => {
                total.fetch_add(n as usize, Ordering::Relaxed);
            }
            None if early_error => {}
            other => errs.push(format!("{}: --gc-stress ran {other:?} collections", rel(f))),
        }
        errs
    });
    assert!(
        failures.is_empty(),
        "{} of {} programs failed under --gc-stress:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
    println!(
        "{} programs passed under --gc-stress, {} collections in all",
        files.len(),
        total.load(Ordering::Relaxed)
    );
}

/// node's location of an uncaught Error thrown by `file` (from its stack text).
fn node_error_at(stderr: &str, file: &Path) -> Option<String> {
    let needle = format!("{}:", file.display());
    for line in stderr.lines() {
        if !line.trim_start().starts_with("at ") {
            continue;
        }
        if let Some(i) = line.find(&needle) {
            let rest = &line[i + needle.len()..];
            let mut parts = rest.split(|c: char| !c.is_ascii_digit());
            if let (Some(l), Some(c)) = (parts.next(), parts.next())
                && !l.is_empty()
                && !c.is_empty()
            {
                return Some(format!("{l}:{c}"));
            }
        }
    }
    None
}

#[test]
fn expected_outputs_match_node() {
    let node = std::env::var("EP9_NODE").unwrap_or_else(|_| "node".into());
    let Ok(version) = Command::new(&node).arg("--version").output() else {
        eprintln!("skip: node is not installed (set EP9_NODE to its path)");
        return;
    };
    // An older node gives false diffs (node 22 has no Promise.try; CI-NODE-PIN-CHECK), so
    // fail with one line when node is older than the setup-node pin of ci.yml.
    let v = String::from_utf8_lossy(&version.stdout).trim().to_string();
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
        // CI-NODE-PIN-PARSE: a pin that is not a number, or no pin line, is one clear line.
        Err(e) => panic!("{e}"),
    };
    assert!(
        major(&v).is_some_and(|m| m >= pin),
        "node {v} is older than the CI pin {pin} (setup-node did not install it?)"
    );
    let bless = std::env::var("EP9_E2E_BLESS").is_ok_and(|v| v == "1");
    let driver = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/node_driver.cjs");
    let files = programs();
    let failures = par_check(&files, |file| {
        let src = std::fs::read_to_string(file).expect("read program");
        let d = directives(&src);
        if d.node.as_ref().is_some_and(|n| v != format!("v{n}")) {
            return Vec::new();
        }
        let out = Command::new(&node)
            .arg(&driver)
            .arg(file)
            .output()
            .expect("run node");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        let name = rel(file);
        let mut errs = Vec::new();
        if out.status.code() != Some(d.exit) {
            errs.push(format!(
                "{name}: node exit {:?}, directive {}; stderr: {stderr}",
                out.status.code(),
                d.exit
            ));
        }
        if d.exit == 0 && stdout.is_empty() {
            errs.push(format!("{name}: node prints nothing"));
        }
        if let Some(at) = &d.error_at {
            let got = node_error_at(&stderr, file);
            if got.as_deref() != Some(at.as_str()) {
                errs.push(format!(
                    "{name}: node reports the error at {got:?}, directive {at}"
                ));
            }
        }
        let out_file = file.with_extension("out");
        if bless {
            std::fs::write(&out_file, &stdout).expect("write .out");
        } else {
            let expected = std::fs::read_to_string(&out_file).unwrap_or_default();
            if expected != stdout {
                errs.push(format!(
                    "{name}: .out differs from node\n--- .out\n{expected}--- node\n{stdout}"
                ));
            }
        }
        errs
    });
    assert!(
        failures.is_empty(),
        "node ({}) disagrees with {} expectations:\n{}",
        String::from_utf8_lossy(&version.stdout).trim(),
        failures.len(),
        failures.join("\n")
    );
    println!(
        "node {} agrees with all {} expectations{}",
        String::from_utf8_lossy(&version.stdout).trim(),
        files.len(),
        if bless { " (blessed)" } else { "" }
    );
}

#[test]
fn directive_parsing() {
    let d = directives(
        "// exit: 1\n// stderr: a: b\n// error-at: 3:4\n// stress-every: 7\nprint(1);\n// exit: 9\n",
    );
    assert_eq!(d.exit, 1);
    assert_eq!(d.stderr, ["a: b"]);
    assert_eq!(d.error_at.as_deref(), Some("3:4"));
    assert_eq!(d.stress_every, Some(7));
    assert_eq!(
        node_error_at(
            "Uncaught Error: x\n/t/a.js:7\n\nError: x\n    at f (/t/a.js:7:9)\n",
            Path::new("/t/a.js")
        )
        .as_deref(),
        Some("7:9")
    );
}

/// The major of the first `node-version:` pin in ci.yml (CI-NODE-PIN-PARSE). The value can
/// have single quotes, double quotes or no quotes. A value that is not a number (a matrix
/// expression such as `${{ matrix.node }}`) or no pin line gives an error of one line.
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
    assert_eq!(pin("\"24.22.1\""), Ok(24));
    assert_eq!(pin("24.22.1"), Ok(24));
    assert_eq!(
        pin("${{ matrix.node }}"),
        Err("ci.yml node-version pin is not a number: ${{ matrix.node }}".into())
    );
    assert_eq!(
        ci_node_pin("jobs:\n  build: {}\n"),
        Err("ci.yml has no node-version pin line".into())
    );
    // The first pin wins.
    assert_eq!(
        ci_node_pin("node-version: '22'\nnode-version: '24'\n"),
        Ok(22)
    );
}

/// `ep9 <args> <file>` under a time guard of `seconds` (G-P): `try_wait` every 20 ms; at the deadline
/// the test kills the child it started, and the run is a failure. Two threads read stdout and
/// stderr, so a full pipe cannot stop the child.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
fn run_ep9_guarded(args: &[&str], file: &Path, seconds: u64) -> Result<Output, String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let mut child = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(args)
        .arg(file)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run ep9");
    let mut so = child.stdout.take().expect("stdout");
    let mut se = child.stderr.take().expect("stderr");
    let out = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let err = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let status = loop {
        if let Some(s) = child.try_wait().expect("wait for ep9") {
            break s;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "{}: time guard: ep9 {args:?} ran past {seconds} s",
                rel(file)
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Ok(Output {
        code: status.code(),
        stdout: String::from_utf8_lossy(&out.join().expect("stdout reader")).into_owned(),
        stderr: String::from_utf8_lossy(&err.join().expect("stderr reader")).into_owned(),
    })
}

/// The counts `compiled=N refused=M` of the `--tier-report` line, if the last stderr line is
/// one.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
fn t1_counts(stderr: &str) -> Option<(u64, u64)> {
    let rest = stderr.lines().last()?.strip_prefix("ep9: t1 compiled=")?;
    let (compiled, rest) = rest.split_once(" refused=")?;
    let refused = rest.split(' ').next()?;
    Some((compiled.parse().ok()?, refused.parse().ok()?))
}

/// The texts of the TypeErrors do not depend on the dispatch: T1 code calls what has no fast path
/// through a native of the interpreter, which is another one for each dispatch.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn type_error_texts_of_the_forced_tier_in_each_dispatch() {
    let mut files = programs();
    files.retain(|f| f.parent().is_some_and(|d| d.ends_with("errors")));
    // A build with no optimization keeps a native frame for each handler that ran, and no stack is big
    // enough for these programs (`handlers_jump` in t1_shared.rs): it runs the match dispatch only.
    let jumps = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(["--tier=interpreter", "--dispatch=sibling"])
        .args(["-e", "for (var i = 0; i < 1e5; i++);"])
        .output()
        .expect("run ep9")
        .status
        .success();
    assert!(
        jumps || cfg!(debug_assertions),
        "the sibling dispatch does not jump"
    );
    let dispatches = ["--dispatch=match", "--dispatch=sibling"];
    let dispatches = &dispatches[..1 + usize::from(jumps)];
    let failures = par_check(&files, |f| {
        let mut errs = Vec::new();
        for &dispatch in dispatches {
            match run_ep9_guarded(&["--force-tier=baseline", dispatch], f, 60) {
                Ok(out) => errs.extend(check_output(f, dispatch, out).0),
                Err(e) => errs.push(e),
            }
        }
        errs
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// W1-7, done line 1 at scale: every program under `--force-tier=baseline` (each function gets
/// T1 code at its first call; a refused one runs in T0) prints the expected output, with the
/// exit status and the stderr directives of its plain run. The `--tier-report` line is the last
/// stderr line of each run; the sum of the compiled functions is not 0.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn programs_pass_under_the_forced_tier() {
    let files = programs();
    let compiled = AtomicUsize::new(0);
    let refused = AtomicUsize::new(0);
    let failures = par_check(&files, |f| {
        let out = match run_ep9_guarded(&["--force-tier=baseline", "--tier-report"], f, 60) {
            Ok(out) => out,
            Err(e) => return vec![e],
        };
        let (mut errs, out) = check_output(f, "forced tier", out);
        match t1_counts(&out.stderr) {
            Some((c, r)) => {
                compiled.fetch_add(c as usize, Ordering::Relaxed);
                refused.fetch_add(r as usize, Ordering::Relaxed);
            }
            None => errs.push(format!(
                "{}: the last stderr line is no T1 report: {}",
                rel(f),
                out.stderr
            )),
        }
        errs
    });
    assert!(
        failures.is_empty(),
        "{} of {} programs failed under --force-tier=baseline:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
    let (compiled, refused) = (compiled.into_inner(), refused.into_inner());
    assert!(compiled > 0, "no function got T1 code");
    println!(
        "{} programs passed under --force-tier=baseline: {compiled} functions got T1 code, {refused} were refused",
        files.len()
    );
}

/// The same with `--force-tier=opt`: a function has T2 code from its second sample on, in the usual dispatch of the
/// build. The guard is longer: a debug build needs about 20 ms for one compile, and arrays/holes-and-spreads.js has
/// 1,441 of them (36 s on a fast machine).
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn programs_pass_under_the_forced_optimizer() {
    let files = programs();
    let compiled = AtomicUsize::new(0);
    let failures = par_check(&files, |f| {
        let out = match run_ep9_guarded(&["--force-tier=opt", "--tier-report"], f, 300) {
            Ok(out) => out,
            Err(e) => return vec![e],
        };
        let (errs, out) = check_output(f, "forced optimizer", out);
        let n = out.stderr.lines().find_map(|l| {
            let count = l.strip_prefix("ep9: t2 compiled=")?;
            count.split(' ').next()?.parse::<usize>().ok()
        });
        compiled.fetch_add(n.unwrap_or(0), Ordering::Relaxed);
        errs
    });
    assert!(
        failures.is_empty(),
        "{} of {} programs failed under --force-tier=opt:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
    let compiled = compiled.into_inner();
    assert!(compiled > 0, "no function got T2 code");
    println!(
        "{} programs passed under --force-tier=opt: {compiled} T2 codes",
        files.len()
    );
}

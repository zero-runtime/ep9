//! M4 exit 6: "100k-deep JS recursion gives RangeError. The process stays alive."
//!
//! `recursion/cases.txt` has one program for each kind of call that can nest: plain calls,
//! constructors, accessors, proxies, conversions, callbacks of builtins, iterators, generators, async
//! functions, eval, and deep data (JSON, ropes, chains, source text). Each case runs in a process of
//! its own, in T0 and with every function in T1. `cli.rs` has 17 of these kinds in one process, at
//! three stack sizes.
//!
//! ```text
//! # <name> | <result> [async] [long]
//! <the program, in 1 line>
//!
//! result   overflow   each `go` ends with the RangeError
//!          data       each `go` ends with its value or with an error of the list in `faults`
//! async    the run may end with status 1: the `.catch` call at the deepest level has no stack left
//!          either, so its promise stays rejected with no handler. Which level that hits depends on
//!          the size of the frames
//! long     a build with debug assertions takes 7,000 in place of 100,000. The time grows with the
//!          square of the number: with no optimization 10,000 took 91 s, and 240 s on a busy
//!          machine. From 6,000 on, such a build gets to the end of the stack, with 5,000 it does
//!          not
//! ```
//!
//! `cargo test -p ep9_cli --test recursion -- --nocapture` prints a line for each case.

use std::fmt::Write as _;
use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// No case may run longer. On the machines of CI the slowest one takes 14 s in a release build and
/// 64 s in a build with no optimization; there, beside 8 busy loops on 3 or 4 cores, 136 s.
const LIMIT: Duration = Duration::from_secs(240);

/// `go` runs a recursion, prints how it ended, and the program goes on.
const HEAD: &str = "\
var gc = globalThis.gc;
function go(f) {
  let r;
  try { f(100000); r = 'done' } catch (e) { r = (e && e.name) + ': ' + (e && e.message) }
  print('R ' + r);
}
";

/// The process still works: calls, a callback of a builtin, strings.
const TAIL: &str = "
;{
  function depth(n) { return n ? 1 + depth(n - 1) : 0 }
  let s = 0;
  for (let i = 0; i < 100; i++) s += depth(50);
  print('alive ' + s + ' ' + [3, 1, 2].sort().join());
}
";
const ALIVE: &str = "alive 5000 1,2,3";
const OVERFLOW: &str = "RangeError: Maximum call stack size exceeded";

struct Case {
    name: &'static str,
    /// Every `go` must end with [`OVERFLOW`].
    overflow: bool,
    may_reject: bool,
    long: bool,
    body: &'static str,
}

fn cases() -> Vec<Case> {
    let mut lines = include_str!("recursion/cases.txt").lines();
    let mut all = Vec::new();
    while let Some(head) = lines.next() {
        let (name, words) = head
            .strip_prefix("# ")
            .and_then(|h| h.split_once(" | "))
            .unwrap_or_else(|| panic!("a head line: {head:?}"));
        let mut words = words.split(' ');
        let overflow = match words.next() {
            Some("overflow") => true,
            Some("data") => false,
            w => panic!("{name}: the result {w:?}"),
        };
        let words: Vec<&str> = words.collect();
        assert!(
            words.iter().all(|w| ["async", "long"].contains(w)),
            "{name}: {words:?}"
        );
        all.push(Case {
            name,
            overflow,
            may_reject: words.contains(&"async"),
            long: words.contains(&"long"),
            body: lines.next().expect("a program below its head line"),
        });
    }
    all
}

fn program(c: &Case) -> String {
    let text = format!("{HEAD}{}{TAIL}", c.body);
    let text = if c.long && cfg!(debug_assertions) {
        text.replace("100000", "7000")
    } else {
        text
    };
    // (a directive must be the first statement)
    if c.body.starts_with("\"use strict\"") {
        format!("\"use strict\";\n{text}")
    } else {
        text
    }
}

struct Run {
    /// None: a signal ended it. Err: it ran past [`LIMIT`].
    status: Result<Option<i32>, ()>,
    stdout: String,
    stderr: String,
    ms: u128,
}

fn run(dir: &Path, i: usize, flags: &[&str], c: &Case) -> Run {
    let file = |end: &str| dir.join(format!("{i}.{end}"));
    std::fs::write(file("js"), program(c)).expect("write the program");
    let start = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(flags)
        .arg(file("js"))
        .env_remove("EP9_CLI_FAULT")
        .env_remove("RUST_BACKTRACE")
        .stdin(Stdio::null())
        .stdout(File::create(file("out")).expect("a file for stdout"))
        .stderr(File::create(file("err")).expect("a file for stderr"))
        .spawn()
        .expect("run ep9");
    let status = loop {
        if let Some(s) = child.try_wait().expect("wait for ep9") {
            break Ok(s.code());
        }
        if start.elapsed() > LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            break Err(());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let ms = start.elapsed().as_millis();
    let text = |end| String::from_utf8_lossy(&std::fs::read(file(end)).unwrap()).into_owned();
    Run {
        status,
        stdout: text("out"),
        stderr: text("err"),
        ms,
    }
}

/// How the `go`s of a run ended.
fn results(r: &Run) -> Vec<&str> {
    r.stdout
        .lines()
        .filter_map(|l| l.strip_prefix("R "))
        .collect()
}

/// What is wrong with a run.
fn faults(c: &Case, r: &Run) -> Vec<String> {
    let mut bad = Vec::new();
    match r.status {
        Ok(Some(0)) => {}
        Ok(Some(1)) if c.may_reject && r.stderr.contains(&format!("Uncaught {OVERFLOW}")) => {}
        Ok(Some(n)) => bad.push(format!("status {n}")),
        Ok(None) => bad.push("a signal ended it".into()),
        Err(()) => bad.push(format!("it ran longer than {LIMIT:?}")),
    }
    if r.stderr.contains("panicked") {
        bad.push("a panic".into());
    }
    let results = results(r);
    if results.is_empty() {
        bad.push("no result".into());
    }
    for one in results {
        let ok = one.starts_with(OVERFLOW)
            || !c.overflow && (one == "done" || one.starts_with("SyntaxError: "));
        if !ok {
            bad.push(format!("the result {one:?}"));
        }
    }
    if !r.stdout.lines().any(|l| l == ALIVE) {
        bad.push("the program did not go on".into());
    }
    bad
}

fn all_cases(name: &str, flags: &[&str]) {
    let cases = cases();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("recursion-{name}"));
    std::fs::create_dir_all(&dir).expect("a folder for the programs");
    let (next, out) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let i = next.fetch_add(1, Ordering::Relaxed)
                    && let Some(c) = cases.get(i)
                {
                    let r = run(&dir, i, flags, c);
                    out.lock().unwrap().push((i, faults(c, &r), r));
                }
            });
        }
    });
    let mut out = out.into_inner().unwrap();
    out.sort_by_key(|(i, ..)| *i);
    let mut bad = String::new();
    for (i, faults, r) in &out {
        let c = &cases[*i];
        println!(
            "{name} {:?} {} ms, status {:?}: {}",
            c.name,
            r.ms,
            r.status,
            results(r).join("; ")
        );
        if !faults.is_empty() {
            let err: String = r.stderr.chars().take(300).collect();
            let _ = writeln!(bad, "{}: {}; stderr {err:?}", c.name, faults.join(", "));
        }
    }
    assert_eq!(out.len(), cases.len());
    assert!(bad.is_empty(), "ep9 {flags:?}\n{bad}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn recursion_100k_of_each_kind() {
    all_cases("t0", &["--tier=interpreter"]);
}

#[test]
#[cfg(all(
    feature = "jit",
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(target_os = "macos", target_os = "linux", target_os = "windows")
))]
fn recursion_100k_of_each_kind_in_t1() {
    all_cases("t1", &["--force-tier=baseline"]);
}

/// The list itself: every kind once, and the two rules that the header names.
#[test]
fn the_list_of_the_cases() {
    let cases = cases();
    assert_eq!(cases.len(), 103);
    let mut names: Vec<&str> = cases.iter().map(|c| c.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), cases.len());
    for c in &cases {
        assert!(c.body.contains("go("), "{}", c.name);
        assert!(!c.long || c.body.contains("100000"), "{}", c.name);
    }
}

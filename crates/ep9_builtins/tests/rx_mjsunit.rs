//! RX1 step 5, the L4 corpus checks: V8's mjsunit RegExp files on ep9, once with RX0 (the
//! default build) and once with RX1 (`--features ep9_vm/rx1`). The files come from the
//! git-ignored checkout `third_party/v8-mjsunit` (`scripts/sync-v8-mjsunit.sh`; pin
//! `third_party/v8-mjsunit.commit`, the V8 commit of the RX1 port): each `.js` file under
//! `test/mjsunit` with "regexp" in its path that has no `// Flags:` line and no V8 native call
//! (`%Name(`; the rule is `mjsunit_runnable` of ep9_rx1's `tests/corpus/mod.rs`).
//!
//! Each file runs on a fresh isolate on its own thread, with compiler hooks (eval and the
//! `Function` constructor, which the asserts of early errors use): first `rx/mjsunit-shim.js`
//! (the assert functions that the files call, ported from V8's mjsunit.js), then the files of the
//! file's `// Files:` lines (as V8's test runner loads them), then the file, all sloppy
//! scripts. The file passes when all end with no uncaught exception. A file still running after
//! [`SOFT`] is stopped (`TerminateHandle`) and counts as `timeout`; a file that does not stop
//! within [`HARD`] after that fails the test (a code build of RX1 polls nowhere), and the test
//! does not wait for it. Then the heap is collected and verified. The shim counts each assert
//! that returns (the host function `__ep9_rx_assert_passed`), so a failing file also tells how
//! far it got.
//!
//! `rx/mjsunit-outcomes.txt` lists each file with its outcome with RX0 and with RX1. The test
//! fails when the files differ from the rows and when a file's outcome differs from its row for
//! the engine of this build. No row may pass with RX0 and not with RX1 (`parse_rows` refuses
//! it; the plain test `outcome_rows_keep_every_rx0_pass` checks the file in every
//! ep9_builtins test job): a file that RX1 loses fails the RX1 run against its `pass` column,
//! and a row edited to hide it fails the RX0 run. It prints one `RX-MJSUNIT` line per file and
//! a count line. Run: `bash scripts/sync-v8-mjsunit.sh`, then `cargo test --locked -p
//! ep9_builtins [--features ep9_vm/rx1] --test rx_mjsunit -- --ignored --nocapture` (CI's job
//! `rx1` runs both, in debug).

#[path = "../../ep9_rx1/tests/corpus/mod.rs"]
mod corpus;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use ep9_bytecode::{EvalContext, FunctionCtorKind};
use ep9_frontend::{CodegenError, CompileError, CompileOptions, SourceOpts, Strictness};
use ep9_vm::{
    Args, CompileFailure, CompileResult, CompilerHooks, Cx, Isolate, IsolateConfig, JsResult,
    Local, TerminateHandle,
};

/// The assert functions (ported from V8's test/mjsunit/mjsunit.js; see its header).
const SHIM: &str = include_str!("rx/mjsunit-shim.js");

/// The listed outcomes.
const OUTCOMES: &str = include_str!("rx/mjsunit-outcomes.txt");

/// The run time after which a file is stopped and counts as `timeout`. On the VM (linux arm64)
/// the slowest file that passes took 3.8 s in debug and 0.16 s in release, and each file listed
/// `timeout` ran past 60 s in debug and past 20 s in release, so neither side is near it.
const SOFT: Duration = Duration::from_secs(if cfg!(debug_assertions) { 30 } else { 10 });

/// The time a stopped file has to end; past it the file fails the test as a hang.
const HARD: Duration = Duration::from_secs(10);

/// The hangs after which the test stops (each leaves a thread behind).
const MAX_HANGS: usize = 2;

/// The outcome of one file with one engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Pass,
    Fail,
    Timeout,
}

impl Outcome {
    fn parse(s: &str) -> Option<Outcome> {
        match s {
            "pass" => Some(Outcome::Pass),
            "fail" => Some(Outcome::Fail),
            "timeout" => Some(Outcome::Timeout),
            _ => None,
        }
    }

    fn text(self) -> &'static str {
        match self {
            Outcome::Pass => "pass",
            Outcome::Fail => "fail",
            Outcome::Timeout => "timeout",
        }
    }
}

/// One row of the outcome file: the outcomes with RX0 and RX1.
#[derive(Debug)]
struct Row {
    rx0: Outcome,
    rx1: Outcome,
}

/// The rows of an outcome file (the form of `rx/mjsunit-outcomes.txt`) by path, or the first
/// bad line: not 3 tab fields, an outcome that is not pass, fail or timeout, a path twice, or a
/// file that passes with RX0 and not with RX1. No row may say that: the RX1 run must keep every
/// RX0 pass (plan section 4.5), so such a file fails the RX1 run against its `pass` column.
fn parse_rows(text: &str) -> Result<BTreeMap<String, Row>, String> {
    let mut out = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let at = format!("mjsunit-outcomes.txt:{}", n + 1);
        let f: Vec<&str> = line.split('\t').collect();
        let [path, rx0, rx1] = f[..] else {
            return Err(format!("{at}: 3 tab fields"));
        };
        let (Some(rx0), Some(rx1)) = (Outcome::parse(rx0), Outcome::parse(rx1)) else {
            return Err(format!("{at}: an outcome is pass, fail or timeout"));
        };
        if rx0 == Outcome::Pass && rx1 != Outcome::Pass {
            return Err(format!(
                "{at}: {path} passes with RX0 and is listed {} with RX1: the RX1 run must keep \
                 every RX0 pass",
                rx1.text()
            ));
        }
        if out.insert(path.to_owned(), Row { rx0, rx1 }).is_some() {
            return Err(format!("{at}: one row per file"));
        }
    }
    Ok(out)
}

/// The rows of `rx/mjsunit-outcomes.txt` by path.
fn rows() -> BTreeMap<String, Row> {
    parse_rows(OUTCOMES).unwrap_or_else(|e| panic!("{e}"))
}

// ---- the isolate: the builtins and compiler hooks (the form of tests/eval.rs) ----------------

fn failure(e: CodegenError) -> CompileFailure {
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            CompileFailure::Syntax(errors.first().message.clone())
        }
        CodegenError::Compile(CompileError::Range(r)) => CompileFailure::Range(r.message),
        CodegenError::Unsupported(u) => CompileFailure::Unsupported(u.feature.to_string()),
        CodegenError::Limit(m) => CompileFailure::Range(m),
        CodegenError::Internal(m) => CompileFailure::Internal(m),
    }
}

fn hook_eval(source: &str, ctx: &EvalContext) -> CompileResult {
    ep9_frontend::compile_eval(source, ctx, CompileOptions::default()).map_err(failure)
}

fn hook_function(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult {
    ep9_frontend::compile_function_ctor(kind, params, body, CompileOptions::default())
        .map_err(failure)
}

fn hook_script(source: &str) -> CompileResult {
    let opts = SourceOpts::script(Strictness::Sloppy);
    ep9_frontend::compile(source, opts, CompileOptions::default()).map_err(failure)
}

static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

/// `print(...)`: a few files call it; the output is not read.
fn print<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

thread_local! {
    /// The shim asserts that returned on this thread. Each file runs on a thread of its own,
    /// so the count starts at 0 for each file.
    static PASSED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// `__ep9_rx_assert_passed()`: the shim calls it each time one of its asserts returns.
fn assert_passed<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    PASSED.set(PASSED.get() + 1);
    Ok(Local::undefined())
}

/// A new isolate with `ep9_builtins::TABLE`, [`HOOKS`], `print` and the assert count
/// `__ep9_rx_assert_passed`.
fn isolate() -> Isolate {
    let mut iso = Isolate::new(IsolateConfig {
        builtins: Some(&ep9_builtins::TABLE),
        compiler: Some(&HOOKS),
        ..IsolateConfig::default()
    })
    .expect("an isolate");
    iso.register_host_function("print", 1, print);
    iso.register_host_function("__ep9_rx_assert_passed", 0, assert_passed);
    iso
}

/// The files of the `// Files:` lines of `text`, paths in the checkout (V8's test runner runs
/// them before the file).
fn extra_files(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.strip_prefix("// Files:"))
        .flat_map(str::split_whitespace)
        .map(str::to_owned)
        .collect()
}

/// What one run of a file gives: the outcome, the shim asserts that returned before the file
/// ended or was stopped, and the text of the outcome in [`record_text`] form (for fail the
/// [`exception_text`] or the compile error, for timeout "stopped", for pass empty).
#[derive(Debug)]
struct Run {
    outcome: Outcome,
    asserts: u64,
    text: String,
}

/// The problem of the run `got` of the file `rel` against its row, in the column of the
/// engine of this build (`rx1`), if any: an outcome that is not the listed one.
fn run_problem(rel: &str, row: &Row, rx1: bool, got: &Run) -> Option<String> {
    let build = if rx1 { "rx1" } else { "rx0" };
    let listed = if rx1 { row.rx1 } else { row.rx0 };
    (listed != got.outcome).then(|| {
        format!(
            "{rel}: {} with {build}, listed {}",
            got.outcome.text(),
            listed.text()
        )
    })
}

/// One message of a file's thread.
enum Event {
    /// The isolate is up: its handle stops the run.
    Started(TerminateHandle),
    /// The run ended: what it gave, and a heap verifier error.
    Done(Run, Option<String>),
}

/// `s` as the outcome file keeps a text: each tab a space, no leading or trailing space.
fn record_text(s: &str) -> String {
    s.replace('\t', " ").trim().to_owned()
}

/// `s` on one line (` | ` between lines), at most about `n` chars: a longer text keeps its
/// first and last `n / 2` chars (the reason of a long regexp error is at its end).
fn one_line(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.lines().collect::<Vec<_>>().join(" | ").chars().collect();
    if chars.len() <= n {
        return chars.into_iter().collect();
    }
    let head: String = chars[..n / 2].iter().collect();
    let tail: String = chars[chars.len() - n / 2..].iter().collect();
    format!("{head} ... {tail}")
}

/// The text of an uncaught exception: its message, and the first frame of its stack in a file
/// other than the shim (the assert's caller), else where it was made.
fn exception_text(e: &ep9_vm::Exception) -> String {
    let frame = e.stack.as_deref().and_then(|s| {
        s.lines()
            .map(str::trim)
            .find(|l| l.starts_with("at ") && !l.contains("mjsunit-shim.js"))
            .map(str::to_owned)
    });
    let at = frame
        .or_else(|| e.location.as_ref().map(|l| format!("at {l}")))
        .map(|f| format!(" ({f})"))
        .unwrap_or_default();
    format!("{}{at}", one_line(&e.message, 400))
}

/// Runs the shim, the `// Files:` files and then `text` (the file `rel`) on a fresh isolate on a
/// new thread.
fn run_file(rel: &str, text: String) -> Result<(Run, Duration), String> {
    let mut scripts = vec![("mjsunit-shim.js".to_owned(), SHIM.to_owned())];
    for f in extra_files(&text) {
        let path = corpus::mjsunit_root().join(&f);
        let extra =
            std::fs::read_to_string(&path).map_err(|e| format!("its // Files: file {f}: {e}"))?;
        scripts.push((f, extra));
    }
    scripts.push((rel.to_owned(), text));
    let (tx, rx) = channel();
    let t = Instant::now();
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let mut iso = isolate();
            if tx.send(Event::Started(iso.terminate_handle())).is_err() {
                return;
            }
            let opts = SourceOpts::script(Strictness::Sloppy);
            let mut units = Vec::new();
            let mut error = None;
            for (name, text) in &scripts {
                match ep9_frontend::compile(text, opts, CompileOptions::default()) {
                    Ok(unit) => units.push((name, unit)),
                    Err(e) => {
                        // Display, not Debug: the checked text keeps no span or field names.
                        let e = one_line(&e.to_string(), 400);
                        error = Some(format!("compile error in {name}: {e}"));
                        break;
                    }
                }
            }
            let (outcome, text) = match error {
                Some(e) => (Outcome::Fail, e),
                None => {
                    let r = iso.with_cx_checkpoint(|cx| {
                        for (name, unit) in units {
                            cx.run_script(unit, name)?;
                        }
                        Ok(())
                    });
                    match r {
                        Ok(()) => (Outcome::Pass, String::new()),
                        Err(e) if e.terminated => (Outcome::Timeout, "stopped".to_owned()),
                        Err(e) => (Outcome::Fail, exception_text(&e)),
                    }
                }
            };
            let run = Run {
                outcome,
                asserts: PASSED.get(),
                text: record_text(&text),
            };
            iso.collect_garbage();
            let heap = iso.verify_heap().err().map(|e| format!("{e:?}"));
            let _ = tx.send(Event::Done(run, heap));
        })
        .expect("a thread");
    let handle = match rx.recv_timeout(SOFT) {
        Ok(Event::Started(h)) => h,
        Ok(Event::Done(..)) => unreachable!("Started comes first"),
        Err(RecvTimeoutError::Timeout) => return Err("no isolate after the soft limit".into()),
        Err(RecvTimeoutError::Disconnected) => return Err("the thread panicked".into()),
    };
    let done = match rx.recv_timeout(SOFT.saturating_sub(t.elapsed())) {
        Err(RecvTimeoutError::Timeout) => {
            handle.terminate();
            rx.recv_timeout(HARD)
        }
        r => r,
    };
    match done {
        Ok(Event::Done(run, heap)) => match heap {
            Some(e) => Err(format!("the heap verifier: {e}")),
            None => Ok((run, t.elapsed())),
        },
        Ok(Event::Started(_)) => unreachable!("one Started"),
        Err(RecvTimeoutError::Timeout) => Err(format!(
            "a hang: still running {} s after the stop",
            HARD.as_secs()
        )),
        Err(RecvTimeoutError::Disconnected) => Err("the thread panicked".into()),
    }
}

#[test]
#[ignore = "needs third_party/v8-mjsunit (scripts/sync-v8-mjsunit.sh); run with --ignored"]
fn mjsunit_regexp_files() {
    let rx1 = ep9_vm::build_info().features.contains(&"rx1");
    let build = if rx1 { "rx1" } else { "rx0" };
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let rows = rows();
    let (files, all) = corpus::mjsunit_files();
    let mut problems = Vec::new();
    let mut counts = BTreeMap::new();
    let mut hangs = 0;
    let started = Instant::now();
    for (rel, text) in files.iter().cloned() {
        let row = rows.get(&rel);
        match run_file(&rel, text) {
            Ok((run, time)) => {
                let detail = match run.outcome {
                    Outcome::Pass => format!("{} asserts", run.asserts),
                    Outcome::Fail => format!("after {} asserts: {}", run.asserts, run.text),
                    Outcome::Timeout => run.text.clone(),
                };
                println!(
                    "RX-MJSUNIT {build} {profile} {} {} ms {rel}: {detail}",
                    run.outcome.text(),
                    time.as_millis()
                );
                *counts.entry(run.outcome.text()).or_insert(0usize) += 1;
                if let Some(p) = row.and_then(|row| run_problem(&rel, row, rx1, &run)) {
                    problems.push(p);
                }
            }
            Err(e) => {
                println!("RX-MJSUNIT {build} {profile} error {rel}: {e}");
                problems.push(format!("{rel}: {e}"));
                if e.starts_with("a hang") {
                    hangs += 1;
                    if hangs >= MAX_HANGS {
                        problems.push(format!("stopped after {hangs} hangs"));
                        break;
                    }
                }
            }
        }
    }
    let names: BTreeSet<&str> = files.iter().map(|(rel, _)| rel.as_str()).collect();
    for rel in &names {
        if !rows.contains_key(*rel) {
            problems.push(format!("{rel}: no row in rx/mjsunit-outcomes.txt"));
        }
    }
    for rel in rows.keys() {
        if !names.contains(rel.as_str()) {
            problems.push(format!(
                "{rel}: a row but not a runnable file of the checkout"
            ));
        }
    }
    println!(
        "RX-MJSUNIT {build} {profile}: {} files run of {all} with regexp in the path, {} pass, \
         {} fail, {} timeout; listed RX0 pass {}, RX1 pass {} (no row drops an RX0 pass); {} s",
        files.len(),
        counts.get("pass").unwrap_or(&0),
        counts.get("fail").unwrap_or(&0),
        counts.get("timeout").unwrap_or(&0),
        rows.values().filter(|r| r.rx0 == Outcome::Pass).count(),
        rows.values().filter(|r| r.rx1 == Outcome::Pass).count(),
        started.elapsed().as_secs()
    );
    assert!(
        problems.is_empty(),
        "{} problems:\n{}",
        problems.len(),
        problems.join("\n")
    );
    assert!(files.len() >= 90, "{} runnable files", files.len());
}

/// The committed outcome file parses, and no row can let a file lose its RX0 pass: a row that
/// passes with RX0 and fails or times out with RX1 is refused, also with more fields (the
/// review's case: a row that names an unrelated rx1-known.txt pair). Needs no checkout, so it
/// runs in every ep9_builtins test job.
#[test]
fn outcome_rows_keep_every_rx0_pass() {
    let rows = parse_rows(OUTCOMES).expect("tests/rx/mjsunit-outcomes.txt");
    assert!(rows.len() >= 90, "{} rows", rows.len());
    let good =
        parse_rows("# a comment\n\na.js\tfail\tpass\nb.js\ttimeout\ttimeout\nc.js\tpass\tpass\n")
            .expect("good rows");
    assert_eq!(good.len(), 3);
    assert_eq!(
        (good["a.js"].rx0, good["a.js"].rx1),
        (Outcome::Fail, Outcome::Pass)
    );
    for (bad, why) in [
        ("a.js\tpass\tfail", "the RX1 run must keep every RX0 pass"),
        (
            "a.js\tpass\ttimeout",
            "the RX1 run must keep every RX0 pass",
        ),
        ("a.js\tpass\tfail\tvi\t\\\\P{ASCII}", "3 tab fields"),
        ("a.js\tpass", "3 tab fields"),
        ("a.js\tpass\tok", "an outcome is pass, fail or timeout"),
        ("a.js\tfail\tfail\na.js\tfail\tfail", "one row per file"),
    ] {
        let e = parse_rows(bad).expect_err(bad);
        assert!(e.contains(why), "{bad:?}: {e}");
    }
}

/// The pin of the mjsunit checkout.
const MJSUNIT_PIN: &str = include_str!("../../../third_party/v8-mjsunit.commit");

/// ep9_rx1's crate doc: the header of its port table names the V8 commit of the RX1 port.
const RX1_LIB: &str = include_str!("../../ep9_rx1/src/lib.rs");

/// The mjsunit pin is the V8 commit of the RX1 port (the plan's rule): a re-pin of the port
/// that leaves `third_party/v8-mjsunit.commit` behind fails here, so the L4 checks never run
/// the V8 tests of an older V8. Needs no checkout, so it runs in every ep9_builtins test job.
#[test]
fn the_mjsunit_pin_is_the_port_pin() {
    let pin = MJSUNIT_PIN.trim();
    assert!(
        pin.len() == 40 && pin.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "third_party/v8-mjsunit.commit: a full lowercase commit id, not {pin:?}"
    );
    let port: Vec<&str> = RX1_LIB
        .lines()
        .filter_map(|l| l.strip_prefix("//! | File | Ported from (V8 at "))
        .filter_map(|rest| rest.strip_suffix(") |"))
        .collect();
    assert_eq!(
        port,
        [pin],
        "crates/ep9_rx1/src/lib.rs names the port pin once, and it is the mjsunit pin"
    );
}

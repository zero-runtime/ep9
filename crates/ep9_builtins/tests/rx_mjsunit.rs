//! RX1 step 5, the L4 corpus checks: V8's mjsunit RegExp files on ep9, once with RX0
//! (`--features ep9_vm/rx0`) and once with RX1 (`--features ep9_vm/rx1`). The files come from the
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
//! `rx/mjsunit-outcomes.txt` lists each file with its outcome with RX0 and with RX1, and for
//! each fail cell where the file stopped: a failure line with the asserts that returned and the
//! failure text. The test fails when the files differ from the rows and when a run differs from
//! its row for the engine of this build: another outcome, or a fail at another place (an RX1
//! break before the known failure of a file that fails with both). A row that passes with RX0
//! passes with RX1, and a row that fails with RX0 passes with RX1 or fails with RX1 at the
//! same place: the same asserts and the same frame (`parse_rows` refuses other rows; the plain
//! test `outcome_rows_keep_every_rx0_pass` checks the file in every ep9_builtins test job). So
//! an RX1 run that loses an RX0 pass, or stops before or away from the place where RX0 fails,
//! fails against its column, and a row edited to hide it fails the RX0 run or the parse (a row
//! that times out with RX0 has no such rule). It prints one
//! `RX-MJSUNIT` line per file and a count line. Run: `bash scripts/sync-v8-mjsunit.sh`, then
//! `cargo test --locked -p ep9_builtins --features ep9_vm/rx0|ep9_vm/rx1 --test rx_mjsunit --
//! --include-ignored --nocapture` (CI's job `rx1` runs both, in debug).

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
/// the slowest file that passes took 5.7 s in debug and 0.17 s in release (with the assert
/// count; 111,415 asserts), and each file listed `timeout` ran past 60 s in debug and past 20 s
/// in release, so neither side is near it.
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

/// Where a failing file stopped: the shim asserts that returned before, and the failure text.
#[derive(Debug, PartialEq, Eq)]
struct Failure {
    asserts: u64,
    text: String,
}

/// One cell of a row: the outcome of the file with one engine and, for fail (only then), where
/// it stopped.
#[derive(Debug)]
struct Cell {
    outcome: Outcome,
    failure: Option<Failure>,
}

/// One row of the outcome file: the cells with RX0 and RX1.
#[derive(Debug)]
struct Row {
    rx0: Cell,
    rx1: Cell,
}

/// The two forms of a line of the outcome file.
const LINE_FORMS: &str = "a row is <path> TAB <outcome with RX0> TAB <outcome with RX1>, a \
                          failure line is <path> TAB <rx0|rx1> TAB <asserts> TAB <failure text>";

/// Where a failure text says the file stopped: its frame (the last ` (at ...)`, which
/// [`exception_text`] puts at the end), else the whole text (a compile error: the file, line,
/// column and message of the frontend, which do not depend on the engine).
fn place_of(text: &str) -> &str {
    match text.rfind(" (at ") {
        Some(i) if text.ends_with(')') => &text[i + 1..],
        _ => text,
    }
}

/// The rows of an outcome file (the form of `rx/mjsunit-outcomes.txt`) by path, with the failure
/// lines in their cells, or the first bad line. A row: 3 tab fields, each outcome pass, fail or
/// timeout, one row per path, no file that passes with RX0 and not with RX1 (the RX1 run must
/// keep every RX0 pass, plan section 4.5, so such a file fails the RX1 run against its `pass`
/// column), and no file that fails with RX0 and times out with RX1. A failure line: 4 tab
/// fields, asserts a number, a text that is not empty and has no [`breaks_a_line`] char (tab,
/// CR, ...) and no leading or trailing space ([`record_text`] gives such a text), one per cell,
/// for a cell whose outcome is fail; each fail cell has one. A row that fails with both
/// engines: RX1 stops at RX0's place, the same asserts and [`place_of`] the text. The count
/// alone cannot order two runs (an RX1 break that adds matches runs more asserts in a
/// callback), nor can the frame alone (a helper fails at one frame for each call), so a row
/// that lists RX1 at another place, before RX0's or not, is refused.
fn parse_rows(text: &str) -> Result<BTreeMap<String, Row>, String> {
    let mut out = BTreeMap::new();
    // The line of each row, and each failure line by (path, column is RX1) with its line.
    let mut row_at = BTreeMap::new();
    let mut failures = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let at = format!("mjsunit-outcomes.txt:{}", n + 1);
        let f: Vec<&str> = line.splitn(4, '\t').collect();
        match f.get(1).copied() {
            Some(column @ ("rx0" | "rx1")) => {
                let [path, _, asserts, text] = f[..] else {
                    return Err(format!(
                        "{at}: a failure line has 4 tab fields ({LINE_FORMS})"
                    ));
                };
                let Ok(asserts) = asserts.parse::<u64>() else {
                    return Err(format!("{at}: asserts is a number, not {asserts:?}"));
                };
                if text.is_empty() || text.contains(breaks_a_line) || text.trim() != text {
                    return Err(format!(
                        "{at}: a failure text is not empty and has no tab or other control char, \
                         no line separator and no leading or trailing space"
                    ));
                }
                let failure = Failure {
                    asserts,
                    text: text.to_owned(),
                };
                let cell = (path.to_owned(), column == "rx1");
                if failures.insert(cell, (at.clone(), failure)).is_some() {
                    return Err(format!("{at}: one failure line per cell"));
                }
            }
            Some(o) if Outcome::parse(o).is_none() => {
                return Err(format!(
                    "{at}: field 2 is an outcome (pass, fail or timeout) or a column (rx0 or \
                     rx1): {LINE_FORMS}"
                ));
            }
            _ => {
                let [path, rx0, rx1] = f[..] else {
                    return Err(format!("{at}: 3 tab fields"));
                };
                let (Some(rx0), Some(rx1)) = (Outcome::parse(rx0), Outcome::parse(rx1)) else {
                    return Err(format!("{at}: an outcome is pass, fail or timeout"));
                };
                if rx0 == Outcome::Pass && rx1 != Outcome::Pass {
                    return Err(format!(
                        "{at}: {path} passes with RX0 and is listed {} with RX1: the RX1 run \
                         must keep every RX0 pass",
                        rx1.text()
                    ));
                }
                if rx0 == Outcome::Fail && rx1 == Outcome::Timeout {
                    return Err(format!(
                        "{at}: {path} fails with RX0 and is listed timeout with RX1: RX1 must \
                         pass or stop where RX0 stops"
                    ));
                }
                let cell = |outcome| Cell {
                    outcome,
                    failure: None,
                };
                let row = Row {
                    rx0: cell(rx0),
                    rx1: cell(rx1),
                };
                if out.insert(path.to_owned(), row).is_some() {
                    return Err(format!("{at}: one row per file"));
                }
                row_at.insert(path.to_owned(), at);
            }
        }
    }
    for ((path, rx1), (at, failure)) in failures {
        let Some(row) = out.get_mut(&path) else {
            return Err(format!("{at}: a failure line for {path}, which has no row"));
        };
        let cell = if rx1 { &mut row.rx1 } else { &mut row.rx0 };
        if cell.outcome != Outcome::Fail {
            return Err(format!(
                "{at}: a failure line for a cell that is not fail ({path} is {} with {})",
                cell.outcome.text(),
                if rx1 { "rx1" } else { "rx0" }
            ));
        }
        cell.failure = Some(failure);
    }
    for (path, row) in &out {
        let at = &row_at[path];
        for (column, cell) in [("rx0", &row.rx0), ("rx1", &row.rx1)] {
            if cell.outcome == Outcome::Fail && cell.failure.is_none() {
                return Err(format!(
                    "{at}: {path}: {column} is fail and has no failure line (a run of the \
                     file that fails prints it)"
                ));
            }
        }
        if let (Some(f0), Some(f1)) = (&row.rx0.failure, &row.rx1.failure)
            && (f1.asserts, place_of(&f1.text)) != (f0.asserts, place_of(&f0.text))
        {
            return Err(format!(
                "{at}: {path} fails with both engines and RX1 does not stop where RX0 stops \
                 (RX1 after {} asserts, {}; RX0 after {} asserts, {}): a row that fails with \
                 both lists the same asserts and frame",
                f1.asserts,
                place_of(&f1.text),
                f0.asserts,
                place_of(&f0.text)
            ));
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
/// engine of this build (`rx1`), if any: an outcome that is not the listed one, or a fail at
/// another place (other asserts or another text) than the failure line. When the run fails,
/// the problem ends with the failure line of this run (the line to paste below the row).
fn run_problem(rel: &str, row: &Row, rx1: bool, got: &Run) -> Option<String> {
    let build = if rx1 { "rx1" } else { "rx0" };
    let cell = if rx1 { &row.rx1 } else { &row.rx0 };
    let (n, t) = (got.asserts, &got.text);
    let line = format!("the failure line of this run: {rel}\t{build}\t{n}\t{t}");
    if cell.outcome != got.outcome {
        let line = match got.outcome {
            Outcome::Fail => format!("; {line}"),
            Outcome::Pass | Outcome::Timeout => String::new(),
        };
        return Some(format!(
            "{rel}: {} with {build}, listed {}{line}",
            got.outcome.text(),
            cell.outcome.text()
        ));
    }
    if got.outcome != Outcome::Fail {
        return None;
    }
    let listed = match &cell.failure {
        Some(f) if (f.asserts, f.text.as_str()) == (got.asserts, got.text.as_str()) => {
            return None;
        }
        Some(f) => format!("{} asserts, {}", f.asserts, f.text),
        None => "no failure line".to_owned(),
    };
    Some(format!(
        "{rel}: fails with {build} at another place: listed {listed}; got {n} asserts, {t}; {line}"
    ))
}

/// One message of a file's thread.
enum Event {
    /// The isolate is up: its handle stops the run.
    Started(TerminateHandle),
    /// The run ended: what it gave, and a heap verifier error.
    Done(Run, Option<String>),
}

/// A char that a failure text does not keep: a control char (tab, CR, ...) or a Unicode line
/// or paragraph separator. Terminals, log viewers and editors break the printed line at it or
/// drop it, so a pasted failure line would no longer match its run.
fn breaks_a_line(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// `s` as the outcome file keeps a text: each [`breaks_a_line`] char a space, no leading or
/// trailing space.
fn record_text(s: &str) -> String {
    s.replace(breaks_a_line, " ").trim().to_owned()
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
        rows.values()
            .filter(|r| r.rx0.outcome == Outcome::Pass)
            .count(),
        rows.values()
            .filter(|r| r.rx1.outcome == Outcome::Pass)
            .count(),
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

/// The committed outcome file parses, and no row can let a file lose its RX0 pass or hide an
/// RX1 break in a file that fails with RX0: a row that passes with RX0 and fails or times out
/// with RX1 is refused, also with more fields (the review's case: a row that names an unrelated
/// rx1-known.txt pair), and so are a row that fails with RX0 and times out with RX1 and a
/// fail/fail row whose RX1 failure line has other asserts or another frame than its RX0 one
/// (fewer, or more as from extra callback calls; the same asserts at another frame). Each fail
/// cell has exactly one failure line, and only a fail cell has one. Needs no checkout, so it
/// runs in every ep9_builtins test job.
#[test]
fn outcome_rows_keep_every_rx0_pass() {
    let rows = parse_rows(OUTCOMES).expect("tests/rx/mjsunit-outcomes.txt");
    assert!(rows.len() >= 90, "{} rows", rows.len());
    // d.js: as regexp-global.js, the engines fail at one place with other messages; e.js: a
    // compile error has no frame, so its whole text is the place.
    let good = parse_rows(
        "# a comment\n\na.js\tfail\tpass\na.js\trx0\t3\tError: a (at a.js:4:1)\n\
         b.js\ttimeout\ttimeout\nc.js\tpass\tpass\nd.js\tfail\tfail\n\
         d.js\trx1\t2\tError: d | two (at f (d.js:9:5))\nd.js\trx0\t2\tError: d (at f (d.js:9:5))\n\
         e.js\tfail\tfail\ne.js\trx0\t0\tcompile error in e.js: 1:2: E\n\
         e.js\trx1\t0\tcompile error in e.js: 1:2: E\n",
    )
    .expect("good rows");
    assert_eq!(good.len(), 5);
    let a = &good["a.js"];
    assert_eq!(
        (a.rx0.outcome, a.rx1.outcome),
        (Outcome::Fail, Outcome::Pass)
    );
    let place = |asserts, text: &str| {
        Some(Failure {
            asserts,
            text: text.to_owned(),
        })
    };
    assert_eq!(a.rx0.failure, place(3, "Error: a (at a.js:4:1)"));
    assert_eq!(a.rx1.failure, None);
    let d = &good["d.js"];
    assert_eq!(d.rx0.failure, place(2, "Error: d (at f (d.js:9:5))"));
    assert_eq!(d.rx1.failure, place(2, "Error: d | two (at f (d.js:9:5))"));
    // Each bad text with its error, all checked before the test fails.
    let mut wrong = Vec::new();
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
        ("a.js\tok\tpass", "a failure line is <path> TAB <rx0|rx1>"),
        (
            "a.js\tfail\tpass",
            "a.js: rx0 is fail and has no failure line",
        ),
        (
            "a.js\tfail\tfail\na.js\trx0\t1\tE",
            "a.js: rx1 is fail and has no failure line",
        ),
        (
            "a.js\tpass\tpass\na.js\trx1\t1\tE",
            "a failure line for a cell that is not fail",
        ),
        (
            "a.js\ttimeout\tfail\na.js\trx0\t1\tE\na.js\trx1\t1\tE",
            "a failure line for a cell that is not fail",
        ),
        ("a.js\trx0\t1\tE", "no row"),
        (
            "a.js\tfail\tpass\na.js\trx0\t1\tE\na.js\trx0\t1\tE",
            "one failure line per cell",
        ),
        (
            "a.js\tfail\ttimeout\na.js\trx0\t1\tE",
            "fails with RX0 and is listed timeout with RX1",
        ),
        (
            "a.js\tfail\tfail\na.js\trx0\t2\tE\na.js\trx1\t1\tE",
            "RX1 does not stop where RX0 stops",
        ),
        // More asserts at an earlier frame (an RX1 break that runs a callback more often).
        (
            "a.js\tfail\tfail\na.js\trx0\t72\tE (at a.js:169:14)\n\
             a.js\trx1\t89\tF (at a.js:63:1)",
            "RX1 does not stop where RX0 stops",
        ),
        // The same asserts at another frame (an RX1 break at a line with no assert after the
        // last one that returned).
        (
            "a.js\tfail\tfail\na.js\trx0\t72\tE (at a.js:169:14)\n\
             a.js\trx1\t72\tE (at a.js:161:14)",
            "RX1 does not stop where RX0 stops",
        ),
        // Without a frame the whole text is the place.
        (
            "a.js\tfail\tfail\na.js\trx0\t0\tcompile error in a.js: 1:2: E\n\
             a.js\trx1\t0\tcompile error in a.js: 3:4: E",
            "RX1 does not stop where RX0 stops",
        ),
        ("a.js\tfail\tpass\na.js\trx0\tx\tE", "asserts is a number"),
        ("a.js\tfail\tpass\na.js\trx0\t-1\tE", "asserts is a number"),
        ("a.js\tfail\tpass\na.js\trx0\t1\t", "a failure text"),
        ("a.js\tfail\tpass\na.js\trx0\t1\t E", "a failure text"),
        ("a.js\tfail\tpass\na.js\trx0\t1\tE\tF", "a failure text"),
        ("a.js\tfail\tpass\na.js\trx0\t1\tE\rF", "a failure text"),
        (
            "a.js\tfail\tpass\na.js\trx0\t1\tE\u{2028}F",
            "a failure text",
        ),
        (
            "a.js\tfail\tpass\na.js\trx0\t1",
            "a failure line has 4 tab fields",
        ),
    ] {
        match parse_rows(bad) {
            Ok(_) => wrong.push(format!("{bad:?}: accepted, want an error with {why:?}")),
            Err(e) if !e.contains(why) => wrong.push(format!("{bad:?}: {e}, want {why:?}")),
            Err(_) => {}
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The row that the RX0 run and the RX1 run of a file give.
fn row_from(rx0: &Run, rx1: &Run) -> Row {
    let cell = |r: &Run| Cell {
        outcome: r.outcome,
        failure: (r.outcome == Outcome::Fail).then(|| Failure {
            asserts: r.asserts,
            text: r.text.clone(),
        }),
    };
    Row {
        rx0: cell(rx0),
        rx1: cell(rx1),
    }
}

/// The run of `text` as the mjsunit file `rel` (the shim first).
fn run(rel: &str, text: &str) -> Run {
    run_file(rel, text.to_owned())
        .unwrap_or_else(|e| panic!("{rel}: {e}"))
        .0
}

/// The runs of the file `known`, which fails at a known place, and of the same file on an
/// engine that breaks at an earlier line (`known` with `from` replaced by `to`); both fail.
fn known_and_early(known: &str, from: &str, to: &str) -> (Run, Run) {
    let k = run("rx-break.js", known);
    let e = run("rx-break.js", &known.replace(from, to));
    assert_eq!(
        (k.outcome, e.outcome),
        (Outcome::Fail, Outcome::Fail),
        "{known}"
    );
    (k, e)
}

/// The run `early` does not match the row of the known failure, in either column, and a row
/// edited to list it as the RX1 place is refused.
fn early_does_not_match(case: &str, known: &Run, early: &Run) {
    let row = row_from(known, known);
    for rx1 in [false, true] {
        assert_eq!(run_problem("rx-break.js", &row, rx1, known), None, "{case}");
        assert!(
            run_problem("rx-break.js", &row, rx1, early).is_some(),
            "{case}: an earlier break matches the row of the known failure (rx1 = {rx1})"
        );
    }
    let edited = format!(
        "rx-break.js\tfail\tfail\nrx-break.js\trx0\t{}\t{}\nrx-break.js\trx1\t{}\t{}\n",
        known.asserts, known.text, early.asserts, early.text
    );
    let e = parse_rows(&edited).expect_err(case);
    assert!(
        e.contains("RX1 does not stop where RX0 stops"),
        "{case}: {e}"
    );
}

/// A file that fails with both engines at a known place (as regexp-global.js at line 169): an
/// RX1 break at an earlier line still fails the file, so only the place shows it. The run of
/// the broken file must not match the row of the known failure, in either column. Three
/// cases: the same asserts and another text; the same text and fewer asserts (a file that
/// fails in a helper, as es6/regexp-tostring.js in testThrows); both other. So a check of the
/// text alone, or of the count alone, fails here.
#[test]
fn an_earlier_break_in_a_failing_file_does_not_match_its_row() {
    // The break is at a line with no assert after the last one that returned: a TypeError.
    const NO_ASSERT_BEFORE: &str = "assertEquals(\"b\", /b/.exec(\"abc\")[0]);\n\
                                    var parts = \"abc\".split(/b/); parts[1].length;\n\
                                    throw new Error(\"the known failure\");\n";
    let (known, early) = known_and_early(NO_ASSERT_BEFORE, "split(/b/)", "split(/x/)");
    assert_eq!((known.asserts, early.asserts), (1, 1));
    assert_ne!(known.text, early.text);
    early_does_not_match("the same asserts", &known, &early);

    // The break and the known failure are the same assert in a helper: the same text.
    const IN_A_HELPER: &str = "function check(b) { assertTrue(b); }\n\
                               check(/b/.test(\"abc\"));\n\
                               check(\"abc\".split(/b/).length === 2);\n\
                               check(false);\n";
    let (known, early) = known_and_early(IN_A_HELPER, "split(/b/)", "split(/x/)");
    // assertTrue calls assertEquals: each check counts 2.
    assert_eq!((known.asserts, early.asserts), (4, 2));
    assert_eq!(known.text, early.text);
    early_does_not_match("the same text", &known, &early);

    // An assert that fails at line 2: fewer asserts and another text.
    const KNOWN: &str = "assertEquals(\"b\", /b/.exec(\"abc\")[0]);\n\
                         assertEquals([\"a\", \"c\"], \"abc\".split(/b/));\n\
                         throw new Error(\"the known failure\");\n";
    let (known, early) = known_and_early(KNOWN, "split(/b/)", "split(/x/)");
    assert_eq!((known.asserts, early.asserts), (2, 1));
    early_does_not_match("both other", &known, &early);
}

/// A run that fails where its row lists another outcome (a file listed timeout or pass that
/// now fails) prints its failure line too: the row then needs one, and only a run can give it.
/// A run that passes or times out against a fail row has no line to print.
#[test]
fn a_new_fail_prints_its_failure_line() {
    let rows =
        parse_rows("d.js\ttimeout\ttimeout\ne.js\tfail\tfail\ne.js\trx0\t2\tE\ne.js\trx1\t2\tE\n")
            .expect("rows");
    let fail = Run {
        outcome: Outcome::Fail,
        asserts: 3,
        text: "Error: e (at d.js:4:1)".to_owned(),
    };
    let timeout = Run {
        outcome: Outcome::Timeout,
        asserts: 0,
        text: "stopped".to_owned(),
    };
    for (rx1, build) in [(false, "rx0"), (true, "rx1")] {
        let p = run_problem("d.js", &rows["d.js"], rx1, &fail).expect("a fail listed timeout");
        let line =
            format!("the failure line of this run: d.js\t{build}\t3\tError: e (at d.js:4:1)");
        assert!(p.ends_with(&line), "{p}");
        let p = run_problem("e.js", &rows["e.js"], rx1, &timeout).expect("a timeout listed fail");
        assert!(!p.contains("the failure line"), "{p}");
    }
}

/// A failure text keeps no char that breaks the printed line: a CR, another control char
/// (NEL, ESC, tab) or a line or paragraph separator in a message becomes a space, so the
/// printed failure line pastes as it is.
#[test]
fn a_failure_text_is_one_plain_line() {
    assert_eq!(
        record_text("\tError: a\rb\u{85}c\u{1b}d\u{2028}e\u{2029}f\tg \r"),
        "Error: a b c d e f g"
    );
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

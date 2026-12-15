//! RX1 step 5, the L4 corpus checks: V8's mjsunit RegExp files on ep9, once with RX0 (the
//! default build) and once with RX1 (`--features ep9_vm/rx1`). The files come from the
//! git-ignored checkout `third_party/v8-mjsunit` (`scripts/sync-v8-mjsunit.sh`; pin
//! `third_party/v8-mjsunit.commit`, the V8 commit of the RX1 port): each `.js` file under
//! `test/mjsunit` with "regexp" in its path that has no `// Flags:` line and no V8 native call
//! (`%Name(`; the rule is `mjsunit_runnable` of ep9_rx1's `tests/corpus/mod.rs`).
//!
//! Each file runs on a fresh isolate on its own thread: first `rx/mjsunit-shim.js` (ep9's own
//! assert functions, with the names that the files call), then the file, both sloppy scripts.
//! The file passes when both end with no uncaught exception. A file still running after
//! [`SOFT`] is stopped (`TerminateHandle`) and counts as `timeout`; a file that does not stop
//! within [`HARD`] after that fails the test (a code build of RX1 polls nowhere), and the test
//! does not wait for it. Then the heap is collected and verified.
//!
//! `rx/mjsunit-outcomes.txt` lists each file with its outcome with RX0 and with RX1. The test
//! fails when the files differ from the rows, when a file's outcome differs from its row for
//! the engine of this build, and when a file passes with RX0 but not with RX1 and its row does
//! not name a row of `ep9_vm`'s `src/tests/rx1-known.txt` (the known RX0/RX1 differences that
//! the ep9_vm test `differential_test262` checks on the same files). It prints one
//! `RX-MJSUNIT` line per file and a count line. Run: `bash scripts/sync-v8-mjsunit.sh`, then
//! `cargo test --locked -p ep9_builtins [--features ep9_vm/rx1] --test rx_mjsunit -- --ignored
//! --nocapture` (CI's job `rx1` runs both, in debug).

mod common;

#[path = "../../ep9_rx1/tests/corpus/mod.rs"]
mod corpus;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_vm::TerminateHandle;

/// The assert functions (ep9's own; see its header).
const SHIM: &str = include_str!("rx/mjsunit-shim.js");

/// The listed outcomes.
const OUTCOMES: &str = include_str!("rx/mjsunit-outcomes.txt");

/// The known RX0/RX1 differences of the ep9_vm RegExp tests.
const KNOWN: &str = include_str!("../../ep9_vm/src/tests/rx1-known.txt");

/// The run time after which a file is stopped and counts as `timeout`.
const SOFT: Duration = Duration::from_secs(if cfg!(debug_assertions) { 60 } else { 20 });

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

/// One row of the outcome file: the outcomes with RX0 and RX1, and the (flags, pattern) of a
/// row of `rx1-known.txt` when RX0 passes and RX1 does not.
struct Row {
    rx0: Outcome,
    rx1: Outcome,
    known: Option<(String, String)>,
}

/// The rows of `rx/mjsunit-outcomes.txt` by path.
fn rows() -> BTreeMap<String, Row> {
    let mut out = BTreeMap::new();
    for (n, line) in OUTCOMES.lines().enumerate() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        let at = format!("mjsunit-outcomes.txt:{}", n + 1);
        assert!(f.len() == 3 || f.len() == 5, "{at}: 3 or 5 tab fields");
        let (Some(rx0), Some(rx1)) = (Outcome::parse(f[1]), Outcome::parse(f[2])) else {
            panic!("{at}: an outcome is pass, fail or timeout");
        };
        let known = (f.len() == 5).then(|| (f[3].to_owned(), f[4].to_owned()));
        assert_eq!(
            known.is_some(),
            rx0 == Outcome::Pass && rx1 != Outcome::Pass,
            "{at}: a row of rx1-known.txt (fields 4 and 5) only and always when RX0 passes \
             and RX1 does not"
        );
        let old = out.insert(f[0].to_owned(), Row { rx0, rx1, known });
        assert!(old.is_none(), "{at}: one row per file");
    }
    out
}

/// The (flags, pattern) of each row of `rx1-known.txt`, in its text form (`-` for no flags).
fn known_pairs() -> BTreeSet<(String, String)> {
    KNOWN
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(4, '\t').collect();
            (f.len() == 4).then(|| (f[1].to_owned(), f[2].to_owned()))
        })
        .collect()
}

/// One message of a file's thread.
enum Event {
    /// The isolate is up: its handle stops the run.
    Started(TerminateHandle),
    /// The run ended: the outcome, its text, and a heap verifier error.
    Done(Outcome, String, Option<String>),
}

/// The first line of `s`, at most 300 chars.
fn short(s: &str) -> String {
    s.lines().next().unwrap_or("").chars().take(300).collect()
}

/// Runs the shim and then `text` (the file `rel`) on a fresh isolate on a new thread.
fn run_file(rel: &str, text: String) -> Result<(Outcome, String, Duration), String> {
    let (tx, rx) = channel();
    let name = rel.to_owned();
    let t = Instant::now();
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let mut iso = common::isolate(false);
            if tx.send(Event::Started(iso.terminate_handle())).is_err() {
                return;
            }
            let opts = || SourceOpts::script(Strictness::Sloppy);
            let shim = ep9_frontend::compile(SHIM, opts(), CompileOptions::default())
                .expect("the shim compiles");
            let (outcome, detail) =
                match ep9_frontend::compile(&text, opts(), CompileOptions::default()) {
                    Err(e) => (Outcome::Fail, format!("compile error: {e:?}")),
                    Ok(unit) => {
                        let r = iso.with_cx_checkpoint(|cx| {
                            cx.run_script(shim, "mjsunit-shim.js")?;
                            cx.run_script(unit, &name).map(|_| ())
                        });
                        match r {
                            Ok(()) => (Outcome::Pass, String::new()),
                            Err(e) if e.terminated => (Outcome::Timeout, "stopped".to_owned()),
                            Err(e) => {
                                let at = e.location.map(|l| format!(" ({l})")).unwrap_or_default();
                                (Outcome::Fail, format!("{}{at}", short(&e.message)))
                            }
                        }
                    }
                };
            iso.collect_garbage();
            let heap = iso.verify_heap().err().map(|e| format!("{e:?}"));
            let _ = tx.send(Event::Done(outcome, detail, heap));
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
        Ok(Event::Done(outcome, detail, heap)) => match heap {
            Some(e) => Err(format!("the heap verifier: {e}")),
            None => Ok((outcome, detail, t.elapsed())),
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
    let known = known_pairs();
    let (files, all) = corpus::mjsunit_files();
    let mut problems = Vec::new();
    let mut counts = BTreeMap::new();
    let mut hangs = 0;
    let started = Instant::now();
    for (rel, text) in files.iter().cloned() {
        let row = rows.get(&rel);
        match run_file(&rel, text) {
            Ok((outcome, detail, time)) => {
                println!(
                    "RX-MJSUNIT {build} {profile} {} {} ms {rel}{}{detail}",
                    outcome.text(),
                    time.as_millis(),
                    if detail.is_empty() { "" } else { ": " }
                );
                *counts.entry(outcome.text()).or_insert(0usize) += 1;
                if let Some(row) = row {
                    let listed = if rx1 { row.rx1 } else { row.rx0 };
                    if listed != outcome {
                        problems.push(format!(
                            "{rel}: {} with {build}, listed {}",
                            outcome.text(),
                            listed.text()
                        ));
                    }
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
    for (rel, row) in &rows {
        if !names.contains(rel.as_str()) {
            problems.push(format!(
                "{rel}: a row but not a runnable file of the checkout"
            ));
        }
        if let Some(pair) = &row.known
            && !known.contains(pair)
        {
            problems.push(format!(
                "{rel}: names {} {} but rx1-known.txt has no such row",
                pair.0, pair.1
            ));
        }
    }
    let lost = rows
        .values()
        .filter(|r| r.rx0 == Outcome::Pass && r.rx1 != Outcome::Pass)
        .count();
    println!(
        "RX-MJSUNIT {build} {profile}: {} files run of {all} with regexp in the path, {} pass, \
         {} fail, {} timeout; listed RX0 pass {}, RX1 pass {}, RX0-pass-RX1-fail {lost} (each \
         with a row of rx1-known.txt); {} s",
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

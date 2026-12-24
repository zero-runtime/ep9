//! R40 W2-1, an info run (not a gate: `#[ignore]`): the WPT tests of Headers, Request and
//! Response with WPT's own testharness.js, on `ep9rt` and on node.
//!
//! ```text
//! bash scripts/sync-wpt-fetch.sh   the checkout third_party/wpt-fetch (the pin in
//!                                  third_party/wpt-fetch.commit: the WPT resources commit of
//!                                  node v24.22.1's fixtures)
//! cargo test ... --test wpt_fetch -- --ignored --nocapture
//!   each file of FILES ─► ep9rt tests/wpt_fetch/run.js <wpt> <file> ─┐
//!                      ─► node  tests/wpt_fetch/run.js <wpt> <file> ─┴► "<file> ep9 <pass>/<total>
//!                                                                         node <pass>/<total>"
//! ```
//!
//! After each count line come the `result` lines of the tests that did not pass, ep9's then
//! node's (`  ep9 result <status> <name> | <message>`), so a difference can be read.
//!
//! A missing checkout, or a file that is not at the pin, is a skip line. Each child runs under
//! the time guard of `tests/e2e.rs` ([`LIMIT`]; killed through its own `Child` handle). The counts
//! go to the gap ledger (`docs/plan/notes/mvp-fetch-gaps.md`); no count is a done-line item.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The time limit of one child process.
const LIMIT: Duration = Duration::from_secs(600);

/// The WPT files of the run (paths under the checkout). `response-from-stream` is out: it needs
/// ReadableStream (not in the MVP).
const FILES: [&str; 23] = [
    "fetch/api/headers/headers-basic.any.js",
    "fetch/api/headers/headers-casing.any.js",
    "fetch/api/headers/headers-combine.any.js",
    "fetch/api/headers/headers-errors.any.js",
    "fetch/api/headers/headers-normalize.any.js",
    "fetch/api/headers/headers-record.any.js",
    "fetch/api/headers/headers-structure.any.js",
    "fetch/api/headers/header-values-normalize.any.js",
    "fetch/api/headers/header-setcookie.any.js",
    "fetch/api/request/request-init-001.any.js",
    "fetch/api/request/request-init-002.any.js",
    "fetch/api/request/request-init-003.any.js",
    "fetch/api/request/request-structure.any.js",
    "fetch/api/request/request-headers.any.js",
    "fetch/api/request/request-consume-empty.any.js",
    "fetch/api/request/request-constructor-init-body-override.any.js",
    "fetch/api/request/request-error.any.js",
    "fetch/api/response/response-init-001.any.js",
    "fetch/api/response/response-init-002.any.js",
    "fetch/api/response/response-consume-empty.any.js",
    "fetch/api/response/response-error.any.js",
    "fetch/api/response/response-static-json.any.js",
    "fetch/api/response/response-clone.any.js",
];

fn manifest() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The result of one run: the exit status, stdout, and whether the guard killed it.
struct Run {
    code: Option<i32>,
    stdout: String,
    timed_out: bool,
}

/// Runs `cmd` (stdin null, stdout piped and read by a thread, stderr dropped) under [`LIMIT`],
/// polling every 20 ms; at the limit, or when the poll itself fails, it kills the child through
/// its own `Child` handle and waits. `None` when it cannot start (node not installed).
fn run_guarded(mut cmd: Command) -> Option<Run> {
    cmd.current_dir(manifest())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf: Vec<u8> = Vec::new();
        if let Some(mut r) = stdout {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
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
        if start.elapsed() >= LIMIT {
            timed_out = true;
            let _ = child.kill();
            break child.wait().ok();
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = reader.join().unwrap_or_default();
    Some(Run {
        code: status.and_then(|s| s.code()),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        timed_out,
    })
}

/// "<pass>/<total>" of the `result` lines of a run (status 0 is PASS), with a note when the run
/// did not end well; "-" when it did not start.
fn counts(run: Option<&Run>) -> (usize, usize, String) {
    let Some(run) = run else {
        return (0, 0, "-".to_string());
    };
    let results: Vec<&str> = run
        .stdout
        .lines()
        .filter(|l| l.starts_with("result "))
        .collect();
    let pass = results
        .iter()
        .filter(|l| l.starts_with("result 0 "))
        .count();
    let mut text = format!("{pass}/{}", results.len());
    if run.timed_out {
        text.push_str(" (timed out)");
    } else if run.code != Some(0) {
        text.push_str(&format!(" (exit {:?})", run.code));
    } else if !run.stdout.lines().any(|l| l.starts_with("done 0 ")) {
        text.push_str(" (no done line)");
    }
    (pass, results.len(), text)
}

/// Prints the `result` lines of a run with a status other than 0 (the name and the message of
/// each test that did not pass), each after `who`.
fn print_failed(who: &str, run: Option<&Run>) {
    let Some(run) = run else {
        return;
    };
    for l in run
        .stdout
        .lines()
        .filter(|l| l.starts_with("result ") && !l.starts_with("result 0 "))
    {
        println!("  {who} {l}");
    }
}

#[test]
#[ignore = "info run: needs bash scripts/sync-wpt-fetch.sh"]
fn wpt_fetch_counts() {
    let wpt = manifest().join("../../third_party/wpt-fetch");
    if !wpt.join("resources/testharness.js").is_file() {
        println!(
            "skip: no wpt-fetch checkout ({}; bash scripts/sync-wpt-fetch.sh)",
            wpt.display()
        );
        return;
    }
    let node = std::env::var("EP9_NODE").unwrap_or_else(|_| "node".into());
    let mut sums = [0usize; 4];
    for file in FILES {
        if !wpt.join(file).is_file() {
            println!("skip: {file} is not at the pin");
            continue;
        }
        let mut ep9 = Command::new(env!("CARGO_BIN_EXE_ep9rt"));
        ep9.arg("tests/wpt_fetch/run.js").arg(&wpt).arg(file);
        let mut theirs = Command::new(&node);
        theirs.arg("tests/wpt_fetch/run.js").arg(&wpt).arg(file);
        let ep9_run = run_guarded(ep9);
        let node_run = run_guarded(theirs);
        let (ep9_pass, ep9_total, ep9_text) = counts(ep9_run.as_ref());
        let (node_pass, node_total, node_text) = counts(node_run.as_ref());
        println!("{file} ep9 {ep9_text} node {node_text}");
        print_failed("ep9", ep9_run.as_ref());
        print_failed("node", node_run.as_ref());
        for (sum, n) in sums
            .iter_mut()
            .zip([ep9_pass, ep9_total, node_pass, node_total])
        {
            *sum += n;
        }
    }
    let [ep9_pass, ep9_total, node_pass, node_total] = sums;
    println!("total ep9 {ep9_pass}/{ep9_total} node {node_pass}/{node_total}");
}

//! Research 38 phase U6c, the done line: the 369 cases of WPT's `urlpatterntestdata.json` and
//! the WPT urlpattern files that node v24.22.1 runs, on the global `URLPattern` of `ep9rt` (ep9's
//! RegExp engine as the regex provider).
//!
//! ```text
//! the 369 cases   ep9rt tests/urlpattern/data.js <data> ─► "<i> pass" | "<i> FAIL ..." per case
//!                 (the data: the ada-url checkout, third_party/ada-url/tests/wpt; the same file
//!                 as node's fixture and WPT's). Every case passes; the K7 list names a case that
//!                 may not (it is empty). With node there, node's lines are the same.
//!                 Under --gc-stress: every 37th case (a full run takes about 20 min in debug).
//! the WPT files   ep9rt tests/urlpattern/wpt.js <wpt> <file> with WPT's testharness.js (node's
//!                 worker.js steps) ─► "result <status> <name>" per test, "done ..."
//!                 (the node-test checkout, third_party/node-test/test/fixtures/wpt)
//! ```
//!
//! A missing checkout prints a skip line; `EP9_URL_REQUIRE_ADA=1` (the release leg of the rt
//! job, after its ada-url sync) makes a missing ada-url checkout fail. The rt job has no node-test
//! checkout, so the WPT files run locally only; their 2 small files are e2e copies too
//! (`tests/e2e/web/wpt-urlpattern-*.js`), and their other 2 run the 369 cases.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The cases of `urlpatterntestdata.json` that may fail because of a K7 change of ada's v4.1
/// cycle (`crates/ep9_url/PORT.md`, "The K7 lines"): index and PR. None: node v24.22.1 (ada
/// 4.0.0) and ada v4.1.1 both pass all 369.
const K7: &[(usize, &str)] = &[];

/// The number of cases of the data file at the ada-url pin.
const CASES: usize = 369;

/// The stride of the `--gc-stress` leg.
const GC_STRIDE: usize = 37;

/// The WPT files that node v24.22.1 runs (`test/wpt/test-urlpattern.js`, with the 3
/// `.tentative.` files skipped by `test/wpt/status/urlpattern.json`) and the number of their
/// tests (urlpattern.any.js: the 369 cases and the "Loading data..." promise test).
const WPT_FILES: [(&str, usize); 4] = [
    ("urlpattern-constructor.any.js", 2),
    ("urlpattern-hasregexpgroups.any.js", 1),
    ("urlpattern.any.js", 370),
    ("urlpattern.https.any.js", 370),
];

fn manifest() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn ep9rt() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ep9rt"));
    c.current_dir(manifest());
    c
}

/// The node of the cross-check, if it runs (`EP9_NODE`, else `node`).
fn node() -> Option<Command> {
    let node = std::env::var("EP9_NODE").unwrap_or_else(|_| "node".into());
    let v = Command::new(&node).arg("--version").output().ok()?;
    println!("node {}", String::from_utf8_lossy(&v.stdout).trim());
    let mut c = Command::new(node);
    c.current_dir(manifest());
    Some(c)
}

/// The data file of the ada-url checkout, or `None` (a skip line; a failure with
/// `EP9_URL_REQUIRE_ADA=1`).
fn data_file() -> Option<PathBuf> {
    let p = manifest().join("../../third_party/ada-url/tests/wpt/urlpatterntestdata.json");
    if p.is_file() {
        return Some(p);
    }
    let required = std::env::var("EP9_URL_REQUIRE_ADA").is_ok_and(|v| v == "1");
    assert!(
        !required,
        "EP9_URL_REQUIRE_ADA=1 and {} is missing (bash scripts/sync-ada-url.sh)",
        p.display()
    );
    println!(
        "skip: no ada-url checkout ({}; bash scripts/sync-ada-url.sh)",
        p.display()
    );
    None
}

/// Runs `cmd`; its stdout lines, after a check of the exit status.
fn lines(mut cmd: Command, what: &str) -> Vec<String> {
    let out = cmd.output().unwrap_or_else(|e| panic!("{what}: {e}"));
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "{what}: exit {:?}\n{stdout}\n{stderr}",
        out.status.code()
    );
    stdout.lines().map(str::to_owned).collect()
}

/// Checks the lines of `data.js`: the cases run (every `stride`-th) each pass, but a K7 case,
/// which fails; the last line counts the cases of the file.
fn check_cases(lines: &[String], stride: usize, who: &str) {
    let (last, cases) = lines.split_last().expect("output");
    assert_eq!(last, &format!("cases {CASES}"), "{who}");
    let want = (0..CASES).filter(|i| i % stride == 0).count();
    assert_eq!(cases.len(), want, "{who}: {}", cases.join("\n"));
    let mut bad = Vec::new();
    for (line, i) in cases.iter().zip((0..CASES).step_by(stride)) {
        let k7 = K7.iter().find(|(c, _)| *c == i);
        let ok = match k7 {
            None => *line == format!("{i} pass"),
            Some(_) => line.starts_with(&format!("{i} FAIL ")),
        };
        if !ok {
            bad.push(line.clone());
        }
    }
    assert!(
        bad.is_empty(),
        "{who}: {} cases\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn the_369_cases_of_urlpatterntestdata_pass() {
    let Some(data) = data_file() else { return };
    let mut cmd = ep9rt();
    cmd.arg("tests/urlpattern/data.js").arg(&data);
    let ep9 = lines(cmd, "ep9rt data.js");
    check_cases(&ep9, 1, "ep9rt");
    println!("ep9rt: {CASES} cases, {} pass", CASES - K7.len());
    if let Some(mut node) = node() {
        node.arg("tests/urlpattern/data.js").arg(&data);
        let theirs = lines(node, "node data.js");
        check_cases(&theirs, 1, "node");
    }
}

#[test]
fn every_37th_case_passes_under_gc_stress() {
    let Some(data) = data_file() else { return };
    let mut cmd = ep9rt();
    cmd.arg("--gc-stress")
        .arg("tests/urlpattern/data.js")
        .arg(&data)
        .arg(GC_STRIDE.to_string());
    let ep9 = lines(cmd, "ep9rt --gc-stress data.js");
    check_cases(&ep9, GC_STRIDE, "ep9rt --gc-stress");
}

#[test]
fn the_wpt_urlpattern_files_that_node_runs_pass() {
    let wpt = manifest().join("../../third_party/node-test/test/fixtures/wpt");
    if !wpt.join("urlpattern").is_dir() || !wpt.join("resources/testharness.js").is_file() {
        println!(
            "skip: no node-test checkout ({}; bash scripts/sync-node-test.sh)",
            wpt.display()
        );
        return;
    }
    for (file, tests) in WPT_FILES {
        let mut cmd = ep9rt();
        cmd.arg("tests/urlpattern/wpt.js").arg(&wpt).arg(file);
        let out = lines(cmd, file);
        let failed: Vec<&String> = out
            .iter()
            .filter(|l| l.starts_with("result ") && !l.starts_with("result 0 "))
            .collect();
        assert!(failed.is_empty(), "{file}: {failed:#?}");
        let passed = out.iter().filter(|l| l.starts_with("result 0 ")).count();
        assert_eq!(passed, tests, "{file}");
        assert_eq!(
            out.last().map(String::as_str),
            Some(format!("done 0 {tests} {tests}").as_str()),
            "{file}"
        );
        println!("{file}: {tests} tests pass");
    }
}

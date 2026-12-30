//! The readers of the logs and the JSON files, on sample files that the tests write into a scratch
//! repo (`super::tests::Repo`).

use super::log::{INVALIDATION, INVALIDATION_ROWS, RECURSION_TESTS, list};
use super::tests::{
    FIX_HEAD, INVALIDATION_LIST, Repo, commit_all, input, part, repo, repo_with, run_args, write,
};
use super::*;

const OTHER: &str = "ffffffffffffffffffffffffffffffffffffffff";

fn run_text(label: &str, body: &str, code: i32) -> String {
    format!("m0-exit start: {label}\n{body}m0-exit status: {code}\n")
}

fn ok_lines(names: &[&str]) -> String {
    names.iter().map(|t| format!("test {t} ... ok\n")).collect()
}

/// nesting.log as the CI step writes it.
fn nesting_text(commit: &str, dirty: u32, target: &str) -> String {
    let first = format!(
        "m1-exit source: commit {commit} dirty {dirty} made-by host:test\n\
         m4-exit target: {target}\n\
         running 1 test\ntest depth_tests::m1_x ... ok\n"
    );
    run_text("depth_tests", &first, 0) + &run_text(NESTING_RUN, &ok_lines(&NESTING_TESTS), 0)
}

/// m4-exit.log as scripts/m4-exit-log.sh writes it for an ep9 with a debugger, each test ok.
fn m4_text(commit: &str, target: &str) -> String {
    let rows = list(INVALIDATION_LIST).unwrap();
    let tests = |place: &str| {
        let names: Vec<&str> = rows
            .iter()
            .filter(|r| r.places.contains(&place))
            .map(|r| r.test)
            .collect();
        ok_lines(&names)
    };
    let cdp = "PASS session (21 lines)\nPASS r18-local-write (9 lines)\n\
               PASS r18-interrupt-eval (7 lines)\nPASS attach-running (6 lines)\n";
    let head = format!(
        "m1-exit source: commit {commit} dirty 0 made-by gh-run:1/test262\n\
         m1-exit trees: crates=\nm4-exit target: {target}\n\
         ep9 0.0.0\nfeatures jit,rx1; preset jit\nep9 build: commit {commit} clean\n"
    );
    [
        ("ep9", head),
        ("recursion", ok_lines(&RECURSION_TESTS)),
        ("invalidation ep9_unit", tests("ep9_unit")),
        ("invalidation ep9_cli", tests("ep9_cli")),
        ("invalidation ep9c", tests("ep9c")),
        ("invalidation ci", tests("ci")),
        (
            "invalidation guard",
            "rt-guards self-test: inv_e9_lock_guard ok (16 ep9c mutants)\n".into(),
        ),
        ("cdp T0", cdp.into()),
        ("cdp T1", cdp.into()),
    ]
    .iter()
    .map(|(label, body)| run_text(label, body, 0))
    .collect()
}

/// `<flag> <target>=<file>` for each target, the file from `text`.
fn args(r: &Repo, flag: &str, text: impl Fn(&str) -> String) -> Vec<String> {
    TARGETS
        .iter()
        .flat_map(|t| {
            let p = input(r, &format!("{flag}-{t}"), &text(t));
            [flag.to_string(), format!("{t}={p}")]
        })
        .collect()
}

fn check(c: &Cell, status: Status, words: &[&str]) {
    assert_eq!(c.status, status, "{}", c.evidence);
    for w in words {
        assert!(c.evidence.contains(w), "no {w:?} in {}", c.evidence);
    }
}

/// Part 6 passes with both logs of the 4 targets; one of the two is not enough.
#[test]
fn part6_states() {
    let r = repo("nesting");
    let logs = args(&r, "--log", |t| m4_text(&r.head, t));
    let read = |nesting: &dyn Fn(&str) -> String| {
        let mut all = args(&r, "--nesting", nesting);
        all.extend(logs.clone());
        part(&run_args(&r, &all), "6")
    };
    let good = |t: &str| nesting_text(&r.head, 0, t);
    check(
        &read(&good),
        Status::Pass,
        &["windows-x64, nesting log PASS", "4 of 4 tests ok"],
    );
    let c = part(&run_args(&r, &args(&r, "--nesting", good)), "6");
    check(&c, Status::NotRun, &["no --log linux-x64=<log> input"]);
    let c = part(&run_args(&r, &logs), "6");
    check(&c, Status::NotRun, &["no --nesting linux-x64=<log> input"]);

    // A log that names no target, or another one, is no proof of this target.
    let c = read(&|t| good(t).replace(&format!("m4-exit target: {t}\n"), ""));
    check(&c, Status::Open, &[NO_TARGET]);
    check(
        &read(&|_| good("linux-x64")),
        Status::Open,
        &["it is the log of linux-x64"],
    );
    let failed = format!("test {} ... FAILED", NESTING_TESTS[0]);
    let bad = |t: &str| good(t).replace(&format!("test {} ... ok", NESTING_TESTS[0]), &failed);
    check(&read(&bad), Status::Fail, &["1 of 2 tests ok", "FAILED"]);
    let c = read(&|t| good(t).replace(NESTING_TESTS[1], "other_test"));
    check(&c, Status::NotRun, &["did not run"]);
    let c = read(&|t| good(t).replace("m0-exit status: 0\n", ""));
    check(&c, Status::Fail, &["has no exit status (killed?)"]);
    let c = read(&|t| good(t).replace("status: 0", "status: 101"));
    check(&c, Status::Fail, &["ended with status"]);

    // Codex r1 F6: the test lines of a stale or dirty log are not read.
    for (commit, dirty) in [(OTHER, 0), (&r.head, 2)] {
        let c = read(&|t| {
            nesting_text(commit, dirty, t)
                .replace(&format!("{} ... ok", NESTING_TESTS[0]), "x ... FAILED")
        });
        check(&c, Status::Open, &["its test lines are not read"]);
    }
}

/// The kinds of call: a FAILED test, a part that ended with another status, a part that is not there.
#[test]
fn part6_reads_the_m4_log() {
    let r = repo("kinds");
    let nesting = args(&r, "--nesting", |t| nesting_text(&r.head, 0, t));
    let read = |edit: &dyn Fn(String) -> String| {
        let mut all = args(&r, "--log", |t| edit(m4_text(&r.head, t)));
        all.extend(nesting.clone());
        part(&run_args(&r, &all), "6")
    };
    let line = |end: &str| format!("test {} ... {end}\n", RECURSION_TESTS[1]);
    let c = read(&|s| s.replace(&line("ok"), &line("FAILED")));
    check(&c, Status::Fail, &["3 of 4 tests ok"]);
    let c = read(&|s| s.replace(&line("ok"), ""));
    check(
        &c,
        Status::NotRun,
        &["recursion_100k_of_each_kind_in_t1 did not run"],
    );
    let c = read(&|s| s.replace("start: recursion\n", "start: other\n"));
    check(&c, Status::NotRun, &["no part \"recursion\""]);
    // The tested program must be a clean build of the commit that the log names.
    let c = read(&|s| s.replace(" clean\n", " dirty\n"));
    check(&c, Status::Open, &["the build line of its ep9"]);
    let c = read(&|s| s + "a line behind the last part\n");
    check(&c, Status::Open, &["output outside every cargo run"]);
    // Two logs in one file: the second one failed, and the reader of a part would see the first one.
    let again = run_text("recursion", &line("FAILED"), 101);
    let c = read(&|s| s + &again);
    check(&c, Status::Open, &["it has the part \"recursion\" twice"]);
}

/// A log or a JSON from before a change of the tool that made it is stale.
#[test]
fn an_input_of_an_older_tool() {
    let r = startup_repo("older-tool");
    let mut all = args(&r, "--log", |t| m4_text(&r.head, t));
    for t in startup::HARD {
        let p = input(
            &r,
            &format!("g13-{t}"),
            &g13(&r.head, t, "jit", GATE_HOST, GOOD),
        );
        all.extend(["--g13".to_string(), format!("{t}={p}")]);
    }
    let read = |id: &str| part(&run_args(&r, &all), id);
    check(&read("5a"), Status::Pass, &[]);
    check(&read("1"), Status::Pass, &[]);
    write(&r.root, "tools/cdp/scripts/session.json", "{}\n");
    commit_all(&r.root, "another session");
    let stale = "stale input: not this tree: ";
    check(&read("5a"), Status::Open, &[stale, "tools/cdp"]);
    check(&read("1"), Status::Open, &[stale]);
}

/// Codex r1 F5: a log of an older commit stays fresh after a change of the docs, and is stale after
/// one in `.cargo` or in the CI file. The ids of its target line can stand in for its commit.
#[test]
fn part6_freshness() {
    for (name, path) in [
        ("fresh-cargo", ".cargo/config.toml"),
        ("fresh-ci", ".github/workflows/ci.yml"),
    ] {
        let r = repo_with(name, |root| {
            write(root, ".cargo/config.toml", "a = 1\n");
            write(root, ".github/workflows/ci.yml", "name: a\n");
        });
        let read =
            |text: &dyn Fn(&str) -> String| part(&run_args(&r, &args(&r, "--nesting", text)), "6");
        let own = |t: &str| nesting_text(&r.head, 0, t);
        write(&r.root, "docs/x.md", "doc\n");
        commit_all(&r.root, "docs");
        check(&read(&own), Status::NotRun, &["an ancestor of HEAD"]);
        // A merge commit of CI is in no branch. Its ids of all paths are those of HEAD.
        let id = |p: &str| {
            git(
                &r.root,
                &["rev-parse", "--verify", "--quiet", &format!("HEAD:{p}")],
            )
        };
        let ids = |paths: &[&str]| -> String {
            paths
                .iter()
                .map(|p| format!(" {p}={}", id(p).unwrap_or_default()))
                .collect()
        };
        let merge = |t: &str| {
            nesting_text(OTHER, 0, t).replace(
                &format!("m4-exit target: {t}\n"),
                &format!(
                    "m1-exit trees:{}\nm4-exit target: {t}{}\n",
                    ids(&ENGINE_PATHS),
                    ids(&NESTING_EXTRA_PATHS)
                ),
            )
        };
        let before = merge("linux-x64");
        check(
            &read(&merge),
            Status::NotRun,
            &["its ids of the paths equal HEAD's"],
        );
        write(&r.root, path, "b = 1\n");
        commit_all(&r.root, path);
        let old = |t: &str| before.replace("linux-x64", t);
        for text in [&own as &dyn Fn(&str) -> String, &old] {
            // (NOT-RUN stands for the --log inputs that this test does not give)
            let c = read(text);
            check(&c, Status::NotRun, &[]);
            assert_eq!(
                c.evidence.matches("stale input: ").count(),
                4,
                "{}",
                c.evidence
            );
        }
    }
}

#[test]
fn part5_states() {
    let r = repo("cdp");
    let read = |edit: &dyn Fn(String) -> String| {
        run_args(&r, &args(&r, "--log", |t| edit(m4_text(&r.head, t))))
    };
    let rep = read(&|s| s);
    check(
        &part(&rep, "5a"),
        Status::Pass,
        &["T0 session passes", "T1 attach-running passes"],
    );
    check(
        &part(&rep, "5b"),
        Status::Pass,
        &["T1 r18-interrupt-eval passes", "no switch forces T2"],
    );
    // No debugger: the script writes no part for it.
    let rep = read(&|s| s[..s.find("m0-exit start: cdp T0").unwrap()].to_string());
    check(
        &part(&rep, "5a"),
        Status::Open,
        &["this ep9 has no debugger"],
    );
    let fail = "FAIL r18-local-write: step 4: no reply\n";
    let rep = read(&|s| s.replacen("PASS r18-local-write (9 lines)\n", fail, 1));
    check(&part(&rep, "5a"), Status::Pass, &[]);
    check(
        &part(&rep, "5b"),
        Status::Fail,
        &["T0 FAIL r18-local-write: step 4"],
    );
    let rep = read(&|s| s.replacen("PASS session (21 lines)\n", "", 1));
    check(
        &part(&rep, "5a"),
        Status::NotRun,
        &["T0 session did not run"],
    );
    // The end of the part: another status needs a script that failed; a killed part has no status.
    let end = "PASS attach-running (6 lines)\nm0-exit status: ";
    let rep = read(&|s| s.replacen(&format!("{end}0"), &format!("{end}1"), 1));
    for id in ["5a", "5b"] {
        let c = part(&rep, id);
        check(&c, Status::Fail, &["T0: the part ended with status Ok(1)"]);
    }
    let rep = read(&|s| {
        s.replacen(&format!("{end}0"), &format!("{end}1"), 1)
            .replacen("PASS r18-local-write (9 lines)\n", fail, 1)
    });
    check(&part(&rep, "5a"), Status::Pass, &[]);
    let rep = read(&|s| s.replacen(&format!("{end}0\n"), "PASS attach-running (6 lines)\n", 1));
    let c = part(&rep, "5a");
    check(&c, Status::NotRun, &["T0: the part has no end (killed?)"]);
}

#[test]
fn part8b_states() {
    let rows = list(INVALIDATION_LIST).unwrap();
    assert_eq!(rows.len(), INVALIDATION_ROWS);
    let later = rows
        .iter()
        .filter(|r| r.places.iter().any(|p| p.starts_with("later:")));
    let r = repo("list");
    let read = |edit: &dyn Fn(String) -> String| {
        part(
            &run_args(&r, &args(&r, "--log", |t| edit(m4_text(&r.head, t)))),
            "8b",
        )
    };
    let proved = format!("{} of 37 rows proved", 37 - later.count());
    check(
        &read(&|s| s),
        Status::Open,
        &[&proved, "wait for another lane: F3 (C2-b)"],
    );
    let c = read(&|s| s.replace("test inv_x2_bit_flips ... ok\n", ""));
    check(&c, Status::Open, &["no test yet: X2 in ep9_unit"]);
    let c = read(&|s| s.replace("inv_x2_bit_flips ... ok", "inv_x2_bit_flips ... FAILED"));
    check(&c, Status::Fail, &["FAILED: X2 in ep9_unit"]);
    let c = read(&|s| s.replace("inv_e9_lock_guard ok", "inv_e9_lock_guard FAIL"));
    check(&c, Status::Fail, &["FAILED: E9 in guard"]);
    let guard = "ep9c mutants)\nm0-exit status: ";
    let c = read(&|s| s.replace(&format!("{guard}0"), &format!("{guard}1")));
    check(
        &c,
        Status::Fail,
        &["did not end with status 0: invalidation guard"],
    );

    // With no row that waits, the list passes. A shorter list is another list.
    let whole: String = INVALIDATION_LIST
        .lines()
        .map(|l| match l.find("later:") {
            Some(i) if !l.starts_with('#') => format!("{}ep9_unit\n", &l[..i]),
            _ => format!("{l}\n"),
        })
        .collect();
    let short: String = whole
        .lines()
        .filter(|l| !l.starts_with("X9"))
        .map(|l| format!("{l}\n"))
        .collect();
    for (name, text, status, word) in [
        ("whole", &whole, Status::Pass, "37 of 37 rows proved"),
        ("short", &short, Status::Open, "has 36 rows, not 37"),
    ] {
        let r = repo_with(name, |root| write(root, INVALIDATION, text));
        let more = ok_lines(&["inv_f3_sessions", "inv_f4_lazy_equal", "inv_d1_snapshot"]);
        let start = "m0-exit start: invalidation ep9_unit\n";
        let log = |t: &str| m4_text(&r.head, t).replace(start, &format!("{start}{more}"));
        let c = part(&run_args(&r, &args(&r, "--log", log)), "8b");
        check(&c, status, &[word]);
    }
}

// ---- parts 1, 2b, 8a -----------------------------------------------------------------------------------

const SET: &str = "ep9-e-0 pinned node:24.22.1\n\
                   typescript-js-1-call pinned npm:a@1,sha512-x\n\
                   tsc/small-project pinned npm:b@1,sha512-y\n";
const M5: &str = "id = \"m5\"\ncpu = \"A chip\"\ngate_host = true\n";

/// 20 times around `ms`, all within 1%.
fn times(ms: f64) -> String {
    let all: Vec<String> = (0..20)
        .map(|i| format!("{:.4}", ms * (1.0 + f64::from(i % 5) / 500.0)))
        .collect();
    format!("[{}]", all.join(","))
}

/// A JSON of g13.mjs with all 3 rows: `a` and `b` are the milliseconds of the gate pair.
fn g13(commit: &str, target: &str, build: &str, host: &str, rows: [(f64, f64); 3]) -> String {
    let [(e, n), (source, unit), (cold, warm)] = rows.map(|(a, b)| (times(a), times(b)));
    let one = times(1.0);
    format!(
        "{{\"tool\":\"tools/bench/startup/g13.mjs\",\"form\":1,\"target\":\"{target}\",\
         \"commit\":\"{commit}\",\"dirty\":false,\"tree\":{{}},\"forks\":null,\
         \"engine\":\"commit {commit} clean\",\"build\":\"features rx1; preset {build}\",\
         \"node\":\"v24.22.1\",\"host\":{host},\"rounds\":20,\"rows\":[\
         {{\"id\":\"ep9-e-0\",\"source\":\"node:24.22.1\",\"state\":\"read\",\"why\":[],\
         \"times\":{{\"node\":{n},\"ep9\":{e}}},\"cold\":{{\"node\":{n},\"ep9\":{e}}}}},\
         {{\"id\":\"typescript-js-1-call\",\"source\":\"npm:a@1,sha512-x\",\"state\":\"read\",\"why\":[],\
         \"times\":{{\"source\":{source},\"unit\":{unit},\"node\":{one},\"node-cached\":{one}}}}},\
         {{\"id\":\"tsc/small-project\",\"source\":\"npm:b@1,sha512-y\",\"state\":\"read\",\"why\":[],\
         \"times\":{{\"cold\":{cold},\"warm\":{warm},\"cold-v\":{one},\"warm-v\":{one},\"node-v\":{one}}}}}]}}"
    )
}

const GATE_HOST: &str = "{\"id\":\"m5\",\"gate_host\":true,\"cpu\":\"A chip\",\
     \"load_before\":{\"pass\":true},\"load_after\":{\"pass\":true}}";
const CI_HOST: &str = "{\"id\":null,\"gate_host\":false,\"cpu\":\"A server chip\"}";
const GOOD: [(f64, f64); 3] = [(2.0, 10.0), (60.0, 10.0), (20.0, 10.0)];

fn startup_repo(name: &str) -> Repo {
    repo_with(name, |root| {
        write(root, STARTUP_SET, SET);
        write(root, "tools/bench/hosts/m5.toml", M5);
    })
}

/// The report with a JSON for each hard target and build, after `edit`.
fn startup(r: &Repo, edit: impl Fn(&str, &str) -> String) -> Report {
    let mut a = Vec::new();
    for t in startup::HARD {
        for b in ["jit", "jitless"] {
            let p = input(r, &format!("g13-{t}-{b}"), &edit(t, b));
            a.extend(["--g13".to_string(), format!("{t}={p}")]);
        }
    }
    run_args(r, &a)
}

#[test]
fn startup_lines() {
    let r = startup_repo("startup");
    let with = |host: &'static str, rows| {
        let head = r.head.clone();
        startup(&r, move |t, b| g13(&head, t, b, host, rows))
    };
    let rep = with(GATE_HOST, GOOD);
    check(
        &part(&rep, "1"),
        Status::Pass,
        &[
            "ep9 / node = 0.200 best of 20",
            "<= 1.0: met",
            "with an empty file cache",
        ],
    );
    check(
        &part(&rep, "8a"),
        Status::Pass,
        &["source / unit = 6.000", ">= 2.0: met"],
    );
    check(
        &part(&rep, "2b"),
        Status::Pass,
        &["cold / warm = 2.000", "`tsc -v`: cold-v / warm-v = 1.00"],
    );
    // Under the line on a gate host: FAIL.
    let rep = with(GATE_HOST, [(11.0, 10.0), (19.0, 10.0), (10.8, 10.0)]);
    for (id, word) in [
        ("1", "<= 1.0: NOT MET"),
        ("8a", ">= 2.0: NOT MET"),
        ("2b", "1.080"),
    ] {
        check(&part(&rep, id), Status::Fail, &[word]);
    }
    // A CI machine: the number is there, the state is OPEN, whether the line is met or not.
    let rep = with(CI_HOST, GOOD);
    for id in ["1", "2b", "8a"] {
        check(
            &part(&rep, id),
            Status::Open,
            &["provisional: the machine is no gate host", ": met"],
        );
    }
    let rep = with(CI_HOST, [(2.0, 10.0), (60.0, 10.0), (10.8, 10.0)]);
    check(&part(&rep, "2b"), Status::Open, &["provisional", "NOT MET"]);
}

/// What makes a number no gate number, and an input no data.
#[test]
fn startup_inputs() {
    let r = startup_repo("startup-inputs");
    let read = |id: &str, from: &str, to: &str| {
        let rep = startup(&r, |t, b| {
            let text = g13(&r.head, t, b, GATE_HOST, GOOD);
            let new = text.replace(from, to);
            assert_ne!(new, text, "{from}");
            new
        });
        part(&rep, id)
    };
    let node = times(10.0);
    let huge = format!("[{}1e999]", "1e999,".repeat(19));
    for (from, to, word) in [
        ("\"id\":\"m5\"", "\"id\":\"m6\"", "provisional: "),
        (
            "\"id\":\"m5\"",
            "\"id\":\"../m5\"",
            "provisional: the host id",
        ),
        (
            "\"cpu\":\"A chip\"",
            "\"cpu\":\"B chip\"",
            "is no gate host with this processor",
        ),
        (
            "\"load_after\":{\"pass\":true}",
            "\"load_after\":{\"pass\":false}",
            "the load guard did not pass (load_after)",
        ),
        (r.head.as_str(), OTHER, "stale input"),
        (" clean\"", " dirty\"", "the build line of its ep9"),
        ("\"dirty\":false", "\"dirty\":true", "uncommitted changes"),
        ("v24.22.1", "v24.0.0", "the pin is node:24.22.1"),
        (
            "\"source\":\"node:24.22.1\"",
            "\"source\":\"node:24\"",
            "its pins are not those",
        ),
        ("\"form\":1", "\"form\":2", "in form 1"),
        ("\"target\":\"", "\"target\":\"x", "it is a read of"),
        (&node, "[1.0,2.0]", "class W needs 20 pairs"),
        (&node, "[]", "class W needs 20 pairs"),
        (&node, &huge, "no times of the case `node`"),
        (
            "\"cold\":{\"node\"",
            "\"other\":{\"node\"",
            "no rounds with an empty file cache",
        ),
    ] {
        check(&read("1", from, to), Status::Open, &[word]);
    }
    // One round of 20 that takes 10 times as long changes no best; 8 of 20 make the read void.
    let uneven = |n: usize| {
        let all: Vec<String> = (0..20)
            .map(|i| {
                if i < n {
                    "100.0".into()
                } else {
                    format!("10.{i:02}")
                }
            })
            .collect();
        format!("[{}]", all.join(","))
    };
    check(&read("1", &node, &uneven(1)), Status::Pass, &["met"]);
    check(
        &read("1", &node, &uneven(8)),
        Status::Open,
        &["void: the machine was not quiet"],
    );

    // Rows with no times, and targets with no JSON.
    let row = "\"id\":\"tsc/small-project\",\"source\":\"npm:b@1,sha512-y\",\"state\":\"read\",\"why\":[]";
    let c = read(
        "2b",
        row,
        &row.replace("read\",\"why\":[]", "not built\",\"why\":[\"no switch\"]"),
    );
    check(&c, Status::Open, &["not built: no switch"]);
    let c = read(
        "2b",
        row,
        &row.replace("read\",\"why\":[]", "fails\",\"why\":[\"status 2\"]"),
    );
    check(&c, Status::Fail, &["fails: status 2"]);
    let c = part(&run_args(&r, &[]), "8a");
    check(
        &c,
        Status::NotRun,
        &["no --g13 linux-x64=<json> (jitless build) input"],
    );
    assert!(!c.evidence.contains("windows"), "{}", c.evidence);

    // A tracked target stands beside the gate and does not decide it. A wrong result decides.
    let arm = |rows, edit: &dyn Fn(String) -> String| {
        let p = input(
            &r,
            "arm",
            &edit(g13(&r.head, "linux-arm64", "jit", CI_HOST, rows)),
        );
        let mut a = vec!["--g13".to_string(), format!("linux-arm64={p}")];
        for t in startup::HARD {
            let p = input(
                &r,
                &format!("hard-{t}"),
                &g13(&r.head, t, "jit", GATE_HOST, GOOD),
            );
            a.extend(["--g13".to_string(), format!("{t}={p}")]);
        }
        part(&run_args(&r, &a), "1")
    };
    let slow = [(20.0, 10.0), (1.0, 1.0), (1.0, 1.0)];
    check(
        &arm(slow, &|s| s),
        Status::Pass,
        &["linux-arm64, jit N/A: tracked, no gate", "NOT MET"],
    );
    let fails = |s: String| {
        s.replacen(
            "\"state\":\"read\",\"why\":[]",
            "\"state\":\"fails\",\"why\":[\"status 1\"]",
            1,
        )
    };
    check(&arm(slow, &fails), Status::Fail, &["linux-arm64, jit FAIL"]);
}

/// A row that is TBD or not there is OPEN, and so is a set with a change that is not committed.
#[test]
fn startup_rows_with_no_pin() {
    let r = repo_with("startup-set", |root| {
        write(
            root,
            STARTUP_SET,
            "ep9-e-0 pinned node:24.22.1\ntypescript-js-1-call TBD -\n",
        );
    });
    let rep = run_args(&r, &[]);
    check(
        &part(&rep, "8a"),
        Status::Open,
        &["is TBD: no pinned input yet"],
    );
    check(
        &part(&rep, "2b"),
        Status::Open,
        &["has no row `tsc/small-project`"],
    );
    write(&r.root, STARTUP_SET, "changed\n");
    check(
        &part(&run_args(&r, &[]), "8a"),
        Status::Open,
        &["work-tree change"],
    );
}

// ---- parts 3a, 3b ---------------------------------------------------------------------------------------

/// The pins of research 33, as a run of the report holds them.
const PRETTIER: &str = "\"package\":\"prettier@3.10.2\",\
    \"integrity\":\"sha512-VQGIFOC0JNYLvfT57+Tre9wvgpc1Njx0JcnTDwRD6IFQGPTfPMghvi2A7gSwa/I0emKTK4KpBIN4mWYHyCDNDQ==\",\
    \"input\":\"sha256 6b41f369a9f24efdd78e477f6ea75eae956573f46650f263f322d9b5a08050a6\"";
const TSC_INTEGRITY: &str = "sha512-y2TvuxSZPDyQakkFRPZHKFm+KKVqIisdg9/CZwm9ftvKXLP8NRWj38/ODjNbr43SsoXqNuAisEf1GdCxqWcdBw==";

/// The example of tools/m4-tools/README.md with its placeholders filled in, for `target`.
fn tools_report(commit: &str, target: &str) -> String {
    let readme = include_str!("../../../m4-tools/README.md").replace("\r\n", "\n");
    let from = readme.find("```json\n").unwrap() + "```json\n".len();
    let text = &readme[from..from + readme[from..].find("```").unwrap()];
    let short = "\"package\": \"prettier@3.10.2\", \"input\": \"sha256 6b41f369...\"";
    assert!(text.contains(short) && text.contains("<40 hex digits>"));
    let rest = "\"shim\":false,\"status\":0,\"node_status\":0,\"same_stdout\":true,\"files\":100,\
                \"same\":100,\"differ\":[],\"missing\":[],\"extra\":[]";
    text.replace("<40 hex digits>", commit)
        .replace("\"linux-x64\"", &format!("\"{target}\""))
        .replace("sha512-...", TSC_INTEGRITY)
        .replace(short, &format!("{PRETTIER},{rest}"))
}

#[test]
fn part3_states() {
    let r = repo("tools");
    let read = |from: &str, to: &str| {
        run_args(
            &r,
            &args(&r, "--tools", |t| {
                let text = tools_report(&r.head, t);
                assert!(from.is_empty() || text.contains(from), "{from}");
                text.replacen(from, to, usize::from(!from.is_empty()))
            }),
        )
    };
    let rep = read("", "");
    check(
        &part(&rep, "3a"),
        Status::Pass,
        &[
            "windows-x64 PASS",
            "T0 PASS: 376 of 376 files equal to node",
        ],
    );
    check(
        &part(&rep, "3b"),
        Status::Pass,
        &["T0 PASS: 100 of 100 files equal to node"],
    );
    for (from, to, status, word) in [
        (
            "\"shim\": false",
            "\"shim\": true",
            Status::Open,
            "a shim stood in",
        ),
        (
            "typescript@6.0.3",
            "typescript@5.9.3",
            Status::Open,
            "the pin is typescript@6.0.3",
        ),
        (
            "\"files\": 376",
            "\"files\": 37",
            Status::Open,
            "node wrote Some(37) files",
        ),
        (
            "\"status\": 0",
            "\"status\": 70",
            Status::Fail,
            "ep9 ended with status Some(70)",
        ),
        (
            "\"same\": 376",
            "\"same\": 375",
            Status::Fail,
            "375 of 376 files",
        ),
        (
            "\"differ\": []",
            "\"differ\": [\"dist/a.js\"]",
            Status::Fail,
            "differ: dist/a.js",
        ),
        (
            "\"same_stdout\": true",
            "\"same_stdout\": false",
            Status::Fail,
            "another stdout",
        ),
        (
            "\"mode\": \"T0\"",
            "\"mode\": \"T1\"",
            Status::NotRun,
            "no tsc run in T0",
        ),
    ] {
        let rep = read(from, to);
        check(&part(&rep, "3a"), status, &[word]);
        check(&part(&rep, "3b"), Status::Pass, &[]);
    }
    for (from, to, word) in [
        ("\"form\": 1", "\"form\": 2", "not a report of"),
        ("v24.22.1", "v26.0.0", "not v24.22.1"),
        (" clean\"", " dirty\"", "the build line of its ep9"),
        (r.head.as_str(), FIX_HEAD, "stale input"),
        ("\"runs\"", "\"other\"", "no list of runs"),
    ] {
        check(&part(&read(from, to), "3b"), Status::Open, &[word]);
    }
    let one = args(&r, "--tools", |_| tools_report(&r.head, "linux-x64"));
    check(
        &part(&run_args(&r, &one), "3a"),
        Status::Open,
        &["it is the report of Some(\"linux-x64\")"],
    );
}

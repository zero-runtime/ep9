//! Parts 5a, 5b, 6 and 8b: the M4 exit log of each target (`scripts/m4-exit-log.sh`; CI writes it in
//! the job test262), and the nesting log of part 6.

use super::*;

pub(super) const LOG_HOW: &str = "the m4-exit.log of the CI artifact m0-exit-inputs-<target> (the test262 job, step \"M4 exit log\"; `bash scripts/m4-exit-log.sh <target> <log>`)";
/// The line of a log that names its CI target. Tree ids of more paths can stand behind the name.
const TARGET_LINE: &str = "m4-exit target: ";
/// The build line of `ep9 --version`: `commit <40 hex> clean`.
const BUILD_LINE: &str = "ep9 build: ";
/// The two tests of tests/recursion.rs and the two of cli.rs in the part "recursion".
pub(super) const RECURSION_TESTS: [&str; 4] = [
    "recursion_100k_of_each_kind",
    "recursion_100k_of_each_kind_in_t1",
    NESTING_TESTS[0],
    NESTING_TESTS[1],
];
/// The tiers that a program can run in today; T2 has no switch yet.
const TIERS: [&str; 2] = ["T0", "T1"];
/// The rows of the invalidation list (a1-design.md section 6). A list with fewer rows would make
/// "100%" easy.
pub(super) const INVALIDATION_ROWS: usize = 37;
pub(super) const INVALIDATION: &str = "expectations/a1-invalidation.txt";

// ---- a log -----------------------------------------------------------------------------------------

/// The target that a log names, and its source with the ids of the target line.
fn log_source(log: &str) -> Result<(Option<String>, LogSource), String> {
    let mut src = LogSource::of_log(log)?;
    let mut target: Option<String> = None;
    for l in log
        .lines()
        .filter_map(|l| l.trim().strip_prefix(TARGET_LINE))
    {
        let mut words = l.split_whitespace();
        let name = words.next().unwrap_or("").to_string();
        if target.as_ref().is_some_and(|t| *t != name) {
            return Err("two target lines that differ".into());
        }
        target = Some(name);
        for w in words {
            let (p, id) = w
                .split_once('=')
                .ok_or_else(|| format!("a target line in another form: {l:?}"))?;
            if !id.is_empty() {
                src.trees.insert(p.into(), id.into());
            }
        }
    }
    Ok((target, src))
}

/// The provenance of a log that was given for target `t`. Err is the OPEN reason: the log is not the
/// data of this tree and target, and its test lines are not read.
fn log_of(c: &Ctx, t: &str, log: &str, paths: &[&str]) -> Result<String, String> {
    let (target, src) = log_source(log).map_err(|e| format!("stale input: {e}"))?;
    match target.as_deref() {
        Some(x) if x == t => {}
        Some(x) => return Err(format!("it is the log of {x}")),
        None => return Err(NO_TARGET.into()),
    }
    log_fresh(&c.root, &src, paths)
        .map_err(|e| format!("stale input: {e}; its test lines are not read"))
}

/// The M4 exit log of `t` with its runs, or the cell that says why there is none.
fn m4_log<'c>(c: &'c Ctx, t: &str) -> Result<(String, Vec<Invocation<'c>>), Cell> {
    let Some((path, log)) = c.logs.get(t) else {
        return Err(not_given(
            &format!("--log {t}=<log>"),
            &LOG_HOW.replace("<target>", t),
        ));
    };
    let open = |e: String| cell(Status::Open, format!("{}: {e}", path.display()));
    let src = log_of(c, t, log, &input_paths()).map_err(open)?;
    // The tested program must be a clean build of the commit that the log names.
    let commit = LogSource::of_log(log).ok().and_then(|s| s.commit);
    let want = format!("commit {} clean", commit.as_deref().unwrap_or(""));
    let build = log.lines().find_map(|l| l.trim().strip_prefix(BUILD_LINE));
    if build != Some(want.as_str()) {
        return Err(open(format!(
            "the build line of its ep9 is {build:?}, not {want:?}"
        )));
    }
    let (runs, problems) = invocations(log);
    if let Some(p) = problems.first() {
        return Err(open(p.clone()));
    }
    // (two logs in one file: a reader of a part would see only the first of the two)
    let twice = |r: &&Invocation| runs.iter().filter(|x| x.label == r.label).count() > 1;
    if let Some(r) = runs.iter().find(twice) {
        return Err(open(format!("it has the part \"{}\" twice", r.label)));
    }
    Ok((format!("{}: {src}", path.display()), runs))
}

fn run_of<'r, 'c>(runs: &'r [Invocation<'c>], label: &str) -> Option<&'r Invocation<'c>> {
    runs.iter().find(|r| r.label == label)
}

/// How test `name` ended in a cargo run: Some(true) ok, Some(false) FAILED, None: no line.
fn test_in(run: &Invocation, name: &str) -> Option<bool> {
    let line = |end: &str| {
        let line = format!("test {name} ... {end}");
        run.body.iter().any(|l| *l == line)
    };
    if line("FAILED") {
        Some(false)
    } else {
        line("ok").then_some(true)
    }
}

/// Reads the M4 exit log of each target with `one`.
fn each_log(c: &Ctx, one: impl Fn(&[Invocation]) -> Cell) -> Vec<(String, Cell)> {
    TARGETS
        .iter()
        .map(|&t| {
            let got = match m4_log(c, t) {
                Err(e) => e,
                Ok((src, runs)) => {
                    let got = one(&runs);
                    cell(got.status, format!("{} ({src})", got.evidence))
                }
            };
            (t.to_string(), got)
        })
        .collect()
}

// ---- part 6: recursion -------------------------------------------------------------------------------

pub(super) fn recursion(c: &Ctx, _p: &Part) -> Cell {
    let mut cells: Vec<(String, Cell)> = TARGETS
        .iter()
        .map(|&t| {
            let one = match c.nesting.get(t) {
                None => not_given(
                    &format!("--nesting {t}=<log>"),
                    &NESTING_HOW.replace("<target>", t),
                ),
                Some((path, log)) => {
                    let (name, got) = (path.display(), log_of(c, t, log, &nesting_paths()));
                    match got {
                        Err(e) => cell(Status::Open, format!("{name}: {e}")),
                        Ok(src) => nesting(&name.to_string(), log, &src),
                    }
                }
            };
            (format!("{t}, nesting log"), one)
        })
        .collect();
    let kinds = each_log(c, |runs| tests_ok(runs, "recursion", &RECURSION_TESTS));
    cells.extend(
        kinds
            .into_iter()
            .map(|(t, x)| (format!("{t}, each kind of call"), x)),
    );
    join(cells)
}

/// The tests `names` are ok in the run `label`, and the run ended with status 0.
fn tests_ok(runs: &[Invocation], label: &str, names: &[&str]) -> Cell {
    let Some(run) = run_of(runs, label) else {
        return cell(Status::NotRun, format!("the log has no part \"{label}\""));
    };
    let mut status = Status::Pass;
    let mut why = Vec::new();
    for t in names {
        let (st, word) = match test_in(run, t) {
            Some(true) => continue,
            Some(false) => (Status::Fail, "FAILED"),
            None => (Status::NotRun, "did not run"),
        };
        status = status.max(st);
        why.push(format!("{t} {word}"));
    }
    match &run.exit {
        Some(Ok(0)) => {}
        // (a part that was killed has no status line)
        None => {
            status = status.max(Status::NotRun);
            why.push("the part has no end (killed?)".into());
        }
        Some(code) => {
            status = Status::Fail;
            why.push(format!("the part ended with status {code:?}"));
        }
    }
    let ok = names
        .iter()
        .filter(|t| test_in(run, t) == Some(true))
        .count();
    cell(
        status,
        format!("{ok} of {} tests ok{}", names.len(), because(&why)),
    )
}

/// The nesting log: the 2 tests ok in the run [`NESTING_RUN`], and the form of the whole log.
fn nesting(name: &str, log: &str, src: &str) -> Cell {
    let (runs, _) = invocations(log);
    let mut got = tests_ok(&runs, NESTING_RUN, &NESTING_TESTS);
    let mut why = Vec::new();
    if let Some(l) = cargo_failure(log) {
        why.push(format!("a cargo failure: {l:?}"));
    }
    if let Err(e) = invocation_check(log, 1) {
        why.push(e);
    }
    if !why.is_empty() {
        got.status = Status::Fail;
    }
    cell(
        got.status,
        format!("{name}: {} (source: {src}){}", got.evidence, because(&why)),
    )
}

// ---- part 5: the debugger ----------------------------------------------------------------------------

pub(super) fn cdp_session(c: &Ctx, _p: &Part) -> Cell {
    join(each_log(c, |runs| {
        scripts_ok(runs, &["session", "attach-running"])
    }))
}

pub(super) fn cdp_probes(c: &Ctx, _p: &Part) -> Cell {
    let mut got = join(each_log(c, |runs| {
        scripts_ok(runs, &["r18-local-write", "r18-interrupt-eval"])
    }));
    got.evidence += ". The tiers are T0 and T1: no switch forces T2 yet";
    got
}

/// Each script of tools/cdp passed in each tier: the harness prints `PASS <name> (<n> lines)`, or
/// `FAIL <name>: <why>`. A part that ended with another status than 0 needs a `FAIL` line that says
/// why, also one of a script that this part of the exit does not name.
fn scripts_ok(runs: &[Invocation], scripts: &[&str]) -> Cell {
    let mut status = Status::Pass;
    let mut said = Vec::new();
    for tier in TIERS {
        let Some(run) = run_of(runs, &format!("cdp {tier}")) else {
            status = status.max(Status::Open);
            said.push(format!("no part \"cdp {tier}\": this ep9 has no debugger"));
            continue;
        };
        for s in scripts {
            let line = |head: String| run.body.iter().find(|l| l.starts_with(&head));
            if let Some(l) = line(format!("FAIL {s}: ")) {
                status = Status::Fail;
                said.push(format!("{tier} {l}"));
            } else if line(format!("PASS {s} (")).is_some() {
                said.push(format!("{tier} {s} passes"));
            } else {
                status = status.max(Status::NotRun);
                said.push(format!("{tier} {s} did not run"));
            }
        }
        match &run.exit {
            Some(Ok(0)) => {}
            None => {
                status = status.max(Status::NotRun);
                said.push(format!("{tier}: the part has no end (killed?)"));
            }
            Some(_) if run.body.iter().any(|l| l.starts_with("FAIL ")) => {}
            Some(code) => {
                status = Status::Fail;
                said.push(format!("{tier}: the part ended with status {code:?}"));
            }
        }
    }
    cell(status, said.join(", "))
}

// ---- part 8b: the invalidation list --------------------------------------------------------------------

/// A row of the list: its id, its test, and where the test runs.
pub(super) struct Row<'t> {
    pub(super) id: &'t str,
    pub(super) test: &'t str,
    pub(super) places: Vec<&'t str>,
}

pub(super) fn list(text: &str) -> Result<Vec<Row<'_>>, String> {
    let mut rows: Vec<Row> = Vec::new();
    for l in text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
    {
        let [id, _, _, _, test, places] = l.split(" | ").collect::<Vec<_>>()[..] else {
            return Err(format!("a row in another form: {l:?}"));
        };
        if rows.iter().any(|r| r.id == id) {
            return Err(format!("two rows {id}"));
        }
        let places: Vec<&str> = places.split_whitespace().collect();
        if places.is_empty() {
            return Err(format!("the row {id} names no place"));
        }
        rows.push(Row { id, test, places });
    }
    Ok(rows)
}

pub(super) fn invalidation(c: &Ctx, _p: &Part) -> Cell {
    let text = match tree_file(c, INVALIDATION) {
        Ok(t) => t,
        Err(e) => return cell(Status::Open, format!("{INVALIDATION}: {e}")),
    };
    let rows = match list(&text) {
        Ok(r) if r.len() == INVALIDATION_ROWS => r,
        Ok(r) => {
            let n = r.len();
            return cell(
                Status::Open,
                format!("{INVALIDATION} has {n} rows, not {INVALIDATION_ROWS}"),
            );
        }
        Err(e) => return cell(Status::Open, format!("{INVALIDATION}: {e}")),
    };
    join(each_log(c, |runs| rows_ok(runs, &rows)))
}

/// Each row: its test is ok in each place that the row names.
fn rows_ok(runs: &[Invocation], rows: &[Row]) -> Cell {
    let (mut proved, mut later, mut missing, mut failed) = (0, Vec::new(), Vec::new(), Vec::new());
    for r in rows {
        let mut whole = true;
        for &place in &r.places {
            if let Some(lane) = place.strip_prefix("later:") {
                later.push(format!("{} ({lane})", r.id));
                whole = false;
                continue;
            }
            let run = run_of(runs, &format!("invalidation {place}"));
            let ok = match (run, place) {
                // (rt-guards.mjs prints its own line for the test of the lock guard)
                (Some(run), "guard") => {
                    let head = format!("rt-guards self-test: {} ", r.test);
                    let line = run.body.iter().find_map(|l| l.strip_prefix(&head));
                    line.map(|l| l.starts_with("ok "))
                }
                (Some(run), _) => test_in(run, r.test),
                (None, _) => None,
            };
            match ok {
                Some(true) => continue,
                Some(false) => failed.push(format!("{} in {place}", r.id)),
                None => missing.push(format!("{} in {place}", r.id)),
            }
            whole = false;
        }
        proved += usize::from(whole);
    }
    let ended = |r: &&Invocation| r.label.starts_with("invalidation ") && !r.ok();
    let broken: Vec<&str> = runs.iter().filter(ended).map(|r| r.label).collect();
    let mut why = Vec::new();
    for (what, ids) in [
        ("FAILED", &failed),
        ("no test yet", &missing),
        ("wait for another lane", &later),
    ] {
        if !ids.is_empty() {
            why.push(format!("{what}: {}", ids.join(", ")));
        }
    }
    if !broken.is_empty() {
        why.push(format!(
            "a part did not end with status 0: {}",
            broken.join(", ")
        ));
    }
    let status = if !failed.is_empty() || !broken.is_empty() {
        Status::Fail
    } else if proved < rows.len() {
        Status::Open
    } else {
        Status::Pass
    };
    cell(
        status,
        format!("{proved} of {} rows proved{}", rows.len(), because(&why)),
    )
}

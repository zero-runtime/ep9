//! `cargo xtask m3-exit` (M3 exit check, docs/plan/09-milestones.md section 2.2, M3 exit 1-6;
//! M3-EXIT, lane L7a): the table of the 6 M3 exit items, PASS, FAIL, OPEN or NOT-RUN per item,
//! with one column per tier-1 target (the 4 targets of `m2_exit::TRIPLE_PLATFORMS`).
//!
//! ```text
//! cargo xtask m3-exit --out m3-exit.md [--root <dir>]
//!     [--exec <json>]...       ep9-test262 exec --json, one per target (the "target" field)  items 1, 2, 6
//!     [--index <json>]         ep9-test262 index --out (the feature tags)                    item 2
//!     [--sm-intl402 <P/T@sha>] the SpiderMonkey intl402 file rate on a test262 commit        item 2
//!     [--m2-exit <md>]...      an m2-exit report, one per target (its "Host column")         item 3
//!     [--exec-gc <json>]...    ep9-test262 exec --gc-stress ... --json: per target one whole
//!                              run, or every shard of one --gc-shard split                  item 4
//!     [--gc-form <row>]        the decisions-log row that sets the item 4 form              item 4
//!     [--fuzz <json>]...       one ep9-fuzz/v1 record per counted campaign                  item 5
//! ```
//!
//! The task reads its inputs; it runs no test suite. A missing input gives NOT-RUN, and the
//! report prints one line per missing input with the command that makes it. A part that the
//! tool cannot read yet (no producer, or a form that no decisions-log row sets) is OPEN with the
//! reason: the tool never makes a PASS from no data. The tree root is `--root`, or the git top
//! dir of the current dir (`exit::default_root`).
//!
//! | Item | Cell (per target) |
//! |---|---|
//! | 1 | the exec JSON of the target, by the G1 file rule (02-architecture.md G1: a file passes when its result is a pass; a skipped file fails; every file of this tree's test262 checkout is in the total): passed / total >= 97.5%. The G1 reading ([`G1_READING`], OL M6-ORCH-2267; DL row pending): staging and N3 files stay in the total with their real result. The report also prints, as information only, the strict reading in which every staging file and every file with an N3 feature tag (with `--index`) counts as a failure |
//! | 2 | intl402: the `test/intl402/` file rate of the exec JSON >= the SpiderMonkey rate of `--sm-intl402`, and that rate is of the test262 pin (`third_party/test262.commit`; 09:119 "on the same test262 commit"; else OPEN) and of the same files (its total = the `test/intl402/` file count of the checkout; else OPEN). Temporal: the files with the feature tag `Temporal` (`--index`) pass >= 97% |
//! | 3 | the m2-exit report of the target: its tree is HEAD, or an ancestor with no change in [`M2_REPORT_PATHS`] since (the 15 paths of DL M2X-TICKET); its table has the 11 rows 1-10 and D11 once each, every cell PASS, N/A or a `MARGINAL (no gate host): AGREE above` label ([`M2_HOLD_CELLS`]), and its result line says that the M2 exit holds on the host. A FAIL or FAIL-SIDE cell is FAIL; anything else is OPEN |
//! | 4 | the GC-stress JSONs of the target (one whole run, or the shards of one split, `exit::gc_shards`): `gc_stress` >= 1, `timeout_ms` <= 60000, `feedback_threshold` 0, S1 on (`"generational": true`), 0 infra, the skipped tests = the committed skip list, 0 new failures against the committed exec file of the target without the skip list (`exit::t262::recheck`); each JSON fresh as item 1 and of the exec shape; the 2 expectation files as in HEAD. The form: 09:121 says "nightly"; no input proves that a JSON came from a scheduled run, so it holds only when `--gc-form` names a row of docs/decisions-log.md that is in the code list [`GC_FORM_ROWS`] (empty now: OPEN) |
//! | 5 | repo-wide (the same cell in every column): Fuzzilli >= 2,000 counted CPU-h, 0 open unique crashes, by the m2-exit record rules (`m2_exit::fuzzilli_cell`: each campaign once, K6, fresh) |
//! | 6 | the exec JSON of the target: each of the 11 lone-surrogate eval files of [`LONE_SURROGATE_EVAL`] (the H05 P4 baseline) is in the checkout and passes (09:123 "\[T262\]") |
//!
//! **Inputs of items 1, 2 and 6** (as the m2-exit item 5 reader): a full run (no `run_paths`),
//! no GC-stress, `files.total` = the file count of this tree's checkout, 0 infra; the gate build
//! (`preset` and `mode` `jit`, `feedback` `full`, the feature `jit`; G1 "every shipped mode" is
//! the `jit` mode until A3, expectations/README.md; else OPEN); the checkout the runner read was
//! the pin (`test262_head`, `test262_head_end`, `test262_dirty` false; else OPEN); fresh (a
//! full `commit` that is HEAD or an ancestor with no change in `m2_exit::T262_PATHS` since, and
//! `dirty` false, or the tree ids of those paths equal HEAD's), the runner built at that
//! `commit` (`runner_commit`, `runner_dirty` false; m1-exit X4), and every fork `pinned`
//! (`runner_forks`). A stale input is at least OPEN. The exec shape ([`exec_shape`]): one
//! `results` row per file that does not pass (`fail` or `infra`, a unique checkout path),
//! `files.total - files.passed` rows, and `skipped` unique `skipped_paths`; else OPEN. The pin
//! file must be as in HEAD (`git diff HEAD`; else OPEN).
//!
//! **The index** (`ep9-test262 index --out index.json`): it must list exactly the files of this
//! tree's checkout, each once with a string path and a `features` array of strings, `count` =
//! its rows, and 0 front-matter errors; and it must be bound to the pin ([`index_binding`]):
//! the checkout it read was the pin (`test262_head`, `test262_head_end`, `test262_dirty`
//! false), the pin file is as in HEAD, and it is fresh as an exec JSON ([`t262_fresh`]: its
//! `commit` and `dirty`, the runner built at that commit, every fork pinned; the front-matter
//! reader is under tools/test262, one of the [`T262_PATHS`]). Else OPEN; a missing field is
//! OPEN. The tags are not recounted from the checkout: the binding proves which reader read
//! which checkout.
//!
//! Exit 0 when every cell is PASS, 1 otherwise, 2 on a usage error or an input that cannot be
//! read.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::exit::cross::fresh_since;
use crate::exit::forks;
use crate::exit::gc_shards::{merge_gc_shards, test262_files};
use crate::exit::json::{Json, parse_json};
use crate::exit::report::{Cell, Status, cell, not_given, short, some_paths};
use crate::exit::t262::{committed, count, exec_health, expectation_set, pct, recheck};
use crate::exit::{git, read};
use crate::m2_exit::{
    T262_PATHS, TRIPLE_PLATFORMS, because, fresh, fuzzilli_cell, is_full_sha, same_trees,
    with_fresh,
};

/// The 6 M3 exit items (09-milestones.md section 2.2, M3 exit), short titles.
const TITLES: [&str; 6] = [
    "test262 full suite >= 97.5% per file (G1 rule)",
    "intl402 >= the SpiderMonkey rate (same test262 commit); Temporal >= 97%",
    "Every M2 gate still green",
    "Nightly GC-stress test262: 0 new failures",
    "Fuzzilli 2,000 CPU-h, 0 unique crashes",
    "All lone-surrogate eval cases pass, incl. S7.4_A5/A6",
];

/// Item 1: passed * 1000 >= total * 975 (97.5%, G1 at M3).
const LINE_PERMILLE: u64 = 975;
/// Item 2: the Temporal files pass >= 97%.
const TEMPORAL_PCT: u64 = 97;
/// The test262 feature tag of Temporal (features.txt at the pin).
const TEMPORAL: &str = "Temporal";
/// The N3 non-goals as test262 feature tags (02-architecture.md N3: TC39 decorators,
/// ShadowRealm, immutable ArrayBuffer). Only the information line of item 1 reads them.
const N3_FEATURES: [&str; 3] = ["decorators", "ShadowRealm", "immutable-arraybuffer"];
/// Item 5 (09-milestones.md M3 exit 5).
const FUZZILLI_HOURS: f64 = 2000.0;

/// Item 1: the G1 reading the verdict uses (the orchestrator's call, OL M6-ORCH-2267).
const G1_READING: &str = "G1 reading (OL M6-ORCH-2267; DL row pending): staging and N3 files stay in the total with their real result, a failing file is a failure";

/// Item 6: the lone-surrogate eval files of test262 at the pin, the reviewed H05 P4 baseline
/// (crates/ep9_frontend/src/probe.rs; H05-Q3 "all 11 tests of the P4 baseline pass"): 3 files
/// with a lone surrogate literal, and 8 that make one: S7.4_A5.js and S7.4_A6.js eval one
/// comment per UTF-16 code unit; the 4 S7.8.5 files and the 2 annexB RegExp escape files eval
/// one pattern per code unit (the 8 "shim tests" of the M7-P2 lone-surrogate shim; the header
/// of expectations/test262-gc-skip.txt).
pub(crate) const LONE_SURROGATE_EVAL: [&str; 11] = [
    "test/language/literals/regexp/named-groups/invalid-lone-surrogate-groupname.js",
    "test/staging/sm/RegExp/unicode-class-raw.js",
    "test/staging/sm/RegExp/unicode-raw.js",
    "test/language/comments/S7.4_A5.js",
    "test/language/comments/S7.4_A6.js",
    "test/language/literals/regexp/S7.8.5_A1.1_T2.js",
    "test/language/literals/regexp/S7.8.5_A1.4_T2.js",
    "test/language/literals/regexp/S7.8.5_A2.1_T2.js",
    "test/language/literals/regexp/S7.8.5_A2.4_T2.js",
    "test/annexB/built-ins/RegExp/RegExp-leading-escape-BMP.js",
    "test/annexB/built-ins/RegExp/RegExp-trailing-escape-BMP.js",
];

/// The committed GC-stress skip list (`expectations/`).
const GC_SKIP: &str = "test262-gc-skip.txt";
const DL: &str = "docs/decisions-log.md";
/// The test262 pin of this tree.
const PIN_FILE: &str = "third_party/test262.commit";
/// The decisions-log rows that set the item 4 form (09:121 "nightly"). Empty: no row sets it
/// yet, so item 4 reads OPEN. A row that sets the form adds its id here (one line).
const GC_FORM_ROWS: &[&str] = &[];

/// Item 3: the paths whose change makes an m2-exit report stale: [`T262_PATHS`] and the 2
/// JetStream inputs of m2-exit item 7 (the 15 paths of DL M2X-TICKET).
const M2_REPORT_PATHS: [&str; 15] = [
    "crates",
    "tools/bench",
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "tools/test262",
    "third_party/test262.commit",
    "third_party/regress.commit",
    "third_party/patches/regress",
    "third_party/icu4x.commit",
    "third_party/patches/icu4x",
    "third_party/oxc.commit",
    "third_party/patches/oxc",
    "expectations/jetstream-m2.txt",
    "third_party/bench-jetstream.commit",
];
/// Item 3: the row labels of an m2-exit table (m2_exit.rs `LABELS`).
const M2_LABELS: [&str; 11] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "D11"];
/// Item 3: the m2-exit cells that hold for the M2 exit (m2_exit.rs `exit_holds`, V13-D37 and
/// DL RD-4).
const M2_HOLD_CELLS: [&str; 4] = [
    "PASS",
    "N/A",
    "MARGINAL (no gate host): AGREE above",
    "MARGINAL (no gate host): AGREE above; jit TS by option R: profiling cost within 3% of the jitless build",
];

/// The top dirs of the information line of item 1.
const TOP_DIRS: [&str; 6] = [
    "language",
    "built-ins",
    "annexB",
    "staging",
    "intl402",
    "harness",
];

const EXEC_CMD: &str = "cargo run --release --locked -p ep9_test262 -- exec --json exec.json on the target (or the test262-exec.json of the CI artifact m0-exit-inputs-<target>)";
const INDEX_CMD: &str = "cargo run --release --locked -p ep9_test262 -- index --out index.json";
const SM_HOW: &str = "a SpiderMonkey run of test/intl402 at the test262 pin, given as --sm-intl402 <passed>/<total>@<test262 commit>";
const M2_CMD: &str = "cargo xtask m2-exit --host <target> --out m2-exit-<target>.md with its inputs (the M2 exit read form)";
const GC_CMD: &str = "the n test262-exec-gc.json files of the CI artifacts m0-exit-inputs-gc-<target>-<k>-of-<n> (n: 7 on linux-arm64, 16 on macos-arm64, else 14; ep9-test262 exec --gc-stress 1 --feedback-threshold 0 --timeout 60 --skip-list expectations/test262-gc-skip.txt --json ... <prefixes of cargo xtask m0-exit --gc-shard k/n>)";
const FUZZ_HOW: &str = "one ep9-fuzz/v1 record per counted Fuzzilli campaign (the month-end batch)";

const USAGE: &str = "usage: cargo xtask m3-exit --out <file.md> [--root <dir>] [--exec <json>]... \
     [--index <json>] [--sm-intl402 <passed>/<total>@<test262 commit>] [--m2-exit <md>]... \
     [--exec-gc <json>]... [--gc-form <row id>] [--fuzz <json>]...";

/// The parsed command line.
#[derive(Debug, Default)]
struct Options {
    root: PathBuf,
    out: PathBuf,
    exec: Vec<PathBuf>,
    index: Option<PathBuf>,
    sm_intl402: Option<SmRate>,
    m2_exit: Vec<PathBuf>,
    exec_gc: Vec<PathBuf>,
    gc_form: Option<String>,
    fuzz: Vec<PathBuf>,
    /// The rows `--gc-form` may name: [`GC_FORM_ROWS`] (the tests set their own).
    gc_form_rows: &'static [&'static str],
}

/// `--sm-intl402 <passed>/<total>@<test262 commit>`.
#[derive(Debug, Clone, PartialEq)]
struct SmRate {
    passed: u64,
    total: u64,
    commit: String,
}

fn parse_sm(v: &str) -> Result<SmRate, String> {
    let bad = || {
        format!("--sm-intl402 needs <passed>/<total>@<test262 commit> (40 hex digits), not {v:?}")
    };
    let (rate, commit) = v.split_once('@').ok_or_else(bad)?;
    let (p, t) = rate.split_once('/').ok_or_else(bad)?;
    let (passed, total) = (
        p.parse::<u64>().map_err(|_| bad())?,
        t.parse::<u64>().map_err(|_| bad())?,
    );
    if total == 0 || passed > total || !is_full_sha(commit) {
        return Err(bad());
    }
    Ok(SmRate {
        passed,
        total,
        commit: commit.to_string(),
    })
}

fn parse_args(args: &[String], root: PathBuf) -> Result<Options, String> {
    let mut o = Options {
        root,
        gc_form_rows: GC_FORM_ROWS,
        ..Options::default()
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{a} needs a value\n{USAGE}"))
        };
        match a.as_str() {
            "--root" => o.root = PathBuf::from(val()?),
            "--out" => o.out = PathBuf::from(val()?),
            "--exec" => o.exec.push(PathBuf::from(val()?)),
            "--index" => o.index = Some(PathBuf::from(val()?)),
            "--sm-intl402" => o.sm_intl402 = Some(parse_sm(&val()?)?),
            "--m2-exit" => o.m2_exit.push(PathBuf::from(val()?)),
            "--exec-gc" => o.exec_gc.push(PathBuf::from(val()?)),
            "--gc-form" => o.gc_form = Some(val()?),
            "--fuzz" => o.fuzz.push(PathBuf::from(val()?)),
            other => return Err(format!("unknown argument {other:?}\n{USAGE}")),
        }
    }
    if o.out.as_os_str().is_empty() {
        return Err(format!("--out is required\n{USAGE}"));
    }
    Ok(o)
}

/// Entry point: writes the report to `--out` and prints the table and the missing inputs.
pub fn main(args: &[String]) -> Result<bool, String> {
    let default = crate::exit::default_root();
    let opts = parse_args(args, default.clone().unwrap_or_default())?;
    if opts.root.as_os_str().is_empty() {
        return Err(default
            .err()
            .unwrap_or_else(|| format!("--root needs a dir\n{USAGE}")));
    }
    let report = run(&opts)?;
    std::fs::write(&opts.out, &report.markdown)
        .map_err(|e| format!("cannot write {}: {e}", opts.out.display()))?;
    print!("{}", report.table);
    for m in &report.missing {
        println!("missing input: {m}");
    }
    println!("m3-exit: wrote {}", opts.out.display());
    Ok(report
        .cells
        .iter()
        .flatten()
        .all(|c| c.status == Status::Pass))
}

/// The rendered result.
#[derive(Debug)]
struct Report {
    table: String,
    markdown: String,
    /// Per item, one cell per target (the order of [`targets`]).
    cells: Vec<Vec<Cell>>,
    missing: Vec<String>,
}

/// The 4 tier-1 targets, in the column order.
fn targets() -> Vec<&'static str> {
    TRIPLE_PLATFORMS.iter().map(|(t, _)| *t).collect()
}

/// Everything the items read, loaded once.
struct Ctx<'a> {
    o: &'a Options,
    /// The test files of this tree's test262 checkout, or why they cannot be read.
    files: Result<Vec<String>, String>,
    /// The pin, `third_party/test262.commit`.
    pin: Option<String>,
    /// The pin file of the work tree is HEAD's, or why not (the OPEN reason).
    pin_tree: Result<(), String>,
    exec: BTreeMap<String, (PathBuf, Json)>,
    gc: BTreeMap<String, Vec<(PathBuf, Json)>>,
    m2: BTreeMap<String, (PathBuf, M2Report)>,
    index: Option<(PathBuf, Json)>,
    fuzz: Vec<(PathBuf, Json)>,
}

fn read_json(p: &Path) -> Result<(PathBuf, Json), String> {
    Ok((
        p.to_path_buf(),
        parse_json(&read(p)?).map_err(|e| format!("{}: {e}", p.display()))?,
    ))
}

/// An exec JSON's target, which must be a tier-1 target (a usage error otherwise).
fn exec_target(flag: &str, p: &Path, j: &Json) -> Result<String, String> {
    if j.get("command").and_then(Json::str) != Some("exec") {
        return Err(format!(
            "{flag} {}: not an ep9-test262 exec JSON",
            p.display()
        ));
    }
    let t = j.get("target").and_then(Json::str).unwrap_or("");
    if !targets().contains(&t) {
        return Err(format!(
            "{flag} {}: target {t:?} is not a tier-1 target ({})",
            p.display(),
            targets().join(", ")
        ));
    }
    Ok(t.to_string())
}

fn run(o: &Options) -> Result<Report, String> {
    let mut exec: BTreeMap<String, (PathBuf, Json)> = BTreeMap::new();
    for p in &o.exec {
        let (p, j) = read_json(p)?;
        let t = exec_target("--exec", &p, &j)?;
        if let Some((q, _)) = exec.get(&t) {
            return Err(format!(
                "--exec {} and {}: two runs of {t}; give one per target",
                q.display(),
                p.display()
            ));
        }
        exec.insert(t, (p, j));
    }
    let mut gc: BTreeMap<String, Vec<(PathBuf, Json)>> = BTreeMap::new();
    for p in &o.exec_gc {
        let (p, j) = read_json(p)?;
        let t = exec_target("--exec-gc", &p, &j)?;
        gc.entry(t).or_default().push((p, j));
    }
    let mut m2: BTreeMap<String, (PathBuf, M2Report)> = BTreeMap::new();
    for p in &o.m2_exit {
        let r = m2_report(&read(p)?).map_err(|e| format!("--m2-exit {}: {e}", p.display()))?;
        if !targets().contains(&r.host.as_str()) {
            return Err(format!(
                "--m2-exit {}: host column {:?} is not a tier-1 target",
                p.display(),
                r.host
            ));
        }
        if let Some((q, _)) = m2.get(&r.host) {
            return Err(format!(
                "--m2-exit {} and {}: two reports of {}; give one per target",
                q.display(),
                p.display(),
                r.host
            ));
        }
        m2.insert(r.host.clone(), (p.clone(), r));
    }
    let c = Ctx {
        o,
        files: test262_files(&o.root.join("third_party/test262")),
        pin: read(&o.root.join(PIN_FILE))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| is_full_sha(s)),
        pin_tree: same_as_head(&o.root, &[PIN_FILE]),
        exec,
        gc,
        m2,
        index: o.index.as_deref().map(read_json).transpose()?,
        fuzz: o
            .fuzz
            .iter()
            .map(|p| read_json(p))
            .collect::<Result<_, _>>()?,
    };
    let mut missing = Vec::new();
    for t in targets() {
        if !c.exec.contains_key(t) {
            missing.push(format!(
                "--exec of {t} (items 1, 2, 6): make it with `{EXEC_CMD}`"
            ));
        }
        if !c.m2.contains_key(t) {
            missing.push(format!(
                "--m2-exit of {t} (item 3): make it with `{M2_CMD}`"
            ));
        }
        if !c.gc.contains_key(t) {
            missing.push(format!(
                "--exec-gc of {t} (item 4): make it with `{GC_CMD}`"
            ));
        }
    }
    if c.index.is_none() {
        missing.push(format!("--index (item 2): make it with `{INDEX_CMD}`"));
    }
    if o.sm_intl402.is_none() {
        missing.push(format!("--sm-intl402 (item 2): {SM_HOW}"));
    }
    if c.fuzz.is_empty() {
        missing.push(format!("--fuzz (item 5): {FUZZ_HOW}"));
    }
    let reads: BTreeMap<&str, Result<ExecRead, Cell>> = targets()
        .into_iter()
        .map(|t| (t, exec_read(&c, t)))
        .collect();
    let index = index_read(&c);
    let fuzz = if c.fuzz.is_empty() {
        not_given("--fuzz", FUZZ_HOW)
    } else {
        let bad = fuzz_crash_shape(&c.fuzz);
        let f = fuzzilli_cell(&o.root, &c.fuzz, FUZZILLI_HOURS);
        if bad.is_empty() {
            f
        } else {
            cell(
                f.status.max(Status::Open),
                format!("{}{}", f.evidence, because(&bad)),
            )
        }
    };
    let form = gc_form(&c);
    let mut cells: Vec<Vec<Cell>> = vec![Vec::new(); TITLES.len()];
    for t in targets() {
        let r = &reads[t];
        cells[0].push(item1(r, &index));
        cells[1].push(item2(&c, r, &index));
        cells[2].push(item3(&c, t));
        cells[3].push(item4(&c, t, &form));
        cells[4].push(fuzz.clone());
        cells[5].push(item6(r));
    }
    Ok(render(&c, cells, missing))
}

// ---- items 1, 2, 6: the exec JSON of a target ----------------------------------------------

/// One exec JSON, read once for items 1, 2 and 6.
struct ExecRead {
    path: PathBuf,
    /// The status and reasons of the input checks (build, provenance, coverage, infra).
    status: Status,
    why: Vec<String>,
    fresh: Result<String, String>,
    /// The checkout's files and the ones that do not pass (G1: a skipped file fails).
    files: Vec<String>,
    not_pass: BTreeSet<String>,
}

impl ExecRead {
    fn passed_under(&self, keep: impl Fn(&str) -> bool) -> (u64, u64) {
        let total = self.files.iter().filter(|f| keep(f.as_str())).count() as u64;
        let failed = self.not_pass.iter().filter(|f| keep(f.as_str())).count() as u64;
        (total.saturating_sub(failed), total)
    }

    /// `c` with the input's status, reasons and freshness folded in.
    fn wrap(&self, c: Cell) -> Cell {
        with_fresh(
            cell(
                c.status.max(self.status),
                format!(
                    "{}: {}{}",
                    self.path.display(),
                    c.evidence,
                    because(&self.why)
                ),
            ),
            self.fresh.clone(),
        )
    }
}

/// The runner of an ep9-test262 JSON was built at its `commit` with no uncommitted change
/// (m1-exit X4 `runner_check`): `runner_commit` a full commit id equal to `commit`, and
/// `runner_dirty` false. A missing field is Err too (the runner of this tree writes both).
fn runner_built_at(j: &Json) -> Result<(), String> {
    let commit = j.get("commit").and_then(Json::str);
    match j.get("runner_commit").and_then(Json::str) {
        None => {
            return Err(
                "provenance: it names no runner build commit (runner_commit; make it again with this tree's runner)"
                    .into(),
            );
        }
        Some(rc) if !is_full_sha(rc) => {
            return Err(format!(
                "provenance: its runner_commit {rc:?} is not a commit id (40 hex digits)"
            ));
        }
        Some(rc) if Some(rc) != commit => {
            return Err(format!(
                "provenance: the runner was built at `{}`, the input names `{}`",
                short(rc),
                short(commit.unwrap_or("none"))
            ));
        }
        Some(_) => {}
    }
    match j.get("runner_dirty").and_then(Json::bool) {
        Some(false) => Ok(()),
        Some(true) => {
            Err("provenance: the runner was built from uncommitted changes (runner_dirty)".into())
        }
        None => Err(
            "provenance: it names no runner dirty flag (runner_dirty; make it again with this tree's runner)"
                .into(),
        ),
    }
}

/// The freshness of an ep9-test262 JSON (the m2-exit item 5 rule): fresh in [`T262_PATHS`], or
/// the tree ids of those paths equal HEAD's; the runner built at its `commit`
/// ([`runner_built_at`]); and every fork pinned.
fn t262_fresh(root: &Path, j: &Json) -> Result<String, String> {
    let src = match fresh(
        root,
        j.get("commit").and_then(Json::str),
        j.get("dirty"),
        &T262_PATHS,
    ) {
        Ok(t) => Ok(t),
        Err(_)
            if j.get("dirty").and_then(Json::bool) == Some(false)
                && same_trees(root, j.get("tree"), &T262_PATHS) =>
        {
            Ok("its tree ids of the measured paths equal HEAD's".into())
        }
        Err(e) => Err(e),
    };
    src.and_then(|t| runner_built_at(j).map(|()| t))
        .and_then(|t| {
            forks::check(j.get("runner_forks").and_then(Json::str), "runner_forks").map(|()| t)
        })
}

/// A1 EVAL-LAZY (review finding F3): the gate reads a run in the default `--lazy-eval` mode of
/// its own engine. The rule names no mode, so a change of the default does not change it. A JSON
/// with neither field is older than the switch, when every eval unit was eager: accepted.
fn default_lazy_eval(j: &Json) -> Result<(), String> {
    let field = |k: &str| j.get(k).filter(|v| !matches!(v, Json::Null));
    let word = |v: Option<&Json>| match v {
        None => "missing".to_string(),
        Some(v) => v.str().unwrap_or("not a string").to_string(),
    };
    match (field("lazy_eval"), field("lazy_eval_default")) {
        (None, None) => Ok(()),
        (Some(run), Some(default)) if run.str().is_some() && run.str() == default.str() => Ok(()),
        (run, default) => Err(format!(
            "lazy eval: the run has lazy_eval {}, its engine's default is {}; the gate reads a run in the default mode",
            word(run),
            word(default)
        )),
    }
}

/// The gate build (X3) and the checkout of a run: OPEN reasons.
fn build_and_checkout(c: &Ctx, j: &Json, why: &mut Vec<String>) -> Status {
    let mut status = Status::Pass;
    let s = |k: &str| j.get(k).and_then(Json::str).unwrap_or("none").to_string();
    let jit_feature = j
        .get("features")
        .and_then(Json::arr)
        .is_some_and(|a| a.iter().any(|f| f.str() == Some("jit")));
    if s("preset") != "jit" || s("mode") != "jit" || s("feedback") != "full" || !jit_feature {
        status = Status::Open;
        why.push(format!(
            "build: preset {}, mode {}, feedback {}, feature jit {}; the gate reads the jit preset, mode jit, feedback full (G1: the shipped mode is jit until A3)",
            s("preset"),
            s("mode"),
            s("feedback"),
            if jit_feature { "yes" } else { "no" }
        ));
    }
    if let Err(e) = default_lazy_eval(j) {
        status = Status::Open;
        why.push(e);
    }
    match &c.pin {
        None => {
            status = Status::Open;
            why.push("third_party/test262.commit names no full commit".into());
        }
        Some(pin) => {
            if let Err(e) = &c.pin_tree {
                status = Status::Open;
                why.push(e.clone());
            }
            let head = s("test262_head");
            let end = s("test262_head_end");
            let dirty = j.get("test262_dirty").and_then(Json::bool);
            if head != *pin || end != *pin || dirty != Some(false) {
                status = Status::Open;
                why.push(format!(
                    "provenance: the run read test262 {} (end {}, dirty {}), the pin is {}",
                    short(&head),
                    short(&end),
                    dirty.map_or("unknown".into(), |d| d.to_string()),
                    short(pin)
                ));
            }
        }
    }
    status
}

/// A whole number of a JSON field (0 ..= 2^53, no fraction), or None.
pub(crate) fn whole(j: &Json, path: &[&str]) -> Option<u64> {
    let n = j.path(path)?.num()?;
    (n >= 0.0 && n.fract() == 0.0 && n <= 9_007_199_254_740_992.0).then_some(n as u64)
}

/// The shape of an ep9-test262 exec JSON (exec.rs writes it so): `results` is an array with one
/// row per file that does not pass (a string `path` of this checkout, each once, and the
/// `status` `fail` or `infra`), so it has `files.total - files.passed` rows; `skipped_paths`
/// is an array of `skipped` unique strings. Err is the OPEN reason: a missing or short array
/// would make the not-pass set too small and the rate too high.
fn exec_shape(j: &Json, on_disk: &BTreeSet<&str>) -> Result<(), String> {
    let results = j
        .get("results")
        .and_then(Json::arr)
        .ok_or("no \"results\" array")?;
    let mut seen = BTreeSet::new();
    for (i, r) in results.iter().enumerate() {
        let path = r
            .get("path")
            .and_then(Json::str)
            .ok_or_else(|| format!("results[{i}] has no string path"))?;
        let st = r.get("status").and_then(Json::str);
        if !matches!(st, Some("fail" | "infra")) {
            return Err(format!(
                "results[{i}] ({path}) has status {st:?}, not fail or infra"
            ));
        }
        if !seen.insert(path) {
            return Err(format!("{path} has two results"));
        }
        if !on_disk.contains(path) {
            return Err(format!("the result {path} is not a file of this checkout"));
        }
    }
    let (Some(passed), Some(total)) = (
        whole(j, &["files", "passed"]),
        whole(j, &["files", "total"]),
    ) else {
        return Err("no whole files.passed and files.total counts".into());
    };
    if passed > total || results.len() as u64 != total - passed {
        return Err(format!(
            "{} results, but files counts {passed} passed of {total}",
            results.len()
        ));
    }
    let sp = j
        .get("skipped_paths")
        .and_then(Json::arr)
        .ok_or("no \"skipped_paths\" array")?;
    let mut skip = BTreeSet::new();
    for x in sp {
        let p = x.str().ok_or("a skipped_paths entry is not a string")?;
        if !skip.insert(p) {
            return Err(format!("{p} is in skipped_paths twice"));
        }
    }
    match whole(j, &["skipped"]) {
        Some(n) if n == sp.len() as u64 => Ok(()),
        n => Err(format!(
            "{} skipped_paths, skipped {}",
            sp.len(),
            n.map_or("missing".into(), |n| n.to_string())
        )),
    }
}

/// The work tree holds HEAD's bytes of each of `paths`: each is in HEAD and
/// `git diff --quiet HEAD -- <paths>` exits 0 (read by its exit code: `exit::git` gives None on
/// an empty output). Err is the OPEN reason, also when git cannot run.
pub(crate) fn same_as_head(root: &Path, paths: &[&str]) -> Result<(), String> {
    let run = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .map(|o| o.status.code())
            .map_err(|e| format!("git cannot run: {e}"))
    };
    for p in paths {
        if run(&["cat-file", "-e", &format!("HEAD:{p}")])? != Some(0) {
            return Err(format!("{p} is not in HEAD"));
        }
    }
    let mut args = vec!["diff", "--quiet", "HEAD", "--"];
    args.extend_from_slice(paths);
    match run(&args)? {
        Some(0) => Ok(()),
        Some(1) => Err(format!(
            "work-tree change in {} (the tool reads HEAD's files)",
            paths.join(", ")
        )),
        code => Err(format!("git diff HEAD exited {code:?}")),
    }
}

fn exec_read(c: &Ctx, target: &str) -> Result<ExecRead, Cell> {
    let Some((p, j)) = c.exec.get(target) else {
        return Err(not_given("--exec", EXEC_CMD));
    };
    let files = c.files.clone().map_err(|e| {
        cell(
            Status::Open,
            format!("{}: the checkout cannot be read: {e}", p.display()),
        )
    })?;
    let mut why = Vec::new();
    let mut status = build_and_checkout(c, j, &mut why);
    if j.get("gc_stress").and_then(Json::num).unwrap_or(0.0) != 0.0 {
        status = Status::Fail;
        why.push("a GC-stress run; give the default run".into());
    }
    let (infra, _, _) = exec_health(j);
    if infra > 0 {
        status = Status::Fail;
        why.push(format!("{infra} infrastructure errors"));
    }
    if j.get("run_paths").is_some() {
        status = status.max(Status::Open);
        why.push("a filtered run (run_paths); the gate reads the full suite".into());
    }
    match count(j, &["files"]) {
        Some((_, t)) if t as usize == files.len() => {}
        Some((_, t)) => {
            status = Status::Fail;
            why.push(format!(
                "{t} files in the run, the checkout has {}",
                files.len()
            ));
        }
        None => {
            status = status.max(Status::Open);
            why.push("the run has no files count".into());
        }
    }
    let on_disk: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    if let Err(e) = exec_shape(j, &on_disk) {
        status = status.max(Status::Open);
        why.push(format!("exec shape: {e}"));
    }
    let mut not_pass: BTreeSet<String> = j
        .get("results")
        .and_then(Json::arr)
        .unwrap_or(&[])
        .iter()
        .filter(|r| r.get("status").and_then(Json::str) != Some("pass"))
        .filter_map(|r| r.get("path").and_then(Json::str).map(str::to_string))
        .collect();
    not_pass.extend(
        j.get("skipped_paths")
            .and_then(Json::arr)
            .unwrap_or(&[])
            .iter()
            .filter_map(|s| s.str().map(str::to_string)),
    );
    let foreign: Vec<String> = not_pass
        .iter()
        .filter(|f| !on_disk.contains(f.as_str()))
        .cloned()
        .collect();
    if !foreign.is_empty() {
        status = status.max(Status::Open);
        why.push(format!(
            "{} result path(s) not in this checkout: {}",
            foreign.len(),
            some_paths(&foreign)
        ));
    }
    Ok(ExecRead {
        path: p.clone(),
        status,
        why,
        fresh: t262_fresh(&c.o.root, j),
        files,
        not_pass,
    })
}

/// The feature tags of `--index`, per file; Err is the OPEN reason.
type Index = Result<BTreeMap<String, Vec<String>>, String>;

fn index_read(c: &Ctx) -> Option<Index> {
    let (p, j) = c.index.as_ref()?;
    Some(index_tags(c, p, j))
}

fn index_tags(c: &Ctx, p: &Path, j: &Json) -> Index {
    let files = c.files.as_ref().map_err(Clone::clone)?;
    if j.get("errors").and_then(Json::num) != Some(0.0) {
        return Err(format!(
            "{}: front-matter errors {} (want 0)",
            p.display(),
            j.get("errors")
                .and_then(Json::num)
                .map_or("unknown".into(), |n| n.to_string())
        ));
    }
    // The shape (index.rs and frontmatter.rs write it so): a `tests` array, each row with a
    // string path once and a `features` array of strings, and `count` = the rows. A row with
    // no tags would drop out of the Temporal denominator.
    let bad = |why: String| format!("{}: {why}", p.display());
    let rows = j
        .get("tests")
        .and_then(Json::arr)
        .ok_or_else(|| bad("no \"tests\" array".into()))?;
    if whole(j, &["count"]) != Some(rows.len() as u64) {
        return Err(bad(format!(
            "count {:?}, but {} rows",
            j.get("count").and_then(Json::num),
            rows.len()
        )));
    }
    let mut tags = BTreeMap::new();
    for (i, t) in rows.iter().enumerate() {
        let path = t
            .get("path")
            .and_then(Json::str)
            .ok_or_else(|| bad(format!("tests[{i}] has no string path")))?;
        let feats: Vec<String> = t
            .get("features")
            .and_then(Json::arr)
            .and_then(|a| {
                a.iter()
                    .map(|f| f.str().map(str::to_string))
                    .collect::<Option<Vec<String>>>()
            })
            .ok_or_else(|| bad(format!("{path}: features is not an array of strings")))?;
        if tags.insert(path.to_string(), feats).is_some() {
            return Err(bad(format!("{path} is listed twice")));
        }
    }
    let want: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    let got: BTreeSet<&str> = tags.keys().map(String::as_str).collect();
    if want != got {
        return Err(format!(
            "{}: the index lists {} files, the checkout has {} ({} not in the index, {} not in the checkout): an index of another checkout",
            p.display(),
            got.len(),
            want.len(),
            want.difference(&got).count(),
            got.difference(&want).count()
        ));
    }
    index_binding(c, j).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(tags)
}

/// The index is bound to the pin (Codex round 1 finding 7): the checkout it read was the pin
/// and clean before and after (`test262_head`, `test262_head_end`, `test262_dirty`), the pin
/// file is as in HEAD, and the index is fresh with its runner built at its commit
/// ([`t262_fresh`]). index.rs writes these fields with the code that writes them in an exec
/// JSON. Err is the OPEN reason; a missing field is Err.
fn index_binding(c: &Ctx, j: &Json) -> Result<(), String> {
    let pin = c
        .pin
        .as_deref()
        .ok_or("third_party/test262.commit names no full commit")?;
    c.pin_tree.clone()?;
    let s = |k: &str| j.get(k).and_then(Json::str).unwrap_or("none").to_string();
    let (head, end) = (s("test262_head"), s("test262_head_end"));
    let dirty = j.get("test262_dirty").and_then(Json::bool);
    if head != pin || end != pin || dirty != Some(false) {
        return Err(format!(
            "provenance: the index read test262 {} (end {}, dirty {}), the pin is {}; the tags are not bound to the pinned checkout",
            short(&head),
            short(&end),
            dirty.map_or("unknown".into(), |d| d.to_string()),
            short(pin)
        ));
    }
    t262_fresh(&c.o.root, j)
        .map(|_| ())
        .map_err(|e| format!("stale input: {e}"))
}

fn has_feature(index: &BTreeMap<String, Vec<String>>, f: &str, feature: &str) -> bool {
    index.get(f).is_some_and(|v| v.iter().any(|x| x == feature))
}

fn rate(p: u64, t: u64) -> String {
    format!("{p} / {t} = {:.2}%", pct(p, t))
}

fn item1(r: &Result<ExecRead, Cell>, index: &Option<Index>) -> Cell {
    let r = match r {
        Ok(r) => r,
        Err(e) => return e.clone(),
    };
    let (p, t) = r.passed_under(|_| true);
    let ok = t > 0 && p * 1000 >= t * LINE_PERMILLE;
    let line = (t * LINE_PERMILLE).div_ceil(1000);
    let dirs: Vec<String> = TOP_DIRS
        .iter()
        .map(|d| {
            let prefix = format!("test/{d}/");
            let (dp, dt) = r.passed_under(|f| f.starts_with(&prefix));
            format!("{d}/ {}", rate(dp, dt))
        })
        .collect();
    // Information only: the strict reading of "staging and N3 features count as failures".
    let strict = match index {
        Some(Ok(ix)) => {
            let n3 = |f: &str| N3_FEATURES.iter().any(|x| has_feature(ix, f, x));
            let (sp, _) = r.passed_under(|f| !f.starts_with("test/staging/") && !n3(f));
            format!(
                "; information, not the gate: with every staging and N3-tagged file counted as a failure, {}",
                rate(sp, t)
            )
        }
        Some(Err(e)) => format!("; the strict reading is not read: {e}"),
        None => "; the strict reading needs --index".into(),
    };
    r.wrap(cell(
        if ok { Status::Pass } else { Status::Fail },
        format!(
            "{} (>= 97.5%: {line} files){}; {G1_READING}; {}{strict}",
            rate(p, t),
            if ok { "" } else { " FAIL" },
            dirs.join(", ")
        ),
    ))
}

fn item2(c: &Ctx, r: &Result<ExecRead, Cell>, index: &Option<Index>) -> Cell {
    let r = match r {
        Ok(r) => r,
        Err(e) => return e.clone(),
    };
    let (ip, it) = r.passed_under(|f| f.starts_with("test/intl402/"));
    let intl = match (&c.o.sm_intl402, &c.pin) {
        (None, _) => cell(
            Status::Open,
            format!("intl402 {}; no SpiderMonkey rate: {SM_HOW}", rate(ip, it)),
        ),
        (Some(sm), pin) if pin.as_deref() != Some(sm.commit.as_str()) => cell(
            Status::Open,
            format!(
                "intl402 {}; the SpiderMonkey rate {} is of test262 {}, not the pin {} (09:119: the same test262 commit)",
                rate(ip, it),
                rate(sm.passed, sm.total),
                short(&sm.commit),
                pin.as_deref().map_or("unknown".into(), short)
            ),
        ),
        (Some(sm), _) if sm.total != it => cell(
            Status::Open,
            format!(
                "intl402 {}; the SpiderMonkey rate {} counts {} files, the checkout has {it} test/intl402 files (the same files are compared)",
                rate(ip, it),
                rate(sm.passed, sm.total),
                sm.total
            ),
        ),
        (Some(sm), _) => {
            // ip / it >= sm.passed / sm.total, in whole numbers (u128: no overflow).
            let ok = it > 0
                && u128::from(ip) * u128::from(sm.total) >= u128::from(sm.passed) * u128::from(it);
            cell(
                if ok { Status::Pass } else { Status::Fail },
                format!(
                    "intl402 {} vs SpiderMonkey {} at the pin{}",
                    rate(ip, it),
                    rate(sm.passed, sm.total),
                    if ok { "" } else { " FAIL" }
                ),
            )
        }
    };
    let temporal = match index {
        None => not_given("--index", INDEX_CMD),
        Some(Err(e)) => cell(Status::Open, format!("Temporal: {e}")),
        Some(Ok(ix)) => {
            let (tp, tt) = r.passed_under(|f| has_feature(ix, f, TEMPORAL));
            let ok = tt > 0 && tp * 100 >= tt * TEMPORAL_PCT;
            cell(
                if ok { Status::Pass } else { Status::Fail },
                format!(
                    "Temporal (feature tag) {} (>= {TEMPORAL_PCT}%){}",
                    rate(tp, tt),
                    if ok { "" } else { " FAIL" }
                ),
            )
        }
    };
    r.wrap(cell(
        intl.status.max(temporal.status),
        format!(
            "{} {}; {} {}",
            intl.status.name(),
            intl.evidence,
            temporal.status.name(),
            temporal.evidence
        ),
    ))
}

fn item6(r: &Result<ExecRead, Cell>) -> Cell {
    let r = match r {
        Ok(r) => r,
        Err(e) => return e.clone(),
    };
    let have: BTreeSet<&str> = r.files.iter().map(String::as_str).collect();
    let absent: Vec<String> = LONE_SURROGATE_EVAL
        .iter()
        .filter(|f| !have.contains(*f))
        .map(|f| f.to_string())
        .collect();
    let failing: Vec<String> = LONE_SURROGATE_EVAL
        .iter()
        .filter(|f| r.not_pass.contains(**f))
        .map(|f| f.to_string())
        .collect();
    let passing = LONE_SURROGATE_EVAL.len() - absent.len() - failing.len();
    let mut status = Status::Pass;
    let mut why = Vec::new();
    if !failing.is_empty() {
        status = Status::Fail;
        why.push(format!("not passing: {}", some_paths(&failing)));
    }
    if !absent.is_empty() {
        status = status.max(Status::Open);
        why.push(format!("not in the checkout: {}", some_paths(&absent)));
    }
    r.wrap(cell(
        status,
        format!(
            "{passing} of {} lone-surrogate eval files pass (the H05 P4 baseline: 3 literal files, S7.4_A5.js, S7.4_A6.js, 4 S7.8.5 and 2 annexB RegExp escape files){}",
            LONE_SURROGATE_EVAL.len(),
            because(&why)
        ),
    ))
}

// ---- item 3: the m2-exit reports -----------------------------------------------------------

/// The lines of an m2-exit report that item 3 reads.
#[derive(Debug, Clone)]
struct M2Report {
    host: String,
    commit: String,
    result: String,
    /// The table rows: (label, the cell of the host column).
    rows: Vec<(String, String)>,
}

/// Reads the line `- Host column: <triple>; tree at commit <sha>.` (the sha in backticks), `- Result: <text>.` and the
/// table rows `| <label> | <title> | <cell> |` of an m2-exit report (m2_exit.rs `render`).
fn m2_report(md: &str) -> Result<M2Report, String> {
    if !md.starts_with("# M2 exit check (`cargo xtask m2-exit`)") {
        return Err("not an m2-exit report (no title line)".into());
    }
    let mut host = None;
    let mut commit = None;
    let mut result = None;
    let mut rows = Vec::new();
    for l in md.lines() {
        if let Some(rest) = l.strip_prefix("- Host column: ") {
            let (h, tail) = rest.split_once(';').unwrap_or((rest, ""));
            host = Some(h.trim().to_string());
            commit = tail.split('`').nth(1).map(str::to_string);
        } else if let Some(rest) = l.strip_prefix("- Result: ") {
            result = Some(rest.trim_end_matches('.').to_string());
        } else if l.starts_with("| ") && !l.starts_with("| # ") {
            let parts: Vec<&str> = l.trim_matches('|').split('|').map(str::trim).collect();
            if parts.len() == 3 {
                rows.push((parts[0].to_string(), parts[2].to_string()));
            }
        }
    }
    Ok(M2Report {
        host: host.ok_or("no Host column line")?,
        commit: commit.ok_or("no tree commit on the Host column line")?,
        result: result.ok_or("no Result line")?,
        rows,
    })
}

fn item3(c: &Ctx, target: &str) -> Cell {
    let Some((p, r)) = c.m2.get(target) else {
        return not_given("--m2-exit", M2_CMD);
    };
    let says_holds = r.result.starts_with("every item PASS")
        || r.result.starts_with("the M2 exit holds on this host");
    // The table: the 11 rows 1-10 and D11 once each, in that order, and each cell one that
    // holds (m2_exit.rs `exit_holds`).
    let labels: Vec<&str> = r.rows.iter().map(|(l, _)| l.as_str()).collect();
    let mut why = Vec::new();
    if labels != M2_LABELS {
        why.push(format!(
            "its table rows are [{}], not the 11 rows {}",
            labels.join(", "),
            M2_LABELS.join(", ")
        ));
    }
    let not_holding: Vec<String> = r
        .rows
        .iter()
        .filter(|(_, x)| !M2_HOLD_CELLS.contains(&x.as_str()))
        .map(|(l, x)| format!("{l} {x}"))
        .collect();
    if !not_holding.is_empty() {
        why.push(format!(
            "cells that do not hold: {}",
            not_holding.join("; ")
        ));
    }
    if !says_holds {
        why.push("its result line does not say that the M2 exit holds".into());
    }
    let status = if r.rows.iter().any(|(_, x)| x.starts_with("FAIL")) {
        Status::Fail
    } else if why.is_empty() {
        Status::Pass
    } else {
        Status::Open
    };
    with_fresh(
        cell(
            status,
            format!(
                "{}: the M2 exit report of tree `{}`: {}{}",
                p.display(),
                short(&r.commit),
                r.result,
                because(&why)
            ),
        ),
        if is_full_sha(&r.commit) {
            fresh_since(&c.o.root, &r.commit, &M2_REPORT_PATHS)
        } else {
            Err(format!(
                "its tree commit {:?} is not a full commit id",
                r.commit
            ))
        },
    )
}

// ---- item 4: GC-stress ---------------------------------------------------------------------

/// The item 4 form (09:121 "nightly"): Ok(how it is set) or Err(the OPEN reason). The JSONs
/// carry no trigger event (only `made_by`), so a `schedule` trigger in ci.yml proves nothing
/// about them: only a decisions-log row of [`GC_FORM_ROWS`] that is in the log sets the form.
fn gc_form(c: &Ctx) -> Result<String, String> {
    let Some(row) = &c.o.gc_form else {
        return Err(format!(
            "form: 09:121 says nightly, no input proves a scheduled run, and no --gc-form row of {DL} sets the form"
        ));
    };
    if !c.o.gc_form_rows.contains(&row.as_str()) {
        return Err(format!(
            "form: --gc-form {row} is not a row that sets the item 4 form (the code list GC_FORM_ROWS: [{}])",
            c.o.gc_form_rows.join(", ")
        ));
    }
    let dl = read(&c.o.root.join(DL)).map_err(|e| format!("form: {e}"))?;
    let mark = format!("| {row} |");
    if dl.lines().any(|l| l.starts_with(&mark)) {
        Ok(format!("the form is set by the {DL} row {row}"))
    } else {
        Err(format!("form: --gc-form {row}: no such row in {DL}"))
    }
}

fn item4(c: &Ctx, target: &str, form: &Result<String, String>) -> Cell {
    let Some(shards) = c.gc.get(target) else {
        return not_given("--exec-gc", GC_CMD);
    };
    let root = &c.o.root;
    // The exec shape of each JSON, before the merge (merge_gc_shards reads a missing array as
    // empty).
    let on_disk: BTreeSet<&str> = match &c.files {
        Ok(f) => f.iter().map(String::as_str).collect(),
        Err(e) => {
            return cell(Status::Open, format!("the checkout cannot be read: {e}"));
        }
    };
    let shape: Vec<String> = shards
        .iter()
        .filter_map(|(p, j)| {
            exec_shape(j, &on_disk)
                .err()
                .map(|e| format!("{}: exec shape: {e}", p.display()))
        })
        .collect();
    if !shape.is_empty() {
        return cell(Status::Open, shape.join("; "));
    }
    let file = format!("test262.{target}.jit.txt");
    let expect_paths = [
        format!("expectations/{GC_SKIP}"),
        format!("expectations/{file}"),
    ];
    let expect_paths: Vec<&str> = expect_paths.iter().map(String::as_str).collect();
    if let Err(e) = same_as_head(root, &expect_paths) {
        return cell(Status::Open, e);
    }
    let whole = shards.len() == 1 && shards[0].1.get("run_paths").is_none();
    let (how, merged) = if whole {
        (
            format!("{}: one whole run", shards[0].0.display()),
            shards[0].1.clone(),
        )
    } else {
        match merge_gc_shards(root, shards) {
            Ok(m) => m,
            Err(e) => return e,
        }
    };
    let mut status = Status::Pass;
    let mut why = Vec::new();
    let num = |k: &str| merged.get(k).and_then(Json::num);
    if num("gc_stress").unwrap_or(0.0) < 1.0 {
        status = Status::Fail;
        why.push("not a GC-stress run (gc_stress 0)".into());
    }
    if num("timeout_ms").is_none_or(|t| t > 60000.0) || num("feedback_threshold") != Some(0.0) {
        status = status.max(Status::Open);
        why.push(format!(
            "not the CI form: timeout_ms {:?}, feedback_threshold {:?} (want <= 60000 and 0)",
            num("timeout_ms"),
            num("feedback_threshold")
        ));
    }
    for (p, j) in shards {
        if j.get("generational").and_then(Json::bool) != Some(true) {
            status = status.max(Status::Open);
            why.push(format!("{}: S1 is not on (generational)", p.display()));
        }
        if let Err(e) = t262_fresh(root, j) {
            status = status.max(Status::Open);
            why.push(format!("{}: stale input: {e}", p.display()));
        }
        let mut w = Vec::new();
        if build_and_checkout(c, j, &mut w) != Status::Pass {
            status = status.max(Status::Open);
            why.extend(w.into_iter().map(|x| format!("{}: {x}", p.display())));
        }
    }
    let (infra, _, _) = exec_health(&merged);
    if infra > 0 {
        status = Status::Fail;
        why.push(format!("{infra} infrastructure errors"));
    }
    if whole {
        let files = c.files.as_ref().map(Vec::len).unwrap_or(0) as u64;
        let ran = count(&merged, &["files"]).map_or(0, |(_, t)| t);
        let skipped = num("skipped").unwrap_or(0.0) as u64;
        if ran + skipped != files {
            status = status.max(Status::Open);
            why.push(format!(
                "the run ran {ran} and skipped {skipped} files, the checkout has {files}"
            ));
        }
    }
    let skip = match committed(root, GC_SKIP).and_then(|p| expectation_set(&p)) {
        Ok(s) => s,
        Err(e) => return cell(Status::Open, format!("{how}: {e}")),
    };
    let skipped: BTreeSet<String> = merged
        .get("skipped_paths")
        .and_then(Json::arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(|s| s.str().map(str::to_string))
        .collect();
    if skipped != skip {
        status = Status::Fail;
        why.push(format!(
            "the skipped tests ({}) are not the {} paths of expectations/{GC_SKIP}",
            skipped.len(),
            skip.len()
        ));
    }
    let diff = match recheck(root, &merged, &file, &skip) {
        Ok(d) => d,
        Err(e) => return cell(Status::Open, format!("{how}: {e}")),
    };
    if !diff.new.is_empty() {
        status = Status::Fail;
        why.push(format!(
            "{} new failure(s): {}",
            diff.new.len(),
            some_paths(&diff.new)
        ));
    }
    let run_text = format!(
        "{how}; {} new failures, {} listed but passing ({}), skip list {} paths, gc_stress {}",
        diff.new.len(),
        diff.stale.len(),
        diff.basis(&file),
        skip.len(),
        num("gc_stress").unwrap_or(0.0)
    );
    let (fs, ft) = match form {
        Ok(t) => (Status::Pass, t.clone()),
        Err(e) => (Status::Open, e.clone()),
    };
    cell(status.max(fs), format!("{run_text}; {ft}{}", because(&why)))
}

// ---- item 5: the fuzz records -------------------------------------------------------------

/// The OPEN reasons of the `crashes` field of the fuzz records (fuzz/scripts/record.sh always
/// writes it: an array of objects with a string `id` and `state`). `m2_exit::fuzzilli_cell`
/// reads a missing or mistyped array as no crash; m3-exit reads it as OPEN.
fn fuzz_crash_shape(fuzz: &[(PathBuf, Json)]) -> Vec<String> {
    fuzz.iter()
        .filter(|(_, j)| {
            !j.get("crashes").and_then(Json::arr).is_some_and(|a| {
                a.iter().all(|cr| {
                    cr.get("id").and_then(Json::str).is_some()
                        && cr.get("state").and_then(Json::str).is_some()
                })
            })
        })
        .map(|(p, _)| {
            format!(
                "{}: no valid crashes array (objects with a string id and state)",
                p.display()
            )
        })
        .collect()
}

// ---- the report ----------------------------------------------------------------------------

fn render(c: &Ctx, cells: Vec<Vec<Cell>>, missing: Vec<String>) -> Report {
    let o = c.o;
    let cols = targets();
    let head = git(&o.root, &["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let mut table = String::new();
    let _ = writeln!(table, "| # | M3 exit item | {} |", cols.join(" | "));
    let _ = writeln!(table, "|---|---|{}", "---|".repeat(cols.len()));
    for (i, (t, row)) in TITLES.iter().zip(&cells).enumerate() {
        let names: Vec<&str> = row.iter().map(|c| c.status.name()).collect();
        let _ = writeln!(table, "| {} | {t} | {} |", i + 1, names.join(" | "));
    }
    let all = cells.iter().flatten().all(|c| c.status == Status::Pass);
    let mut md = String::from("# M3 exit check (`cargo xtask m3-exit`)\n\n");
    let _ = writeln!(
        md,
        "- Items: docs/plan/09-milestones.md section 2.2, M3 exit 1-6; one column per tier-1 target."
    );
    let _ = writeln!(
        md,
        "- Tree at commit `{head}`; test262 pin `{}`.",
        c.pin.as_deref().unwrap_or("unknown")
    );
    let _ = writeln!(
        md,
        "- Result: {}.\n",
        if all {
            "every cell PASS: the M3 exit holds on all 4 targets"
        } else {
            "not every cell is PASS: the M3 exit does not hold yet"
        }
    );
    md.push_str(&table);
    md.push_str("\n## Evidence\n");
    for (i, (t, row)) in TITLES.iter().zip(&cells).enumerate() {
        let _ = writeln!(md, "\n### {}. {t}\n", i + 1);
        for (col, c) in cols.iter().zip(row) {
            let _ = writeln!(md, "- {col} {}: {}", c.status.name(), c.evidence);
        }
    }
    md.push_str("\n## Missing inputs\n\n");
    if missing.is_empty() {
        md.push_str("None.\n");
    }
    for m in &missing {
        let _ = writeln!(md, "- {m}");
    }
    Report {
        table,
        markdown: md,
        cells,
        missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    const PIN: &str = "d53ebc8b1931d9f1541e43d59650776e4b766248";
    const MAC: &str = "aarch64-apple-darwin";

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn git_in(root: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "user.name=m3-exit test",
                "-c",
                "user.email=m3-exit@test.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    struct Repo {
        root: PathBuf,
        head: String,
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// The 40 test files of the scratch checkout: 11 lone-surrogate files (2 under staging),
    /// 7 language files, 10 intl402 files (4 tagged Temporal), 10 built-ins/Temporal files (all
    /// tagged Temporal), 2 more staging files (1 tagged decorators).
    fn test_files() -> Vec<(String, Vec<&'static str>)> {
        let mut v: Vec<(String, Vec<&str>)> = LONE_SURROGATE_EVAL
            .iter()
            .map(|f| (f.to_string(), vec![]))
            .collect();
        v.extend((0..7).map(|i| (format!("test/language/l{i}.js"), vec![])));
        v.extend((0..10).map(|i| {
            let f = if i < 4 { vec![TEMPORAL] } else { vec!["Intl"] };
            (format!("test/intl402/i{i}.js"), f)
        }));
        v.extend((0..10).map(|i| (format!("test/built-ins/Temporal/t{i}.js"), vec![TEMPORAL])));
        v.push(("test/staging/s0.js".into(), vec![]));
        v.push(("test/staging/s1.js".into(), vec!["decorators"]));
        v
    }

    fn repo(name: &str) -> Repo {
        let root = std::env::temp_dir().join(format!("ep9-m3-exit-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        git_in(&root, &["init", "-q"]);
        for p in [
            "crates/ep9_vm/src/lib.rs",
            "tools/bench/README.md",
            "tools/test262/src/main.rs",
            "expectations/jetstream-m2.txt",
            "third_party/bench-jetstream.commit",
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            "third_party/regress.commit",
            "third_party/patches/regress/0001.patch",
            "third_party/icu4x.commit",
            "third_party/patches/icu4x/0001.patch",
            "third_party/oxc.commit",
            "third_party/patches/oxc/0001.patch",
        ] {
            write(&root, p, "x\n");
        }
        write(&root, "third_party/test262.commit", &format!("{PIN}\n"));
        for t in targets() {
            write(
                &root,
                &format!("expectations/test262.{t}.jit.txt"),
                "# header\ntest/language/l0.js\n",
            );
        }
        write(
            &root,
            "expectations/test262-gc-skip.txt",
            "# skip\ntest/language/comments/S7.4_A5.js\n",
        );
        write(
            &root,
            DL,
            "| Row | Decision |\n|---|---|\n| M3X-GC-FORM | each line push counts |\n",
        );
        write(&root, ".gitignore", "/third_party/test262/\n/inputs/\n");
        git_in(&root, &["add", "-A"]);
        git_in(&root, &["commit", "-q", "-m", "base"]);
        for (f, _) in test_files() {
            write(&root, &format!("third_party/test262/{f}"), "//\n");
        }
        let head = git_in(&root, &["rev-parse", "HEAD"]);
        Repo { root, head }
    }

    fn strings(v: &[String]) -> String {
        let q: Vec<String> = v.iter().map(|s| format!("{s:?}")).collect();
        format!("[{}]", q.join(","))
    }

    /// An exec JSON of `target` at `commit`: the `fail` paths fail, the `skip` paths are
    /// skipped, every other file of the checkout passes.
    fn exec_json(r: &Repo, target: &str, fail: &[&str], skip: &[&str], gc: Option<&str>) -> String {
        let total = test_files().len() - skip.len();
        let results: Vec<String> = fail
            .iter()
            .map(|p| {
                format!("{{\"path\":\"{p}\",\"status\":\"fail\",\"cause\":\"x\",\"detail\":\"\"}}")
            })
            .collect();
        let skip_paths: Vec<String> = skip.iter().map(|s| s.to_string()).collect();
        let expect = r
            .root
            .join(format!("expectations/test262.{target}.jit.txt"))
            .display()
            .to_string();
        format!(
            "{{\"command\":\"exec\",\"mode\":\"jit\",\"preset\":\"jit\",\"features\":[\"jit\"],\"feedback\":\"full\",\
             \"target\":\"{target}\",\"commit\":\"{}\",\"dirty\":false,\"made_by\":\"host:test\",\
             \"runner_commit\":\"{}\",\"runner_dirty\":false,\
             \"runner_forks\":\"regress=pinned icu4x=pinned oxc=pinned\",\
             \"test262_head\":\"{PIN}\",\"test262_head_end\":\"{PIN}\",\"test262_dirty\":false,\
             \"timeout_ms\":{},\"gc_stress\":{},\"feedback_threshold\":{},\"skipped\":{},\"skipped_paths\":{},\
             \"generational\":true,\"files\":{{\"passed\":{},\"total\":{total}}},\
             \"results\":[{}],\"expectations\":{{\"file\":{expect:?},\"new_failures\":[],\"now_passing\":[]}}}}",
            r.head,
            r.head,
            if gc.is_some() { 60000 } else { 20000 },
            if gc.is_some() { 1 } else { 0 },
            if gc.is_some() { 0 } else { 2 },
            skip.len(),
            strings(&skip_paths),
            total - fail.len(),
            results.join(",")
        )
    }

    fn input(r: &Repo, name: &str, text: &str) -> PathBuf {
        let p = r.root.join("inputs").join(name);
        write(&r.root, &format!("inputs/{name}"), text);
        p
    }

    /// The provenance fields of an index made at `r.head` from the clean pinned checkout (as
    /// index.rs writes them).
    fn index_provenance(r: &Repo) -> String {
        format!(
            "\"commit\":\"{}\",\"dirty\":false,\"commit_source\":\"git\",\"made_by\":\"host:test\",\
             \"runner_commit\":\"{}\",\"runner_dirty\":false,\
             \"runner_forks\":\"regress=pinned icu4x=pinned oxc=pinned\",\
             \"test262_head\":\"{PIN}\",\"test262_head_end\":\"{PIN}\",\"test262_dirty\":false",
            r.head, r.head
        )
    }

    fn index_json(r: &Repo) -> PathBuf {
        let tests: Vec<String> = test_files()
            .iter()
            .map(|(f, feats)| {
                let fs: Vec<String> = feats.iter().map(|s| s.to_string()).collect();
                format!("{{\"path\":\"{f}\",\"features\":{}}}", strings(&fs))
            })
            .collect();
        input(
            r,
            "index.json",
            &format!(
                "{{\"test262\":\"x\",{},\"count\":{},\"errors\":0,\"tests\":[{}]}}",
                index_provenance(r),
                tests.len(),
                tests.join(",\n")
            ),
        )
    }

    /// An m2-exit report with the 11 rows 1-10 and D11, every cell `cell`.
    fn m2_md(host: &str, commit: &str, result: &str, cell: &str) -> String {
        let rows: String = M2_LABELS
            .iter()
            .map(|l| format!("| {l} | item {l} | {cell} |\n"))
            .collect();
        format!(
            "# M2 exit check (`cargo xtask m2-exit`)\n\n- Items: x.\n- Host column: {host}; tree at commit `{commit}`.\n- Result: {result}.\n\n| # | M2 exit item | {host} |\n|---|---|---|\n{rows}"
        )
    }

    fn fuzz_json(r: &Repo, hours: u64) -> String {
        format!(
            "{{\"schema\":\"ep9-fuzz/v1\",\"tool\":\"fuzzilli\",\"campaign\":\"c{hours}\",\"target\":\"ep9\",\"commit\":\"{}\",\"dirty\":false,\"cpu_hours\":{hours},\"seconds\":{},\"workers\":32,\"child_seconds\":{},\"counted\":true,\"crashes\":[]}}",
            r.head,
            hours * 3600,
            hours * 3600
        )
    }

    fn opts(r: &Repo, extra: &[String]) -> Options {
        let mut a: Vec<String> = vec!["--out".into(), r.root.join("out.md").display().to_string()];
        a.extend(extra.iter().cloned());
        parse_args(&a, r.root.clone()).unwrap()
    }

    /// The test-only list of rows that set the item 4 form (the code list is empty).
    const TEST_FORM_ROWS: &[&str] = &["M3X-GC-FORM"];

    /// [`opts`] with [`TEST_FORM_ROWS`] as the form rows.
    fn opts_form(r: &Repo, extra: &[String]) -> Options {
        Options {
            gc_form_rows: TEST_FORM_ROWS,
            ..opts(r, extra)
        }
    }

    fn arg(flag: &str, p: &Path) -> [String; 2] {
        [flag.to_string(), p.display().to_string()]
    }

    #[test]
    fn usage_errors() {
        let root = PathBuf::from("/nonexistent");
        assert!(parse_args(&[], root.clone()).unwrap_err().contains("--out"));
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(parse_args(&a(&["--out", "x", "--bogus"]), root.clone()).is_err());
        let over = format!("5/4@{PIN}");
        for bad in ["3/2@x", "1/0@x", "1@x", over.as_str(), "a/b@x"] {
            assert!(
                parse_args(&a(&["--out", "x", "--sm-intl402", bad]), root.clone()).is_err(),
                "{bad}"
            );
        }
        let o = parse_args(
            &a(&["--out", "x", "--sm-intl402", &format!("3/4@{PIN}")]),
            root,
        )
        .unwrap();
        assert_eq!(
            o.sm_intl402,
            Some(SmRate {
                passed: 3,
                total: 4,
                commit: PIN.into()
            })
        );
    }

    #[test]
    fn no_input_is_not_run_and_never_pass() {
        let r = repo("empty");
        let rep = run(&opts(&r, &[])).unwrap();
        assert_eq!(rep.cells.len(), 6);
        for row in &rep.cells {
            assert_eq!(row.len(), 4);
            for c in row {
                assert_eq!(c.status, Status::NotRun, "{}", c.evidence);
            }
        }
        // 3 per target, index, SM rate, fuzz.
        assert_eq!(rep.missing.len(), 15, "{:?}", rep.missing);
        assert!(rep.table.starts_with(
            "| # | M3 exit item | aarch64-apple-darwin | x86_64-unknown-linux-gnu | aarch64-unknown-linux-gnu | x86_64-pc-windows-msvc |"
        ));
    }

    #[test]
    fn item1_line_and_item6() {
        let r = repo("item1");
        // 39 of 40 pass = 97.5% (line 39 files).
        let one = input(
            &r,
            "e1.json",
            &exec_json(&r, MAC, &["test/language/l0.js"], &[], None),
        );
        let rep = run(&opts(&r, &arg("--exec", &one))).unwrap();
        assert_eq!(
            rep.cells[0][0].status,
            Status::Pass,
            "{}",
            rep.cells[0][0].evidence
        );
        assert!(
            rep.cells[0][0]
                .evidence
                .contains("39 / 40 = 97.50% (>= 97.5%: 39 files)")
        );
        assert!(
            rep.cells[0][0]
                .evidence
                .contains("the strict reading needs --index")
        );
        assert_eq!(
            rep.cells[5][0].status,
            Status::Pass,
            "{}",
            rep.cells[5][0].evidence
        );
        assert!(
            rep.cells[5][0].evidence.contains("11 of 11"),
            "{}",
            rep.cells[5][0].evidence
        );
        // The decided G1 reading is named in the item 1 line.
        assert!(rep.cells[0][0].evidence.contains(G1_READING));
        assert!(
            rep.cells[0][0]
                .evidence
                .contains("OL M6-ORCH-2267; DL row pending")
        );
        // Other columns stay NOT-RUN.
        assert_eq!(rep.cells[0][1].status, Status::NotRun);
        // 38 of 40 = 95%: FAIL; a lone-surrogate file fails: item 6 FAIL.
        let two = input(
            &r,
            "e2.json",
            &exec_json(
                &r,
                MAC,
                &["test/language/l0.js", "test/language/comments/S7.4_A5.js"],
                &[],
                None,
            ),
        );
        let rep = run(&opts(&r, &arg("--exec", &two))).unwrap();
        assert_eq!(rep.cells[0][0].status, Status::Fail);
        assert_eq!(rep.cells[5][0].status, Status::Fail);
        assert!(rep.cells[5][0].evidence.contains("S7.4_A5.js"));
        // A run that skipped a file is not the full suite (and G1 counts it as a failure).
        let sk = input(
            &r,
            "e3.json",
            &exec_json(
                &r,
                MAC,
                &["test/language/l0.js"],
                &["test/language/l1.js"],
                None,
            ),
        );
        let rep = run(&opts(&r, &arg("--exec", &sk))).unwrap();
        assert_eq!(
            rep.cells[0][0].status,
            Status::Fail,
            "{}",
            rep.cells[0][0].evidence
        );
    }

    #[test]
    fn item1_input_checks() {
        let r = repo("checks");
        let base = exec_json(&r, MAC, &[], &[], None);
        let case = |name: &str, text: String| {
            let p = input(&r, name, &text);
            run(&opts(&r, &arg("--exec", &p))).unwrap().cells[0][0].clone()
        };
        let c = case("ok.json", base.clone());
        assert_eq!(c.status, Status::Pass, "{}", c.evidence);
        assert!(c.evidence.contains("fresh: this tree (HEAD)"));
        let c = case(
            "preset.json",
            base.replace("\"preset\":\"jit\"", "\"preset\":\"jitless\""),
        );
        assert_eq!(c.status, Status::Open);
        assert!(c.evidence.contains("preset jitless"));
        let c = case(
            "pin.json",
            base.replace(
                &format!("\"test262_head\":\"{PIN}\""),
                "\"test262_head\":\"0000000000000000000000000000000000000000\"",
            ),
        );
        assert_eq!(c.status, Status::Open);
        assert!(c.evidence.contains("provenance"));
        let c = case(
            "dirty.json",
            base.replace("\"dirty\":false", "\"dirty\":true"),
        );
        assert_eq!(c.status, Status::Open);
        assert!(c.evidence.contains("stale input"));
        let c = case("forks.json", base.replace("oxc=pinned", "oxc=stale"));
        assert_eq!(c.status, Status::Open);
        let c = case(
            "count.json",
            base.replace(",\"total\":40}", ",\"total\":39}"),
        );
        assert_eq!(c.status, Status::Fail, "{}", c.evidence);
        let c = case(
            "filtered.json",
            base.replace("\"generational\"", "\"run_paths\":[],\"generational\""),
        );
        assert_eq!(c.status, Status::Open);
        let c = case(
            "gc.json",
            base.replace("\"gc_stress\":0", "\"gc_stress\":1"),
        );
        assert_eq!(c.status, Status::Fail);
        // A second run of one target is a usage error.
        let a = input(&r, "a.json", &base);
        let b = input(&r, "b.json", &base);
        let mut x = arg("--exec", &a).to_vec();
        x.extend(arg("--exec", &b));
        assert!(run(&opts(&r, &x)).unwrap_err().contains("two runs"));
    }

    /// A1 EVAL-LAZY, F3: items 1 and 4 read a run in the default `--lazy-eval` mode of its engine
    /// only. The words are the runner's; no case depends on which one is the default.
    #[test]
    fn a_run_in_another_lazy_eval_mode_is_open() {
        let r = repo("lazy-eval");
        let with = |base: &str, fields: &str| {
            base.replace("\"skipped\":", &format!("{fields}\"skipped\":"))
        };
        let both = |run: &str, default: &str| {
            format!("\"lazy_eval\":\"{run}\",\"lazy_eval_default\":\"{default}\",")
        };
        let cases = [
            ("old", String::new(), None),
            ("on", both("on", "on"), None),
            ("off", both("off", "off"), None),
            (
                "force",
                both("force", "on"),
                Some("lazy_eval force, its engine's default is on"),
            ),
            (
                "other",
                both("on", "off"),
                Some("lazy_eval on, its engine's default is off"),
            ),
            (
                "no-default",
                "\"lazy_eval\":\"on\",".into(),
                Some("default is missing"),
            ),
            (
                "no-mode",
                "\"lazy_eval_default\":\"on\",".into(),
                Some("lazy_eval missing"),
            ),
            (
                "number",
                "\"lazy_eval\":1,\"lazy_eval_default\":1,".into(),
                Some("not a string"),
            ),
        ];
        let exec = exec_json(&r, MAC, &[], &[], None);
        let skip = ["test/language/comments/S7.4_A5.js"];
        let gc = exec_json(&r, MAC, &["test/language/l0.js"], &skip, Some("gc"));
        for (name, fields, want) in cases {
            let p = input(&r, &format!("{name}.json"), &with(&exec, &fields));
            let c = run(&opts(&r, &arg("--exec", &p))).unwrap().cells[0][0].clone();
            let g = input(&r, &format!("{name}-gc.json"), &with(&gc, &fields));
            let mut a = arg("--exec-gc", &g).to_vec();
            a.extend(["--gc-form".into(), "M3X-GC-FORM".into()]);
            let g = run(&opts_form(&r, &a)).unwrap().cells[3][0].clone();
            match want {
                None => {
                    assert_eq!(c.status, Status::Pass, "{name}: {}", c.evidence);
                    assert_eq!(g.status, Status::Pass, "{name}: {}", g.evidence);
                }
                Some(text) => {
                    assert_eq!(c.status, Status::Open, "{name}: {}", c.evidence);
                    assert!(c.evidence.contains(text), "{name}: {}", c.evidence);
                    assert_eq!(g.status, Status::Open, "{name}: {}", g.evidence);
                    assert!(g.evidence.contains(text), "{name}: {}", g.evidence);
                }
            }
        }
    }

    #[test]
    fn item2_intl402_and_temporal() {
        let r = repo("item2");
        // 1 Temporal file of 14 fails: 13 / 14 = 92.9% < 97%. intl402 9 / 10.
        let e = input(
            &r,
            "e.json",
            &exec_json(&r, MAC, &["test/intl402/i0.js"], &[], None),
        );
        let ix = index_json(&r);
        let mut a = arg("--exec", &e).to_vec();
        a.extend(arg("--index", &ix));
        // No SM rate: OPEN, never PASS.
        let rep = run(&opts(&r, &a)).unwrap();
        let c = &rep.cells[1][0];
        assert_eq!(c.status, Status::Fail, "{}", c.evidence);
        assert!(c.evidence.contains("no SpiderMonkey rate"));
        assert!(c.evidence.contains("Temporal (feature tag) 13 / 14"));
        // The strict reading of item 1 drops the 2 staging files (one N3-tagged).
        assert!(
            rep.cells[0][0]
                .evidence
                .contains("with every staging and N3-tagged file counted as a failure, 35 / 40")
        );
        // All Temporal pass; SM rate of another commit: OPEN.
        let e = input(
            &r,
            "e2.json",
            &exec_json(&r, MAC, &["test/intl402/i9.js"], &[], None),
        );
        let mut b = arg("--exec", &e).to_vec();
        b.extend(arg("--index", &ix));
        let mut other = b.clone();
        other.extend(["--sm-intl402".into(), format!("9/10@{}", "1".repeat(40))]);
        let c = run(&opts(&r, &other)).unwrap().cells[1][0].clone();
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("not the pin"));
        // SM rate at the pin: 9 / 10 >= 9 / 10 PASS; >= 10 / 10 FAIL.
        let mut same = b.clone();
        same.extend(["--sm-intl402".into(), format!("9/10@{PIN}")]);
        let c = run(&opts(&r, &same)).unwrap().cells[1][0].clone();
        assert_eq!(c.status, Status::Pass, "{}", c.evidence);
        let mut high = b.clone();
        high.extend(["--sm-intl402".into(), format!("10/10@{PIN}")]);
        assert_eq!(
            run(&opts(&r, &high)).unwrap().cells[1][0].status,
            Status::Fail
        );
        // An index of another checkout: OPEN.
        let bad = input(
            &r,
            "bad-index.json",
            "{\"count\":1,\"errors\":0,\"tests\":[{\"path\":\"test/x.js\",\"features\":[]}]}",
        );
        let mut c2 = arg("--exec", &e).to_vec();
        c2.extend(arg("--index", &bad));
        c2.extend(["--sm-intl402".into(), format!("9/10@{PIN}")]);
        let c = run(&opts(&r, &c2)).unwrap().cells[1][0].clone();
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("another checkout"));
    }

    #[test]
    fn item3_m2_reports() {
        let r = repo("item3");
        let case = |name: &str, md: String| {
            let p = input(&r, name, &md);
            run(&opts(&r, &arg("--m2-exit", &p))).unwrap().cells[2][0].clone()
        };
        let c = case(
            "h.md",
            m2_md(
                MAC,
                &r.head,
                "every item PASS (N/A cells are by design): the M2 exit holds on this host",
                "PASS",
            ),
        );
        assert_eq!(c.status, Status::Pass, "{}", c.evidence);
        let c = case(
            "f.md",
            m2_md(MAC, &r.head, "not every cell is PASS", "FAIL"),
        );
        assert_eq!(c.status, Status::Fail);
        let c = case(
            "o.md",
            m2_md(MAC, &r.head, "not every cell is PASS", "NOT-RUN"),
        );
        assert_eq!(c.status, Status::Open);
        // A report of a tree whose crates changed since: OPEN.
        let old = r.head.clone();
        write(&r.root, "crates/ep9_vm/src/lib.rs", "y\n");
        git_in(&r.root, &["commit", "-q", "-am", "change"]);
        let c = case(
            "s.md",
            m2_md(
                MAC,
                &old,
                "the M2 exit holds on this host by the host-cell rule (V13-D37)",
                "PASS",
            ),
        );
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("stale input"));
        assert!(m2_report("# other\n").is_err());
    }

    #[test]
    fn item4_gc_stress() {
        let r = repo("item4");
        let skip = ["test/language/comments/S7.4_A5.js"];
        let gc = input(
            &r,
            "gc.json",
            &exec_json(&r, MAC, &["test/language/l0.js"], &skip, Some("gc")),
        );
        // 0 new, but no nightly form: OPEN.
        let c = run(&opts(&r, &arg("--exec-gc", &gc))).unwrap().cells[3][0].clone();
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("0 new failures"));
        assert!(c.evidence.contains("no input proves a scheduled run"));
        // With a DL row of the form list: PASS.
        let mut a = arg("--exec-gc", &gc).to_vec();
        a.extend(["--gc-form".into(), "M3X-GC-FORM".into()]);
        let c = run(&opts_form(&r, &a)).unwrap().cells[3][0].clone();
        assert_eq!(c.status, Status::Pass, "{}", c.evidence);
        // A row of the list that is not in the DL: OPEN.
        let rows: &'static [&'static str] = &["NO-SUCH-ROW"];
        let mut b = arg("--exec-gc", &gc).to_vec();
        b.extend(["--gc-form".into(), "NO-SUCH-ROW".into()]);
        let o = Options {
            gc_form_rows: rows,
            ..opts(&r, &b)
        };
        assert_eq!(run(&o).unwrap().cells[3][0].status, Status::Open);
        // A new failure: FAIL.
        let bad = input(
            &r,
            "gc-new.json",
            &exec_json(
                &r,
                MAC,
                &["test/language/l0.js", "test/language/l1.js"],
                &skip,
                Some("gc"),
            ),
        );
        let mut x = arg("--exec-gc", &bad).to_vec();
        x.extend(["--gc-form".into(), "M3X-GC-FORM".into()]);
        let c = run(&opts_form(&r, &x)).unwrap().cells[3][0].clone();
        assert_eq!(c.status, Status::Fail);
        assert!(c.evidence.contains("test/language/l1.js"));
        // Another skip set: FAIL.
        let other = input(
            &r,
            "gc-skip.json",
            &exec_json(&r, MAC, &["test/language/l0.js"], &[], Some("gc")),
        );
        let mut y = arg("--exec-gc", &other).to_vec();
        y.extend(["--gc-form".into(), "M3X-GC-FORM".into()]);
        assert_eq!(
            run(&opts_form(&r, &y)).unwrap().cells[3][0].status,
            Status::Fail
        );
    }

    #[test]
    fn item5_fuzz_needs_2000_hours() {
        let r = repo("item5");
        let f1 = input(&r, "f1.json", &fuzz_json(&r, 1500));
        let c = run(&opts(&r, &arg("--fuzz", &f1))).unwrap().cells[4].clone();
        assert!(
            c.iter().all(|x| x.status == Status::Open),
            "{}",
            c[0].evidence
        );
        assert!(c[0].evidence.contains("1500.0 / 2000 CPU-h"));
        let f2 = input(&r, "f2.json", &fuzz_json(&r, 500));
        let mut a = arg("--fuzz", &f1).to_vec();
        a.extend(arg("--fuzz", &f2));
        let c = run(&opts(&r, &a)).unwrap().cells[4].clone();
        assert!(
            c.iter().all(|x| x.status == Status::Pass),
            "{}",
            c[0].evidence
        );
    }

    #[test]
    fn all_pass_on_four_targets() {
        let r = repo("all");
        let mut a = Vec::new();
        let skip = ["test/language/comments/S7.4_A5.js"];
        for t in targets() {
            let e = input(
                &r,
                &format!("e-{t}.json"),
                &exec_json(&r, t, &["test/language/l0.js"], &[], None),
            );
            let g = input(
                &r,
                &format!("g-{t}.json"),
                &exec_json(&r, t, &["test/language/l0.js"], &skip, Some("gc")),
            );
            let m = input(
                &r,
                &format!("m-{t}.md"),
                &m2_md(
                    t,
                    &r.head,
                    "every item PASS (N/A cells are by design): the M2 exit holds on this host",
                    "PASS",
                ),
            );
            a.extend(arg("--exec", &e));
            a.extend(arg("--exec-gc", &g));
            a.extend(arg("--m2-exit", &m));
        }
        a.extend(arg("--index", &index_json(&r)));
        a.extend(["--sm-intl402".into(), format!("9/10@{PIN}")]);
        a.extend(["--gc-form".into(), "M3X-GC-FORM".into()]);
        a.extend(arg("--fuzz", &input(&r, "f.json", &fuzz_json(&r, 2000))));
        let rep = run(&opts_form(&r, &a)).unwrap();
        for (i, row) in rep.cells.iter().enumerate() {
            for (t, c) in targets().iter().zip(row) {
                assert_eq!(c.status, Status::Pass, "item {} {t}: {}", i + 1, c.evidence);
            }
        }
        assert!(rep.missing.is_empty(), "{:?}", rep.missing);
        assert!(
            rep.markdown
                .contains("every cell PASS: the M3 exit holds on all 4 targets")
        );
        assert!(rep.markdown.contains(&format!("test262 pin `{PIN}`")));
    }

    // ---- Codex round 1 fixes: each bad input reads OPEN (or FAIL), never PASS -----------

    /// Item 1 cell of one exec JSON text.
    fn item1_of(r: &Repo, name: &str, text: &str) -> Cell {
        let p = input(r, name, text);
        run(&opts(r, &arg("--exec", &p))).unwrap().cells[0][0].clone()
    }

    #[test]
    fn fix2_runner_commit_and_dirty() {
        let r = repo("fix2");
        let base = exec_json(&r, MAC, &[], &[], None);
        assert_eq!(item1_of(&r, "ok.json", &base).status, Status::Pass);
        let rc = format!("\"runner_commit\":\"{}\",", r.head);
        let other = format!("\"runner_commit\":\"{}\",", "1".repeat(40));
        for (name, text, want) in [
            (
                "no-rc.json",
                base.replace(&rc, ""),
                "no runner build commit",
            ),
            (
                "other-rc.json",
                base.replace(&rc, &other),
                "the runner was built at",
            ),
            (
                "short-rc.json",
                base.replace(&rc, "\"runner_commit\":\"abc\","),
                "not a commit id",
            ),
            (
                "dirty-rc.json",
                base.replace("\"runner_dirty\":false", "\"runner_dirty\":true"),
                "uncommitted changes (runner_dirty)",
            ),
            (
                "no-rd.json",
                base.replace("\"runner_dirty\":false,", ""),
                "no runner dirty flag",
            ),
        ] {
            let c = item1_of(&r, name, &text);
            assert_eq!(c.status, Status::Open, "{name}: {}", c.evidence);
            assert!(c.evidence.contains(want), "{name}: {}", c.evidence);
        }
        // A GC-stress JSON with a dirty runner: item 4 OPEN.
        let skip = ["test/language/comments/S7.4_A5.js"];
        let gc = exec_json(&r, MAC, &["test/language/l0.js"], &skip, Some("gc"))
            .replace("\"runner_dirty\":false", "\"runner_dirty\":true");
        let mut a = arg("--exec-gc", &input(&r, "gc.json", &gc)).to_vec();
        a.extend(["--gc-form".into(), "M3X-GC-FORM".into()]);
        let c = run(&opts_form(&r, &a)).unwrap().cells[3][0].clone();
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("runner_dirty"), "{}", c.evidence);
    }

    #[test]
    fn fix3_exec_shape() {
        let r = repo("fix3");
        let l0 = "test/language/l0.js";
        let base = exec_json(&r, MAC, &[l0], &[], None);
        assert_eq!(item1_of(&r, "ok.json", &base).status, Status::Pass);
        let row =
            format!("{{\"path\":\"{l0}\",\"status\":\"fail\",\"cause\":\"x\",\"detail\":\"\"}}");
        let cases = [
            // No results array: the not-pass set would be empty and the rate 100%.
            ("no-results.json", base.replace(&format!("\"results\":[{row}],"), "")),
            ("results-obj.json", base.replace(&format!("[{row}]"), "{}")),
            (
                "no-path.json",
                base.replace(&format!("\"path\":\"{l0}\","), ""),
            ),
            (
                "pass-row.json",
                base.replace("\"status\":\"fail\"", "\"status\":\"pass\""),
            ),
            ("dup.json", base.replace(&row, &format!("{row},{row}"))),
            (
                "foreign.json",
                base.replace(&format!("\"path\":\"{l0}\""), "\"path\":\"test/x/no.js\""),
            ),
            // files.passed says every file passed, but one result does not.
            (
                "passed.json",
                base.replace("\"passed\":39,", "\"passed\":40,"),
            ),
            ("no-passed.json", base.replace("\"passed\":39,", "")),
            (
                "skip-count.json",
                base.replace("\"skipped\":0,", "\"skipped\":1,"),
            ),
            (
                "skip-dup.json",
                base.replace(
                    "\"skipped\":0,\"skipped_paths\":[]",
                    "\"skipped\":2,\"skipped_paths\":[\"test/language/l1.js\",\"test/language/l1.js\"]",
                ),
            ),
            (
                "no-skip-paths.json",
                base.replace("\"skipped_paths\":[],", ""),
            ),
        ];
        for (name, text) in &cases {
            assert_ne!(*text, base, "{name}: the case changed nothing");
            let c = item1_of(&r, name, text);
            assert_ne!(c.status, Status::Pass, "{name}: {}", c.evidence);
            assert!(c.status >= Status::Open, "{name}: {}", c.evidence);
        }
        let c = item1_of(&r, "no-results2.json", &cases[0].1);
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(
            c.evidence.contains("exec shape: no \"results\" array"),
            "{}",
            c.evidence
        );
        // A GC-stress JSON with no results array: item 4 OPEN before the merge.
        let skip = ["test/language/comments/S7.4_A5.js"];
        let gc = exec_json(&r, MAC, &[l0], &skip, Some("gc"));
        let gc = gc.replace(&format!("\"results\":[{row}],"), "");
        let mut a = arg("--exec-gc", &input(&r, "gc.json", &gc)).to_vec();
        a.extend(["--gc-form".into(), "M3X-GC-FORM".into()]);
        let c = run(&opts_form(&r, &a)).unwrap().cells[3][0].clone();
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("exec shape"), "{}", c.evidence);
    }

    #[test]
    fn fix4_gc_form_needs_a_listed_row() {
        let r = repo("fix4");
        let skip = ["test/language/comments/S7.4_A5.js"];
        let gc = input(
            &r,
            "gc.json",
            &exec_json(&r, MAC, &["test/language/l0.js"], &skip, Some("gc")),
        );
        // The code list is empty: a DL row (D1, the parser decision, or the test row) is OPEN.
        assert!(GC_FORM_ROWS.is_empty());
        write(
            &r.root,
            DL,
            "| D1 | parser |\n| M3X-GC-FORM | each line push counts |\n",
        );
        for row in ["D1", "M3X-GC-FORM"] {
            let mut a = arg("--exec-gc", &gc).to_vec();
            a.extend(["--gc-form".into(), row.into()]);
            let c = run(&opts(&r, &a)).unwrap().cells[3][0].clone();
            assert_eq!(c.status, Status::Open, "{row}: {}", c.evidence);
            assert!(c.evidence.contains("GC_FORM_ROWS"), "{}", c.evidence);
        }
        // A schedule trigger in ci.yml sets nothing.
        write(
            &r.root,
            ".github/workflows/ci.yml",
            "on:\n  schedule:\n    - cron: \"17 19 * * *\"\n",
        );
        let c = run(&opts(&r, &arg("--exec-gc", &gc))).unwrap().cells[3][0].clone();
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
    }

    #[test]
    fn fix5_m2_report_table() {
        let r = repo("fix5");
        let holds = "the M2 exit holds on this host by the host-cell rule (V13-D37): every other item PASS or N/A";
        let case = |name: &str, md: String| {
            let p = input(&r, name, &md);
            run(&opts(&r, &arg("--m2-exit", &p))).unwrap().cells[2][0].clone()
        };
        for cell in &M2_HOLD_CELLS[2..] {
            let c = case("above.md", m2_md(MAC, &r.head, holds, cell));
            assert_eq!(c.status, Status::Pass, "{cell}: {}", c.evidence);
        }
        // A holding result line does not make other cells hold.
        let c = case(
            "noagree.md",
            m2_md(MAC, &r.head, holds, "MARGINAL: NO AGREEMENT"),
        );
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        let c = case("notrun.md", m2_md(MAC, &r.head, holds, "NOT-RUN"));
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        let c = case(
            "failside.md",
            m2_md(MAC, &r.head, holds, "FAIL-SIDE (no gate host): AGREE below"),
        );
        assert_eq!(c.status, Status::Fail, "{}", c.evidence);
        // A row missing, or a row twice: OPEN.
        let full = m2_md(MAC, &r.head, holds, "PASS");
        let c = case("short.md", full.replace("| D11 | item D11 | PASS |\n", ""));
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("not the 11 rows"), "{}", c.evidence);
        let c = case(
            "twice.md",
            full.replace(
                "| 3 | item 3 | PASS |\n",
                "| 3 | item 3 | PASS |\n| 3 | item 3 | PASS |\n",
            ),
        );
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        // PASS cells but a result line that does not hold: OPEN.
        let c = case(
            "result.md",
            m2_md(MAC, &r.head, "not every cell is PASS", "PASS"),
        );
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        // Stale by a path outside the m2 FRESH_PATHS: tools/test262, then the JetStream list.
        for path in ["tools/test262/src/main.rs", "expectations/jetstream-m2.txt"] {
            let old = git_in(&r.root, &["rev-parse", "HEAD"]);
            write(&r.root, path, "changed\n");
            git_in(&r.root, &["commit", "-q", "-am", path]);
            let c = case("stale.md", m2_md(MAC, &old, holds, "PASS"));
            assert_eq!(c.status, Status::Open, "{path}: {}", c.evidence);
            assert!(c.evidence.contains("stale input"), "{}", c.evidence);
        }
        // The 15 paths: T262_PATHS and the 2 JetStream inputs.
        assert_eq!(M2_REPORT_PATHS[..13], T262_PATHS[..]);
        assert_eq!(
            M2_REPORT_PATHS[13..],
            [
                "expectations/jetstream-m2.txt",
                "third_party/bench-jetstream.commit"
            ]
        );
    }

    #[test]
    fn fix6_lone_surrogate_list_is_the_p4_baseline() {
        let probe =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/ep9_frontend/src/probe.rs");
        let text = std::fs::read_to_string(&probe).unwrap();
        assert_eq!(LONE_SURROGATE_EVAL.len(), 11);
        // Both ways: the quoted paths of the 2 reviewed lists of probe.rs (`literal` and
        // `generated`, after `let review =`) are the 11 paths of LONE_SURROGATE_EVAL, so a change
        // of the P4 list there fails here too.
        let after_review = &text[text
            .find("let review =")
            .expect("probe.rs: no `let review =`")..];
        let quoted = |name: &str| -> Vec<String> {
            let at = after_review
                .find(&format!("{name},"))
                .unwrap_or_else(|| panic!("probe.rs: no `{name},` list"));
            let list = &after_review[at..];
            let list = &list[..list.find(']').expect("probe.rs: an open list")];
            list.split('"')
                .skip(1)
                .step_by(2)
                .map(str::to_string)
                .collect()
        };
        let mut probe_paths = quoted("literal");
        probe_paths.extend(quoted("generated"));
        assert_eq!(probe_paths.len(), 11, "{probe_paths:?}");
        let probe_set: BTreeSet<&str> = probe_paths.iter().map(String::as_str).collect();
        let m3_set: BTreeSet<&str> = LONE_SURROGATE_EVAL
            .iter()
            .map(|f| f.strip_prefix("test/").unwrap())
            .collect();
        assert_eq!(probe_set.len(), 11, "{probe_paths:?}");
        assert_eq!(probe_set, m3_set);
        // A failing literal file of the baseline fails item 6.
        let r = repo("fix6");
        let lit = "test/staging/sm/RegExp/unicode-raw.js";
        let c = run(&opts(
            &r,
            &arg(
                "--exec",
                &input(&r, "e.json", &exec_json(&r, MAC, &[lit], &[], None)),
            ),
        ))
        .unwrap()
        .cells[5][0]
            .clone();
        assert_eq!(c.status, Status::Fail, "{}", c.evidence);
        assert!(c.evidence.contains("10 of 11"), "{}", c.evidence);
    }

    #[test]
    fn fix7_index_shape() {
        let r = repo("fix7");
        let e = input(&r, "e.json", &exec_json(&r, MAC, &[], &[], None));
        let good = std::fs::read_to_string(index_json(&r)).unwrap();
        let temporal = "{\"path\":\"test/built-ins/Temporal/t0.js\",\"features\":[\"Temporal\"]}";
        assert!(good.contains(temporal));
        let cases = [
            (
                "no-path",
                good.replace(temporal, "{\"features\":[\"Temporal\"]}"),
            ),
            (
                "no-features",
                good.replace(temporal, "{\"path\":\"test/built-ins/Temporal/t0.js\"}"),
            ),
            (
                "num-feature",
                good.replace(
                    temporal,
                    "{\"path\":\"test/built-ins/Temporal/t0.js\",\"features\":[\"Temporal\",1]}",
                ),
            ),
            (
                "dup",
                good.replace(temporal, &format!("{temporal},\n{temporal}"))
                    .replace("\"count\":40,", "\"count\":41,"),
            ),
            ("count", good.replace("\"count\":40,", "\"count\":39,")),
            ("no-count", good.replace("\"count\":40,", "")),
        ];
        for (name, text) in cases {
            assert_ne!(text, good, "{name}: the case changed nothing");
            let ix = input(&r, &format!("{name}.json"), &text);
            let mut a = arg("--exec", &e).to_vec();
            a.extend(arg("--index", &ix));
            a.extend(["--sm-intl402".into(), format!("10/10@{PIN}")]);
            let c = run(&opts(&r, &a)).unwrap().cells[1][0].clone();
            assert_eq!(c.status, Status::Open, "{name}: {}", c.evidence);
        }
    }

    #[test]
    fn fix7_index_bound_to_the_pin() {
        let r = repo("fix7b");
        let e = input(&r, "e.json", &exec_json(&r, MAC, &[], &[], None));
        let good = std::fs::read_to_string(index_json(&r)).unwrap();
        let item2 = |name: &str, text: &str| {
            let ix = input(&r, &format!("{name}.json"), text);
            let mut a = arg("--exec", &e).to_vec();
            a.extend(arg("--index", &ix));
            a.extend(["--sm-intl402".into(), format!("10/10@{PIN}")]);
            run(&opts(&r, &a)).unwrap().cells[1][0].clone()
        };
        // The good index: the PASS path.
        let c = item2("good", &good);
        assert_eq!(c.status, Status::Pass, "{}", c.evidence);
        assert!(
            c.evidence.contains("Temporal (feature tag) 14 / 14"),
            "{}",
            c.evidence
        );
        let other = "1".repeat(40);
        let head = format!("\"test262_head\":\"{PIN}\",");
        let end = format!("\"test262_head_end\":\"{PIN}\",");
        let commit = format!("\"commit\":\"{}\",", r.head);
        let runner = format!("\"runner_commit\":\"{}\",", r.head);
        let unbound = "the tags are not bound to the pinned checkout";
        let cases = [
            // The test262 checkout: no head, another head, another end head, dirty, no flag.
            ("no-head", good.replace(&head, ""), unbound),
            (
                "other-head",
                good.replace(&head, &format!("\"test262_head\":\"{other}\",")),
                unbound,
            ),
            ("no-end", good.replace(&end, ""), unbound),
            (
                "other-end",
                good.replace(&end, &format!("\"test262_head_end\":\"{other}\",")),
                unbound,
            ),
            (
                "dirty",
                good.replace("\"test262_dirty\":false", "\"test262_dirty\":true"),
                unbound,
            ),
            (
                "no-dirty",
                good.replace(",\"test262_dirty\":false", ""),
                unbound,
            ),
            // The ep9 tree and the runner: as t262_fresh reads an exec JSON.
            ("no-commit", good.replace(&commit, ""), "stale input"),
            (
                "other-commit",
                good.replace(&commit, &format!("\"commit\":\"{other}\",")),
                "stale input",
            ),
            (
                "tree-dirty",
                good.replace(
                    "\"dirty\":false,\"commit_source\"",
                    "\"dirty\":true,\"commit_source\"",
                ),
                "stale input",
            ),
            ("no-runner", good.replace(&runner, ""), "stale input"),
            (
                "runner-dirty",
                good.replace("\"runner_dirty\":false", "\"runner_dirty\":true"),
                "stale input",
            ),
            (
                "no-forks",
                good.replace(
                    "\"runner_forks\":\"regress=pinned icu4x=pinned oxc=pinned\",",
                    "",
                ),
                "stale input",
            ),
        ];
        for (name, text, why) in cases {
            assert_ne!(text, good, "{name}: the case changed nothing");
            let c = item2(name, &text);
            assert_eq!(c.status, Status::Open, "{name}: {}", c.evidence);
            assert!(c.evidence.contains(why), "{name}: {}", c.evidence);
            assert!(c.evidence.contains("Temporal: "), "{name}: {}", c.evidence);
        }
        // The old index form (no provenance at all): OPEN.
        let old = good.replace(&format!("{},", index_provenance(&r)), "");
        assert!(old.starts_with("{\"test262\":\"x\",\"count\":40,"), "{old}");
        let c = item2("old-form", &old);
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains(unbound), "{}", c.evidence);
    }

    #[test]
    fn fix8_fuzz_crashes_shape() {
        let r = repo("fix8");
        let good = fuzz_json(&r, 2000);
        // A crash with no state is an open crash for fuzzilli_cell (FAIL); the others would
        // read as no crash there (PASS) and read OPEN here.
        for (name, text, want) in [
            ("none", good.replace(",\"crashes\":[]", ""), Status::Open),
            (
                "str",
                good.replace("\"crashes\":[]", "\"crashes\":\"x\""),
                Status::Open,
            ),
            (
                "no-state",
                good.replace("\"crashes\":[]", "\"crashes\":[{\"id\":\"ab\"}]"),
                Status::Fail,
            ),
            (
                "num-id",
                good.replace(
                    "\"crashes\":[]",
                    "\"crashes\":[{\"id\":1,\"state\":\"fixed\"}]",
                ),
                Status::Open,
            ),
        ] {
            assert_ne!(text, good, "{name}");
            let f = input(&r, &format!("{name}.json"), &text);
            let c = run(&opts(&r, &arg("--fuzz", &f))).unwrap().cells[4][0].clone();
            assert_eq!(c.status, want, "{name}: {}", c.evidence);
            assert!(
                c.evidence.contains("no valid crashes array"),
                "{}",
                c.evidence
            );
        }
    }

    #[test]
    fn fix9_work_tree_must_be_head() {
        let r = repo("fix9");
        let skip = ["test/language/comments/S7.4_A5.js"];
        let e = input(
            &r,
            "e.json",
            &exec_json(&r, MAC, &["test/language/l0.js"], &[], None),
        );
        let gc = input(
            &r,
            "gc.json",
            &exec_json(&r, MAC, &["test/language/l0.js"], &skip, Some("gc")),
        );
        let mut a = arg("--exec", &e).to_vec();
        a.extend(arg("--exec-gc", &gc));
        a.extend(["--gc-form".into(), "M3X-GC-FORM".into()]);
        let cells = |r: &Repo| run(&opts_form(r, &a)).unwrap().cells;
        let c = cells(&r);
        assert_eq!(c[0][0].status, Status::Pass, "{}", c[0][0].evidence);
        assert_eq!(c[3][0].status, Status::Pass, "{}", c[3][0].evidence);
        // The pin file differs from HEAD (same pin after trim): items 1, 2, 4, 6 OPEN.
        write(&r.root, PIN_FILE, &format!("{PIN}\n\n"));
        let c = cells(&r);
        for i in [0, 1, 3, 5] {
            assert_eq!(
                c[i][0].status.max(Status::Open),
                c[i][0].status,
                "item {}",
                i + 1
            );
            assert_ne!(
                c[i][0].status,
                Status::Pass,
                "item {}: {}",
                i + 1,
                c[i][0].evidence
            );
        }
        assert!(
            c[0][0]
                .evidence
                .contains("work-tree change in third_party/test262.commit")
        );
        write(&r.root, PIN_FILE, &format!("{PIN}\n"));
        // The skip list, then the expectation file of the target, differ from HEAD: item 4 OPEN.
        for f in [
            "expectations/test262-gc-skip.txt".to_string(),
            format!("expectations/test262.{MAC}.jit.txt"),
        ] {
            let was = std::fs::read_to_string(r.root.join(&f)).unwrap();
            write(&r.root, &f, &format!("{was}# local\n"));
            let c = cells(&r);
            assert_eq!(c[3][0].status, Status::Open, "{f}: {}", c[3][0].evidence);
            assert!(
                c[3][0].evidence.contains("work-tree change"),
                "{}",
                c[3][0].evidence
            );
            write(&r.root, &f, &was);
        }
        assert_eq!(cells(&r)[3][0].status, Status::Pass);
    }

    #[test]
    fn fix10_sm_total_is_the_checkout_intl402_count() {
        let r = repo("fix10");
        let e = input(&r, "e.json", &exec_json(&r, MAC, &[], &[], None));
        let ix = index_json(&r);
        for (sm, want) in [
            (format!("10/10@{PIN}"), Status::Pass),
            (format!("10/11@{PIN}"), Status::Open),
            // A huge total: OPEN by the total check (sm.total != the checkout's 10 files),
            // which comes before the compare; the u128 compare is not reached by this case.
            (format!("1/{}@{PIN}", u64::MAX), Status::Open),
        ] {
            let mut a = arg("--exec", &e).to_vec();
            a.extend(arg("--index", &ix));
            a.extend(["--sm-intl402".into(), sm.clone()]);
            let c = run(&opts(&r, &a)).unwrap().cells[1][0].clone();
            assert_eq!(c.status, want, "{sm}: {}", c.evidence);
        }
    }
}

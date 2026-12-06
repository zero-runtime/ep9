//! `cargo xtask m4-exit` (M4 exit check, docs/plan/09-milestones.md section 2.2, M4 exit 1-8;
//! lane L2, the code half of the forward plan row M5-RF): the 8 M4 exit items in one column,
//! each with a state. The skeleton: most parts have no producer yet, and the report says what
//! each one needs.
//!
//! ```text
//! cargo xtask m4-exit --out m4-exit.md [--root <dir>]
//!     [--nesting <target>=<log>]...  nesting.log of the CI artifact m0-exit-inputs-<target>   item 6
//!     [--p-gates <md>]               a committed P-gate file with the rows P3 and P5         item 7
//! ```
//!
//! The task reads; it runs no test, bench or tool. An item has one or more parts (item 8 has
//! 8a-8e). A part is data in [`ITEMS`]: its exit line, the sources it reads ([`Source`]: a tree
//! file, a row of a tree file, a file of a CI artifact, an input file), its producer
//! ([`Producer`]: built, or what must be built first) and its reader. The state of an item is the
//! worst state of its parts. The states are the `exit::report` states that m3-exit uses:
//!
//! | State | When |
//! |---|---|
//! | PASS | the reader read the data, and the line holds |
//! | FAIL | the reader read the data, and the line does not hold |
//! | OPEN | not built (no producer and no reader: the report names the missing producer), or the data cannot be read, is in another form or is stale |
//! | NOT-RUN | a reader exists, but there is no data yet: an input that was not given (part 7: its producer is not built either; the report names it), or no report in the tree |
//!
//! The tool never makes a PASS from no data. It reads a tree source only when the work tree
//! holds HEAD's bytes of it (else OPEN). A built producer must be in the tree (else OPEN). The
//! tree root is `--root`, or the git top dir of the current dir (`exit::default_root`).
//!
//! | Part | Reader |
//! |---|---|
//! | 1, 2b, 8a | the STARTUP-SET row of the part: OPEN while it is TBD, and OPEN when it is pinned, because no reader of a gate run exists yet |
//! | 2a, 3a, 3b, 4a, 4b, 5a, 5b, 8b | none: not built (OPEN) |
//! | 6 | `--nesting`: the logs of the 3 CI targets whose test262 job makes one (not windows-x64). Each log: the cargo run `nesting_caps cli` exited 0 and printed `ok` for the 2 tests of [`NESTING_TESTS`]; the m1-exit log form (start and status lines, no cargo failure); its source line names a full commit, dirty 0, fresh in `m2_exit::ENGINE_PATHS` (or its tree ids equal HEAD's), and the forks pinned. A log does not name its target, but its source line names the runner host: a log with the same bytes or the same m1-exit lines as the log of an earlier target is OPEN |
//! | 7 | `--p-gates`: one row each for P3 and P5 with the result `not tripped` or `tripped` (the m2-exit P-gate reader), in a committed file. A tripped gate is named in the evidence and does not change the state (as m2-exit item 9) |
//! | 8c | the counted HINT-SET run: the rows [`PREREG_ROW`] and [`READ_ROW`] are in the decisions log; the JSON is of the `hint_set` tool, not drops only, line 99.5%, P = 80, and of the head that the prereg row names; each pinned group of `expectations/hint-set.txt` is in it once, read `ok`, and joins >= 99.5% of its value nodes (recounted; the JSON's gate words must agree) |
//! | 8d | the report file starts with its SP-HintPrecision title; the JSON passes the 8c run checks, and each pinned group has the 5 shares of [`PRECISION_KEYS`]; the D18 off-ramp line is printed |
//! | 8e | a `docs/measurements/<date>-sp-region-coverage.md` report (the name of tools/hint-set/region/README.md step 8), and a decisions-log row of the code list [`K_A5V_COV_ROWS`] that applies K-A5v-cov (empty now: OPEN). No report: NOT-RUN |
//!
//! Parts 8c and 8d read the run that was counted once (rule 96). The reader does not ask for a
//! run at HEAD.
//!
//! Exit 0 when every item is PASS, 1 otherwise, 2 on a usage error or an input file that cannot
//! be read.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::exit::cross::fresh_since;
use crate::exit::forks;
use crate::exit::json::{Json, parse_json};
use crate::exit::logs::{cargo_failure, invocation_check, invocations};
use crate::exit::report::{Cell, Status, cell, not_given, short};
use crate::exit::t262::pct;
use crate::exit::{git, read};
use crate::m1_exit::{Source as LogSource, same_trees as same_log_trees};
use crate::m2_exit::{ENGINE_PATHS, P_RESULTS, because, is_full_sha, p_gate_rows};
use crate::m3_exit::{same_as_head, whole};

const DL: &str = "docs/decisions-log.md";
const STARTUP_SET: &str = "expectations/startup-set.txt";
const HINT_SET: &str = "expectations/hint-set.txt";
/// Parts 8c, 8d: the JSON of the counted HINT-SET run (DL AOT-MERGE names its sha256).
const HINT_JSON: &str = "docs/measurements/2026-12-03-hint-set.json";
/// Part 8d: the SP-HintPrecision report of that run.
const PRECISION_MD: &str = "docs/measurements/2026-12-03-sp-hint-precision.md";
const PRECISION_TITLE: &str = "# SP-HintPrecision";
/// Part 8e: the report dir and the name end of the SP-RegionCoverage report.
const MEASUREMENTS: &str = "docs/measurements";
const REGION_SUFFIX: &str = "-sp-region-coverage.md";
/// The prereg row of the counted HINT-SET run: its text names the head (`Head: <branch> <sha>`).
const PREREG_ROW: &str = "A1H-HINTSET-PREREG-2";
/// The read row of that run.
const READ_ROW: &str = "A1H-HINTSET-READ-2";
/// The deviation row that sets the SP-RegionCoverage producer.
const REGION_ROW: &str = "A1H-D7-REGION-FACTS";
/// The `tool` field of a HINT-SET JSON.
const HINT_TOOL: &str = "ep9_frontend example hint_set";
/// Part 8c: joined * 1000 >= nodes * 995 (99.5% per group, 09-milestones.md A1h row).
const GATE_PERMILLE: u64 = 995;
const GATE_LINE: f64 = 99.5;
/// The P of the prereg row (`--min-product-share 80`).
const MIN_PRODUCT_SHARE: f64 = 80.0;
/// Part 8d: the precision shares of each pinned group, (JSON key, name).
const PRECISION_KEYS: [(&str, &str); 5] = [
    ("product_share", "product share"),
    ("class_receiver_share", "class-receiver"),
    ("r12_class_receiver_share", "class-receiver (R12)"),
    ("slot_found_share", "slot-found"),
    ("call_target_share", "call-target"),
];
/// Part 8e: the decisions-log rows that apply K-A5v-cov to an SP-RegionCoverage report. Empty:
/// no row does yet, so part 8e reads OPEN. A row that applies it adds its id here (one line).
const K_A5V_COV_ROWS: &[&str] = &[];

/// Part 6: the tests of the M4 exit 6 forms (their doc says "M4 exit 6").
const CLI_TESTS: &str = "crates/ep9_cli/tests/cli.rs";
const NESTING_TESTS: [&str; 2] = [
    "deep_recursion_100k_through_native_frames",
    "deep_recursion_100k_uncaught_exits_1",
];
/// The CI matrix names whose test262 job writes nesting.log (.github/workflows/ci.yml: the step
/// "nesting caps (m0-exit item 7 log)" does not run on windows-x64).
const NESTING_TARGETS: [&str; 3] = ["macos-arm64", "linux-x64", "linux-arm64"];
/// The label of the cargo run of the 2 tests in nesting.log.
const NESTING_RUN: &str = "nesting_caps cli";
const NESTING_HOW: &str = "the nesting.log of the CI artifact m0-exit-inputs-<target> (the test262 job, step \"nesting caps (m0-exit item 7 log)\")";

/// Part 7 (01-front-end.md P-gates: P3 and P5 at M4 exit).
const P_GATES: [&str; 2] = ["P3", "P5"];
const P_GATES_HOW: &str = "a committed docs/measurements/<date>-p-gates*.md: the first table with Gate and Result columns, one row each for P3 and P5 (Result: not tripped or tripped)";

const USAGE: &str = "usage: cargo xtask m4-exit --out <file.md> [--root <dir>] \
     [--nesting <target>=<log>]... [--p-gates <md>]";

// ---- the parts, as data ----------------------------------------------------------------------

/// Where a part reads its data. Paths are relative to the tree root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// A file of the tree.
    File(&'static str),
    /// A row of a tree file, by its id (a decisions-log row, an expectation-set row).
    Row {
        file: &'static str,
        id: &'static str,
    },
    /// A file of a CI artifact, given by a flag.
    Artifact {
        name: &'static str,
        file: &'static str,
        flag: &'static str,
    },
    /// A file given by a flag that no CI job makes.
    Input {
        flag: &'static str,
        form: &'static str,
    },
}

impl Source {
    fn text(&self) -> String {
        match self {
            Source::File(p) => format!("file `{p}`"),
            Source::Row { file, id } => format!("row `{id}` of `{file}`"),
            Source::Artifact { name, file, flag } => {
                format!("`{file}` of the CI artifact `{name}` (`{flag}`)")
            }
            Source::Input { flag, form } => format!("`{flag}`: {form}"),
        }
    }
}

/// Who makes a part's data.
#[derive(Clone, Copy, Debug)]
enum Producer {
    /// Built: `path` (a tree path; it must exist) and how it makes the data.
    Built {
        path: &'static str,
        how: &'static str,
    },
    /// Not built yet: what must exist first.
    Missing(&'static str),
}

/// A part's reader: its cell from the tree and the inputs.
type Reader = fn(&Ctx, &Part) -> Cell;

/// One part of an exit item: one line of the exit text.
struct Part {
    id: &'static str,
    line: &'static str,
    sources: &'static [Source],
    producer: Producer,
    /// None: no reader yet (the part is not built).
    reader: Option<Reader>,
}

/// One M4 exit item.
struct Item {
    title: &'static str,
    parts: &'static [Part],
}

/// The 8 M4 exit items (09-milestones.md section 2.2, M4 exit 1-8), their parts, sources,
/// producers and readers.
static ITEMS: [Item; 8] = [
    Item {
        title: "`ep9 -e 0` cold start <= 1.0x `node -e 0`",
        parts: &[Part {
            id: "1",
            line: "`ep9 -e 0` cold start <= 1.0x `node -e 0` (est.)",
            sources: &[Source::Row {
                file: STARTUP_SET,
                id: "ep9-e-0",
            }],
            producer: Producer::Missing(
                "the gate run: a pinned STARTUP-SET row ep9-e-0 (form, host, runs) and a quiet-host run of `ep9 -e 0` and `node -e 0` after the RT S6 join (`ep9 run`). tools/bench/startup/cold.mjs makes a report, not a gate (its header)",
            ),
            reader: Some(startup_row),
        }],
    },
    Item {
        title: "Snapshot start >= 2x; warm tsc with code cache >= 1.5x",
        parts: &[
            Part {
                id: "2a",
                line: "Snapshot start >= 2x faster than without (est.)",
                sources: &[],
                producer: Producer::Missing(
                    "the C1 snapshot serializer (C1-a blob format, C1-b heap writer), `ep9 snapshot build`, and a STARTUP-SET row for the snapshot start",
                ),
                reader: None,
            },
            Part {
                id: "2b",
                line: "Warm `tsc` with code cache >= 1.5x faster than cold (est.)",
                sources: &[Source::Row {
                    file: STARTUP_SET,
                    id: "tsc/small-project",
                }],
                producer: Producer::Missing(
                    "the A1 code cache (no key, cache dir or hit path yet) and the pins of the tsc compiler and project (STARTUP-SET row tsc/small-project)",
                ),
                reader: Some(startup_row),
            },
        ],
    },
    Item {
        title: "tsc and prettier gates (07-runtime.md section 6)",
        parts: &[
            Part {
                id: "3a",
                line: "typescript@6.0.3 `tsc` builds a reference project; the output equals node",
                sources: &[],
                producer: Producer::Missing(
                    "RT stages S2 and S3 (CJS loader, `fs`, `process`, `path`), a pinned typescript@6.0.3 reference project, and a run that compares the output with node",
                ),
                reader: None,
            },
            Part {
                id: "3b",
                line: "prettier formats a 100-file corpus; the output equals node",
                sources: &[],
                producer: Producer::Missing(
                    "RT stages S2 and S3, a pinned prettier and 100-file corpus, and a run that compares the output with node",
                ),
                reader: None,
            },
        ],
    },
    Item {
        title: "node/test subset >= 80%; WPT url and encoding >= 90%",
        parts: &[
            Part {
                id: "4a",
                line: "node/test subset >= 80%",
                sources: &[],
                producer: Producer::Missing(
                    "a pinned node tag, the exclusion list (one ADR list that the orchestrator approves at M4 start, 07-runtime.md section 6) and a node/test runner",
                ),
                reader: None,
            },
            Part {
                id: "4b",
                line: "WPT url and encoding >= 90%",
                sources: &[],
                producer: Producer::Missing(
                    "a WPT pin (third_party has none), a WPT runner, and the M4 web APIs (URL, TextEncoder, TextDecoder)",
                ),
                reader: None,
            },
        ],
    },
    Item {
        title: "Scripted CDP session on the 4 targets; R18 probes for each tier",
        parts: &[
            Part {
                id: "5a",
                line: "A scripted CDP session (attach, breakpoint, step in/over/out, scopes, console eval) passes on all 4 targets",
                sources: &[],
                producer: Producer::Missing(
                    "the C2 interpreter debugger hooks, a CDP server (Runtime + Debugger) and a scripted CDP session that CI runs on the 4 targets",
                ),
                reader: None,
            },
            Part {
                id: "5b",
                line: "The session runs the R18 debugger probes (B28, B28c, interrupt-poll `Runtime.evaluate`) under `--force-tier` for each tier: a local write lands in a T0 frame or returns a protocol error; no wrong-type read and no crash",
                sources: &[],
                producer: Producer::Missing(
                    "the 5a session, a `--force-tier` flag (none in crates or tools yet) and the R18 probes",
                ),
                reader: None,
            },
        ],
    },
    Item {
        title: "100k-deep JS recursion gives RangeError; the process stays alive",
        parts: &[Part {
            id: "6",
            line: "100k-deep JS recursion gives RangeError. The process stays alive",
            sources: &[Source::Artifact {
                name: "m0-exit-inputs-<target>",
                file: "nesting.log",
                flag: "--nesting <target>=<log>",
            }],
            producer: Producer::Built {
                path: CLI_TESTS,
                how: "its tests deep_recursion_100k_through_native_frames and deep_recursion_100k_uncaught_exits_1; the CI job test262, step \"nesting caps (m0-exit item 7 log)\", writes their output to nesting.log of the artifact m0-exit-inputs-<target> (not on windows-x64)",
            },
            reader: Some(nesting),
        }],
    },
    Item {
        title: "P3 and P5 checked",
        parts: &[Part {
            id: "7",
            line: "P3 and P5 checked (01-front-end.md P-gates)",
            sources: &[Source::Input {
                flag: "--p-gates <md>",
                form: P_GATES_HOW,
            }],
            producer: Producer::Missing(
                "the P3 read needs L1 lazy compile (C3, not built): typescript.js compile time and retained front-end memory against V8 cold compile; the P5 read needs a pinned npm corpus and a cold-start profile (01-front-end.md P-gates)",
            ),
            reader: Some(p_gates),
        }],
    },
    Item {
        title: "A1 gates (G13, invalidation tests); A1h (join, SP-HintPrecision, SP-RegionCoverage)",
        parts: &[
            Part {
                id: "8a",
                line: "typescript.js + 1 call loads >= 2x faster from a unit than from the ep9 cold source path (est., G13)",
                sources: &[Source::Row {
                    file: STARTUP_SET,
                    id: "typescript-js-1-call",
                }],
                producer: Producer::Missing(
                    "the A1 unit writer and loader (`ep9c build --bytecode`; no `ep9c` binary yet), the typescript.js pin (STARTUP-SET row typescript-js-1-call) and the G13 bench",
                ),
                reader: Some(startup_row),
            },
            Part {
                id: "8b",
                line: "100% of invalidation tests pass",
                sources: &[],
                producer: Producer::Missing("the A1 code cache and its invalidation tests"),
                reader: None,
            },
            Part {
                id: "8c",
                line: "A1h: join >= 99.5% of core node kinds",
                sources: &[
                    Source::File(HINT_JSON),
                    Source::File(HINT_SET),
                    Source::Row {
                        file: DL,
                        id: PREREG_ROW,
                    },
                    Source::Row {
                        file: DL,
                        id: READ_ROW,
                    },
                ],
                producer: Producer::Built {
                    path: "scripts/hint-set-run.sh",
                    how: "`bash scripts/hint-set-run.sh --min-product-share 80` (the hint_set example of ep9_frontend), counted once under DL A1H-HINTSET-PREREG-2",
                },
                reader: Some(hint_join),
            },
            Part {
                id: "8d",
                line: "A1h: the SP-HintPrecision report exists",
                sources: &[
                    Source::File(PRECISION_MD),
                    Source::File(HINT_JSON),
                    Source::File(HINT_SET),
                    Source::Row {
                        file: DL,
                        id: PREREG_ROW,
                    },
                    Source::Row {
                        file: DL,
                        id: READ_ROW,
                    },
                ],
                producer: Producer::Built {
                    path: "scripts/hint-set-run.sh",
                    how: "the same run as 8c; the report is written from its log and JSON",
                },
                reader: Some(hint_precision),
            },
            Part {
                id: "8e",
                line: "A1h: the SP-RegionCoverage report exists, and K-A5v-cov is applied",
                sources: &[
                    Source::File("docs/measurements/<date>-sp-region-coverage.md"),
                    Source::Row {
                        file: DL,
                        id: REGION_ROW,
                    },
                ],
                producer: Producer::Built {
                    path: "tools/hint-set/region/setup.sh",
                    how: "region-facts on the HINT-SET groups (DL A1H-D7-REGION-FACTS); the run, the report and the K-A5v-cov line are orchestrator steps (tools/hint-set/region/README.md); no counted run yet",
                },
                reader: Some(region_coverage),
            },
        ],
    },
];

// ---- options and the run ---------------------------------------------------------------------

/// The parsed command line.
#[derive(Debug, Default)]
struct Options {
    root: PathBuf,
    out: PathBuf,
    /// (CI matrix name, log path), one per target.
    nesting: Vec<(String, PathBuf)>,
    p_gates: Option<PathBuf>,
    /// The rows that apply K-A5v-cov: [`K_A5V_COV_ROWS`] (the tests set their own).
    k_a5v_cov_rows: &'static [&'static str],
}

fn parse_args(args: &[String], root: PathBuf) -> Result<Options, String> {
    let mut o = Options {
        root,
        k_a5v_cov_rows: K_A5V_COV_ROWS,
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
            "--nesting" => {
                let v = val()?;
                let (t, p) = v
                    .split_once('=')
                    .filter(|(_, p)| !p.is_empty())
                    .ok_or_else(|| format!("--nesting needs <target>=<log>, not {v:?}"))?;
                if !NESTING_TARGETS.contains(&t) {
                    return Err(format!(
                        "--nesting {t}: not a target whose CI test262 job writes nesting.log ({})",
                        NESTING_TARGETS.join(", ")
                    ));
                }
                if o.nesting.iter().any(|(x, _)| x == t) {
                    return Err(format!(
                        "--nesting {t} given twice; give one log per target"
                    ));
                }
                o.nesting.push((t.to_string(), PathBuf::from(p)));
            }
            "--p-gates" => {
                if o.p_gates.is_some() {
                    return Err(format!("--p-gates given twice\n{USAGE}"));
                }
                o.p_gates = Some(PathBuf::from(val()?));
            }
            other => return Err(format!("unknown argument {other:?}\n{USAGE}")),
        }
    }
    if o.out.as_os_str().is_empty() {
        return Err(format!("--out is required\n{USAGE}"));
    }
    Ok(o)
}

/// Entry point: writes the report to `--out` and prints the table, the missing producers and
/// the missing inputs.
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
    for m in &report.missing_producers {
        println!("missing producer: {m}");
    }
    for m in &report.missing_inputs {
        println!("missing input: {m}");
    }
    println!("m4-exit: wrote {}", opts.out.display());
    Ok(report.items.iter().all(|(s, _)| *s == Status::Pass))
}

/// Everything the readers read besides the tree, loaded once.
struct Ctx {
    root: PathBuf,
    /// CI matrix name -> (log path, log text).
    nesting: BTreeMap<String, (PathBuf, String)>,
    p_gates: Option<(PathBuf, String)>,
    k_a5v_cov_rows: &'static [&'static str],
}

/// The rendered result.
#[derive(Debug)]
struct Report {
    table: String,
    markdown: String,
    /// Per item: its state and the cells of its parts (the order of [`ITEMS`]).
    items: Vec<(Status, Vec<Cell>)>,
    missing_producers: Vec<String>,
    missing_inputs: Vec<String>,
}

fn run(o: &Options) -> Result<Report, String> {
    let mut nesting = BTreeMap::new();
    for (t, p) in &o.nesting {
        nesting.insert(t.clone(), (p.clone(), read(p)?));
    }
    let p_gates = match &o.p_gates {
        Some(p) => Some((p.clone(), read(p)?)),
        None => None,
    };
    let c = Ctx {
        root: o.root.clone(),
        nesting,
        p_gates,
        k_a5v_cov_rows: o.k_a5v_cov_rows,
    };
    let items: Vec<(Status, Vec<Cell>)> = ITEMS
        .iter()
        .map(|item| {
            let cells: Vec<Cell> = item.parts.iter().map(|p| read_part(&c, p)).collect();
            let state = cells.iter().map(|x| x.status).max().unwrap_or(Status::Open);
            (state, cells)
        })
        .collect();
    let mut missing_inputs = Vec::new();
    for t in NESTING_TARGETS {
        if !c.nesting.contains_key(t) {
            missing_inputs.push(format!(
                "--nesting {t}=<log> (item 6): {}",
                NESTING_HOW.replace("<target>", t)
            ));
        }
    }
    if c.p_gates.is_none() {
        missing_inputs.push(format!("--p-gates <md> (item 7): {P_GATES_HOW}"));
    }
    Ok(render(&c, items, missing_inputs))
}

/// The cell of one part: its reader's cell, or OPEN (not built) with no reader; a built
/// producer that is not in the tree makes it OPEN at least.
fn read_part(c: &Ctx, p: &Part) -> Cell {
    let base = match p.reader {
        Some(r) => r(c, p),
        None => cell(Status::Open, "not built: no producer and no reader yet"),
    };
    match p.producer {
        Producer::Built { path, .. } if !c.root.join(path).exists() => cell(
            base.status.max(Status::Open),
            format!("{}; the producer {path} is not in this tree", base.evidence),
        ),
        _ => base,
    }
}

// ---- tree reads ------------------------------------------------------------------------------

/// The text of the tree file `rel`, when the work tree holds HEAD's bytes of it. Err is the
/// OPEN reason.
fn tree_file(c: &Ctx, rel: &str) -> Result<String, String> {
    same_as_head(&c.root, &[rel])?;
    read(&c.root.join(rel))
}

/// The line of the decisions-log row `id` (`| <id> | ...`), once. Err is the OPEN reason.
fn dl_row<'t>(dl: &'t str, id: &str) -> Result<&'t str, String> {
    let mark = format!("| {id} |");
    let rows: Vec<&str> = dl.lines().filter(|l| l.starts_with(&mark)).collect();
    match rows.as_slice() {
        [r] => Ok(r),
        [] => Err(format!("no row {id} in {DL}")),
        _ => Err(format!("{} rows {id} in {DL}", rows.len())),
    }
}

/// The columns of the row `id` of an expectation set (`<id> <status> <source>`; `#` lines are
/// comments).
fn set_row<'t>(text: &'t str, id: &str) -> Option<Vec<&'t str>> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .find(|cols| cols.first() == Some(&id))
}

// ---- parts 1, 2b, 8a: STARTUP-SET rows -------------------------------------------------------

fn startup_row(c: &Ctx, p: &Part) -> Cell {
    let Some(id) = p.sources.iter().find_map(|s| match s {
        Source::Row { file, id } if *file == STARTUP_SET => Some(*id),
        _ => None,
    }) else {
        return cell(Status::Open, "the part names no STARTUP-SET row");
    };
    let text = match tree_file(c, STARTUP_SET) {
        Ok(t) => t,
        Err(e) => return cell(Status::Open, format!("{STARTUP_SET}: {e}")),
    };
    let text = match set_row(&text, id).as_deref() {
        None => format!("{STARTUP_SET} has no row `{id}`"),
        Some([_, "TBD", ..]) => {
            format!("{STARTUP_SET} row `{id}` is TBD: no pinned input and no gate form yet")
        }
        Some([_, st, ..]) => {
            format!("{STARTUP_SET} row `{id}` is {st}, but no reader of its gate run exists yet")
        }
        Some(_) => format!("{STARTUP_SET} row `{id}` has no status"),
    };
    cell(Status::Open, text)
}

// ---- part 6: the nesting logs ----------------------------------------------------------------

fn nesting(c: &Ctx, _p: &Part) -> Cell {
    let mut status = Status::Pass;
    let mut parts = Vec::new();
    for (i, &t) in NESTING_TARGETS.iter().enumerate() {
        let one = match c.nesting.get(t) {
            None => not_given(
                &format!("--nesting {t}=<log>"),
                &NESTING_HOW.replace("<target>", t),
            ),
            Some((path, log)) => match same_log(c, &NESTING_TARGETS[..i], log) {
                Some(why) => cell(
                    Status::Open,
                    format!("{}: {why}, so it is not the data of {t}", path.display()),
                ),
                None => nesting_log(&c.root, path, log),
            },
        };
        status = status.max(one.status);
        parts.push(format!("{t} {}: {}", one.status.name(), one.evidence));
    }
    parts.push(
        "windows-x64: no nesting log (the CI step does not run there); 09-milestones.md M4 exit 6 names no target set"
            .into(),
    );
    cell(status, parts.join(". "))
}

/// The target of `earlier` whose log is the same as `log`: the same bytes, or the same m1-exit
/// lines (the m1 `Source`: commit, dirty, made-by, trees, forks). A nesting log does not name its
/// target (the CI job is `test262` on each), but its made-by names the runner host, and each
/// target runs on its own runner: so the later of 2 such logs is not the data of its target.
/// None: no such target.
fn same_log(c: &Ctx, earlier: &[&str], log: &str) -> Option<String> {
    let src = LogSource::of_log(log).ok().filter(|s| s.commit.is_some());
    earlier.iter().find_map(|&e| {
        let (_, other) = c.nesting.get(e)?;
        if other == log {
            Some(format!("the same bytes as the {e} log"))
        } else if src.is_some() && LogSource::of_log(other).ok() == src {
            Some(format!(
                "the same m1-exit source line (runner host) as the {e} log"
            ))
        } else {
            None
        }
    })
}

/// One nesting log: the 2 tests ok in the run [`NESTING_RUN`], the log form, the provenance.
fn nesting_log(root: &Path, path: &Path, log: &str) -> Cell {
    let mut status = Status::Pass;
    let mut why = Vec::new();
    let (runs, _) = invocations(log);
    let run = runs.iter().find(|r| r.label == NESTING_RUN);
    let mut ok = 0;
    for t in NESTING_TESTS {
        let pass = format!("test {t} ... ok");
        let failed = format!("test {t} ... FAILED");
        if run.is_some_and(|r| r.ok() && r.body.contains(&pass.as_str())) {
            ok += 1;
        } else if log.lines().any(|l| l.trim_end() == failed) {
            status = Status::Fail;
            why.push(format!("{t} FAILED"));
        } else {
            status = status.max(Status::NotRun);
            why.push(format!(
                "{t} is not ok in the cargo run \"{NESTING_RUN}\" (an older tree, or a killed run)"
            ));
        }
    }
    if log.contains("test result: FAILED") {
        status = Status::Fail;
        why.push("a test binary FAILED".into());
    }
    if let Some(l) = cargo_failure(log) {
        status = Status::Fail;
        why.push(format!("a cargo failure: {l:?}"));
    }
    if let Err(e) = invocation_check(log, 2) {
        status = Status::Fail;
        why.push(e);
    }
    let src = match LogSource::of_log(log).and_then(|s| log_fresh(root, &s)) {
        Ok(t) => t,
        Err(e) => {
            status = status.max(Status::Open);
            why.push(format!("stale input: {e}"));
            "not read".into()
        }
    };
    cell(
        status,
        format!(
            "{}: {ok} of {} tests ok in the cargo run \"{NESTING_RUN}\"; source: {src}{}",
            path.display(),
            NESTING_TESTS.len(),
            because(&why)
        ),
    )
}

/// The provenance of a nesting log (the m1-exit source, trees and forks lines): a full commit,
/// dirty 0, the forks pinned (on a tree with the shared fork check), and fresh in
/// [`ENGINE_PATHS`], or its tree ids of those paths equal HEAD's (a CI merge commit). Err is the
/// OPEN reason.
fn log_fresh(root: &Path, s: &LogSource) -> Result<String, String> {
    let commit = s
        .commit
        .as_deref()
        .ok_or("it names no commit (no m1-exit source line)")?;
    if !is_full_sha(commit) {
        return Err(format!(
            "its commit {commit:?} is not a commit id (40 hex digits)"
        ));
    }
    match s.dirty {
        Some(false) => {}
        Some(true) => return Err("it was made with uncommitted changes (dirty)".into()),
        None => return Err("it does not say whether the tree was dirty".into()),
    }
    if forks::required(root) {
        forks::check(s.forks.as_deref(), "the m1-exit forks line")?;
    }
    match fresh_since(root, commit, &ENGINE_PATHS) {
        Ok(t) => Ok(format!("commit `{}`: {t}", short(commit))),
        Err(_) if same_log_trees(root, &s.trees, &ENGINE_PATHS) => Ok(format!(
            "commit `{}`, not HEAD or its ancestor, but its ids of the engine paths equal HEAD's",
            short(commit)
        )),
        Err(e) => Err(e),
    }
}

// ---- part 7: P3 and P5 -----------------------------------------------------------------------

fn p_gates(c: &Ctx, _p: &Part) -> Cell {
    let Some((path, md)) = &c.p_gates else {
        return not_given("--p-gates", P_GATES_HOW);
    };
    let rows = p_gate_rows(md);
    let mut status = Status::Pass;
    let mut why = Vec::new();
    let mut read = Vec::new();
    for g in P_GATES {
        let mine: Vec<&(String, String)> = rows.iter().filter(|(x, _)| x == g).collect();
        match mine.as_slice() {
            [(_, r)] if P_RESULTS.contains(&r.as_str()) => read.push(format!("{g} {r}")),
            [(_, r)] => {
                status = status.max(Status::Open);
                why.push(format!(
                    "{g}: result {r:?} is not `not tripped` or `tripped`"
                ));
            }
            [] => {
                status = status.max(Status::Open);
                why.push(format!("no {g} row"));
            }
            _ => {
                status = status.max(Status::Open);
                why.push(format!("{g}: {} rows", mine.len()));
            }
        }
    }
    let tripped: Vec<&str> = P_GATES
        .iter()
        .copied()
        .filter(|g| rows.iter().any(|(x, r)| x == g && r == "tripped"))
        .collect();
    if !tripped.is_empty() {
        why.push(format!(
            "tripped: {}; option D needs a decisions-log row (01-front-end.md P-gates)",
            tripped.join(", ")
        ));
    }
    if git(&c.root, &["ls-files", "--", &path.to_string_lossy()]).is_none() {
        status = status.max(Status::Open);
        why.push("the file is not committed in this tree".into());
    }
    cell(
        status,
        format!(
            "{}: {}{}",
            path.display(),
            if read.is_empty() {
                "no gate read".to_string()
            } else {
                read.join(", ")
            },
            because(&why)
        ),
    )
}

// ---- parts 8c, 8d: the counted HINT-SET run --------------------------------------------------

/// The first full commit after `Head:` in a row (`Head: <branch> <sha>.`).
fn row_head(row: &str) -> Option<&str> {
    let rest = &row[row.find("Head:")? + "Head:".len()..];
    rest.split_whitespace()
        .take(4)
        .map(|w| w.trim_matches(|ch: char| !ch.is_ascii_alphanumeric()))
        .find(|w| is_full_sha(w))
}

/// The ids of the pinned groups of `expectations/hint-set.txt`.
fn pinned_groups(c: &Ctx) -> Result<Vec<String>, String> {
    let t = tree_file(c, HINT_SET)?;
    let v: Vec<String> = t
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let cols: Vec<&str> = l.split_whitespace().collect();
            (cols.get(1) == Some(&"pinned")).then(|| cols[0].to_string())
        })
        .collect();
    if v.is_empty() {
        Err(format!("{HINT_SET} has no pinned group"))
    } else {
        Ok(v)
    }
}

/// The counted run of parts 8c and 8d after its run checks: (JSON, its head, the pinned
/// groups). Err is the OPEN reason.
fn hint_run(c: &Ctx) -> Result<(Json, String, Vec<String>), String> {
    let dl = tree_file(c, DL)?;
    let prereg = dl_row(&dl, PREREG_ROW)?;
    dl_row(&dl, READ_ROW)?;
    let want = row_head(prereg).ok_or_else(|| {
        format!("the row {PREREG_ROW} names no full head commit (`Head: <branch> <40 hex>`)")
    })?;
    let j = parse_json(&tree_file(c, HINT_JSON)?).map_err(|e| format!("{HINT_JSON}: {e}"))?;
    let s = |k: &str| j.get(k).and_then(Json::str);
    let n = |k: &str| j.get(k).and_then(Json::num);
    let mut why = Vec::new();
    if s("tool") != Some(HINT_TOOL) {
        why.push(format!("tool {:?}, not {HINT_TOOL:?}", s("tool")));
    }
    if j.get("drops_only").and_then(Json::bool) != Some(false) {
        why.push(
            "a drops-only run or no drops_only field (the counted run is not drops only)".into(),
        );
    }
    if n("gate_line_percent") != Some(GATE_LINE) {
        why.push(format!(
            "gate_line_percent {:?}, not {GATE_LINE}",
            n("gate_line_percent")
        ));
    }
    if n("min_product_share") != Some(MIN_PRODUCT_SHARE) {
        why.push(format!(
            "min_product_share {:?}, not {MIN_PRODUCT_SHARE} (P of {PREREG_ROW})",
            n("min_product_share")
        ));
    }
    if s("head") != Some(want) {
        why.push(format!(
            "head {:?}, not the head `{}` of the row {PREREG_ROW}",
            s("head"),
            short(want)
        ));
    }
    if !why.is_empty() {
        return Err(format!("{HINT_JSON}: {}", why.join("; ")));
    }
    let pinned = pinned_groups(c)?;
    Ok((j, want.to_string(), pinned))
}

/// The group `id` of a HINT-SET JSON, once.
fn group<'j>(j: &'j Json, id: &str) -> Result<&'j Json, String> {
    let all = j
        .get("groups")
        .and_then(Json::arr)
        .ok_or("no \"groups\" array")?;
    let gs: Vec<&Json> = all
        .iter()
        .filter(|g| g.get("id").and_then(Json::str) == Some(id))
        .collect();
    match gs.as_slice() {
        [g] => Ok(g),
        [] => Err(format!("no group {id}")),
        _ => Err(format!("{} groups {id}", gs.len())),
    }
}

fn hint_join(c: &Ctx, _p: &Part) -> Cell {
    let (j, head, pinned) = match hint_run(c) {
        Ok(x) => x,
        Err(e) => return cell(Status::Open, e),
    };
    let mut status = Status::Pass;
    let mut why = Vec::new();
    let mut read = Vec::new();
    for g in j.get("groups").and_then(Json::arr).unwrap_or(&[]) {
        let id = g.get("id").and_then(Json::str).unwrap_or("(no id)");
        if !pinned.iter().any(|p| p == id) {
            status = status.max(Status::Open);
            why.push(format!(
                "the group {id} is not a pinned group of {HINT_SET}"
            ));
        }
    }
    let mut all_pass = true;
    for id in &pinned {
        let g = match group(&j, id) {
            Ok(g) => g,
            Err(e) => {
                status = status.max(Status::Open);
                why.push(e);
                all_pass = false;
                continue;
            }
        };
        if g.get("read").and_then(Json::str) != Some("ok") {
            status = status.max(Status::Open);
            why.push(format!("{id}: read {:?}, not ok", g.get("read")));
            all_pass = false;
            continue;
        }
        let (Some(joined), Some(nodes)) = (whole(g, &["value_joined"]), whole(g, &["value_nodes"]))
        else {
            status = status.max(Status::Open);
            why.push(format!("{id}: no whole value_joined and value_nodes"));
            all_pass = false;
            continue;
        };
        if nodes == 0 || joined > nodes {
            status = status.max(Status::Open);
            why.push(format!("{id}: {joined} joined of {nodes} value nodes"));
            all_pass = false;
            continue;
        }
        let pass = joined * 1000 >= nodes * GATE_PERMILLE;
        let word = g.get("gate").and_then(Json::str);
        if word != Some(if pass { "PASS" } else { "FAIL" }) {
            status = status.max(Status::Open);
            why.push(format!(
                "{id}: the gate word {word:?} does not match {joined} / {nodes}"
            ));
        }
        if !pass {
            status = Status::Fail;
            all_pass = false;
        }
        read.push(format!(
            "{id} {joined} / {nodes} = {:.3}%",
            pct(joined, nodes)
        ));
    }
    let top = j.get("gate").and_then(Json::str);
    if top != Some(if all_pass { "PASS" } else { "FAIL" }) {
        status = status.max(Status::Open);
        why.push(format!(
            "the run's gate word {top:?} does not match the groups"
        ));
    }
    cell(
        status,
        format!(
            "{HINT_JSON}: {}; line {GATE_LINE}% per pinned group (value form); the run counted once at `{}` ({DL} {PREREG_ROW}, read in {READ_ROW}){}",
            if read.is_empty() {
                "no group read".to_string()
            } else {
                read.join(", ")
            },
            short(&head),
            because(&why)
        ),
    )
}

fn hint_precision(c: &Ctx, _p: &Part) -> Cell {
    let mut why = Vec::new();
    match tree_file(c, PRECISION_MD) {
        Ok(t) if t.starts_with(PRECISION_TITLE) => {}
        Ok(_) => why.push(format!(
            "{PRECISION_MD} does not start with {PRECISION_TITLE:?}"
        )),
        Err(e) => why.push(format!("{PRECISION_MD}: {e}")),
    }
    let (j, _, pinned) = match hint_run(c) {
        Ok(x) => x,
        Err(e) => {
            why.push(e);
            return cell(Status::Open, why.join("; "));
        }
    };
    let mut read = Vec::new();
    for id in &pinned {
        let p = match group(&j, id) {
            Ok(g) => g.get("precision"),
            Err(e) => {
                why.push(e);
                continue;
            }
        };
        let mut vals = Vec::new();
        for (k, name) in PRECISION_KEYS {
            match p.and_then(|p| p.get(k)).and_then(Json::num) {
                Some(v) if (0.0..=100.0).contains(&v) => vals.push(format!("{name} {v:.3}%")),
                _ => why.push(format!("{id}: precision.{k} is not a share")),
            }
        }
        read.push(format!("{id}: {}", vals.join(", ")));
    }
    let ramp = j.get("off_ramp_r12_form").and_then(Json::str);
    if ramp.is_none() {
        why.push("no off_ramp_r12_form line".into());
    }
    cell(
        if why.is_empty() {
            Status::Pass
        } else {
            Status::Open
        },
        format!(
            "{PRECISION_MD}; {}; D18 off-ramp (R12 form): {}{}",
            read.join("; "),
            ramp.unwrap_or("none"),
            because(&why)
        ),
    )
}

// ---- part 8e: SP-RegionCoverage --------------------------------------------------------------

/// The SP-RegionCoverage reports of the tree (`docs/measurements/<date>-sp-region-coverage.md`),
/// as tree paths, sorted (the newest last: names start with the date).
fn region_reports(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root.join(MEASUREMENTS))
        .map(|d| {
            d.filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|n| n.ends_with(REGION_SUFFIX))
                .map(|n| format!("{MEASUREMENTS}/{n}"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn region_coverage(c: &Ctx, _p: &Part) -> Cell {
    let dl = match tree_file(c, DL) {
        Ok(t) => t,
        Err(e) => return cell(Status::Open, format!("{DL}: {e}")),
    };
    if let Err(e) = dl_row(&dl, REGION_ROW) {
        return cell(Status::Open, e);
    }
    let Some(rep) = region_reports(&c.root).pop() else {
        return cell(
            Status::NotRun,
            format!(
                "no {MEASUREMENTS}/<date>{REGION_SUFFIX}: no counted SP-RegionCoverage run yet (DL AOT-MERGE: route A1H-ITEM5-6-HINTSET stays open for it)"
            ),
        );
    };
    if let Err(e) = tree_file(c, &rep) {
        return cell(Status::Open, format!("{rep}: {e}"));
    }
    let applied: Vec<&str> = c
        .k_a5v_cov_rows
        .iter()
        .copied()
        .filter(|r| dl_row(&dl, r).is_ok())
        .collect();
    if applied.is_empty() {
        cell(
            Status::Open,
            format!(
                "{rep} exists; K-A5v-cov is not applied: no row of the code list K_A5V_COV_ROWS ([{}]) is in {DL}",
                c.k_a5v_cov_rows.join(", ")
            ),
        )
    } else {
        cell(
            Status::Pass,
            format!(
                "{rep} exists; K-A5v-cov is applied by the {DL} row {}",
                applied.join(", ")
            ),
        )
    }
}

// ---- the report ------------------------------------------------------------------------------

fn render(c: &Ctx, items: Vec<(Status, Vec<Cell>)>, missing_inputs: Vec<String>) -> Report {
    let head = git(&c.root, &["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let mut table = String::new();
    let _ = writeln!(table, "| # | M4 exit item | State | Parts |");
    let _ = writeln!(table, "|---|---|---|---|");
    for (i, (item, (state, cells))) in ITEMS.iter().zip(&items).enumerate() {
        let parts: Vec<String> = item
            .parts
            .iter()
            .zip(cells)
            .map(|(p, c)| format!("{} {}", p.id, c.status.name()))
            .collect();
        let _ = writeln!(
            table,
            "| {} | {} | {} | {} |",
            i + 1,
            item.title,
            state.name(),
            parts.join(", ")
        );
    }
    let all_parts: Vec<(&Part, &Cell)> = ITEMS
        .iter()
        .zip(&items)
        .flat_map(|(item, (_, cells))| item.parts.iter().zip(cells))
        .collect();
    let count = |s: Status| all_parts.iter().filter(|(_, c)| c.status == s).count();
    let not_built = all_parts.iter().filter(|(p, _)| p.reader.is_none()).count();
    let missing_producers: Vec<String> = all_parts
        .iter()
        .filter_map(|(p, _)| match p.producer {
            Producer::Missing(m) => Some(format!("{}: {m}", p.id)),
            Producer::Built { .. } => None,
        })
        .collect();
    let all = items.iter().all(|(s, _)| *s == Status::Pass);
    let mut md = String::from("# M4 exit check (`cargo xtask m4-exit`)\n\n");
    let _ = writeln!(
        md,
        "- Items: docs/plan/09-milestones.md section 2.2, M4 exit 1-8; one column. An item's state is the worst state of its parts."
    );
    let _ = writeln!(md, "- Tree at commit `{head}`.");
    let _ = writeln!(
        md,
        "- Parts: {} in all; {} PASS, {} FAIL, {} OPEN, {} NOT-RUN. {} parts have no producer yet; {not_built} of them have no reader either.",
        all_parts.len(),
        count(Status::Pass),
        count(Status::Fail),
        count(Status::Open),
        count(Status::NotRun),
        missing_producers.len()
    );
    let _ = writeln!(
        md,
        "- Result: {}.\n",
        if all {
            "every item is PASS: the M4 exit holds"
        } else {
            "not every item is PASS: the M4 exit does not hold yet"
        }
    );
    md.push_str(&table);
    md.push_str("\n## Evidence\n");
    for (i, (item, (state, cells))) in ITEMS.iter().zip(&items).enumerate() {
        let _ = writeln!(md, "\n### {}. {} ({})\n", i + 1, item.title, state.name());
        for (p, c) in item.parts.iter().zip(cells) {
            let _ = writeln!(md, "- {} {}: {}", p.id, c.status.name(), c.evidence);
            let _ = writeln!(md, "  - Line: {}", p.line);
            let reads: Vec<String> = p.sources.iter().map(Source::text).collect();
            let _ = writeln!(
                md,
                "  - Reads: {}",
                if reads.is_empty() {
                    "nothing yet".to_string()
                } else {
                    reads.join("; ")
                }
            );
            let _ = match p.producer {
                Producer::Built { path, how } => {
                    writeln!(md, "  - Producer: built: `{path}`: {how}")
                }
                Producer::Missing(m) => writeln!(md, "  - Producer: NOT BUILT: {m}"),
            };
        }
    }
    md.push_str("\n## Missing producers\n\n");
    if missing_producers.is_empty() {
        md.push_str("None.\n");
    }
    for m in &missing_producers {
        let _ = writeln!(md, "- {m}");
    }
    md.push_str("\n## Missing inputs\n\n");
    if missing_inputs.is_empty() {
        md.push_str("None.\n");
    }
    for m in &missing_inputs {
        let _ = writeln!(md, "- {m}");
    }
    Report {
        table,
        markdown: md,
        items,
        missing_producers,
        missing_inputs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// The head that the fixture prereg row names.
    const FIX_HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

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
                "user.name=m4-exit test",
                "-c",
                "user.email=m4-exit-test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// A scratch git repo: the fixture tree (tests/m4_exit/tree) plus the 3 built producer
    /// paths, committed. Removed at the end.
    struct Repo {
        root: PathBuf,
        head: String,
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let t = to.join(e.file_name());
            if e.file_type().unwrap().is_dir() {
                copy_dir(&e.path(), &t);
            } else {
                std::fs::copy(e.path(), t).unwrap();
            }
        }
    }

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/m4_exit/tree")
    }

    /// The fixture repo after `edit` (a change before the commit).
    fn repo_with(name: &str, edit: impl FnOnce(&Path)) -> Repo {
        let root = std::env::temp_dir().join(format!("ep9-m4-exit-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        copy_dir(&fixture(), &root);
        for p in ITEMS
            .iter()
            .flat_map(|i| i.parts)
            .filter_map(|p| match p.producer {
                Producer::Built { path, .. } => Some(path),
                Producer::Missing(_) => None,
            })
        {
            write(&root, p, "fixture: a producer path\n");
        }
        write(&root, ".gitignore", "/inputs/\n");
        edit(&root);
        git_in(&root, &["init", "-q"]);
        git_in(&root, &["add", "-A"]);
        git_in(&root, &["commit", "-q", "-m", "fixture"]);
        let head = git_in(&root, &["rev-parse", "HEAD"]);
        Repo { root, head }
    }

    fn repo(name: &str) -> Repo {
        repo_with(name, |_| {})
    }

    fn opts(r: &Repo, extra: &[&str]) -> Options {
        let mut a: Vec<String> = vec!["--out".into(), r.root.join("out.md").display().to_string()];
        a.extend(extra.iter().map(|s| s.to_string()));
        parse_args(&a, r.root.clone()).unwrap()
    }

    /// The cell of part `id`.
    fn part(rep: &Report, id: &str) -> Cell {
        ITEMS
            .iter()
            .zip(&rep.items)
            .flat_map(|(i, (_, cells))| i.parts.iter().zip(cells))
            .find(|(p, _)| p.id == id)
            .map(|(_, c)| c.clone())
            .unwrap_or_else(|| panic!("no part {id}"))
    }

    fn input(r: &Repo, name: &str, text: &str) -> String {
        write(&r.root, &format!("inputs/{name}"), text);
        r.root.join("inputs").join(name).display().to_string()
    }

    /// A nesting log in the CI form (ci.yml step "nesting caps (m0-exit item 7 log)") at
    /// `commit`, with the line `test <t> ... <word>` for each test of [`NESTING_TESTS`].
    fn nesting_text(commit: &str, dirty: u32, word: &str) -> String {
        let tests: String = NESTING_TESTS
            .iter()
            .map(|t| format!("test {t} ... {word}\n"))
            .collect();
        let result = if word == "ok" { "ok" } else { "FAILED" };
        format!(
            "m0-exit start: depth_tests\n\
             m1-exit source: commit {commit} dirty {dirty} made-by host:test\n\
             running 1 test\ntest depth_tests::m1_x ... ok\n\
             test result: ok. 1 passed; 0 failed\n\
             m0-exit status: 0\n\
             m0-exit start: nesting_caps cli\n\
             running 2 tests\n{tests}\
             test result: {result}. 2 passed; 0 failed\n\
             m0-exit status: {}\n",
            if word == "ok" { 0 } else { 101 }
        )
    }

    /// The log `text` of [`nesting_text`] as the runner of target `t` makes it: its own made-by
    /// host (each CI target runs on its own runner).
    fn on_runner(text: &str, t: &str) -> String {
        text.replace("made-by host:test", &format!("made-by host:runner-{t}"))
    }

    /// `--nesting <t>=<log>` for each of the 3 targets, each log from its own runner.
    fn nesting_args(r: &Repo, text: &str) -> Vec<String> {
        NESTING_TARGETS
            .iter()
            .flat_map(|t| {
                let p = input(r, &format!("nesting-{t}.log"), &on_runner(text, t));
                ["--nesting".to_string(), format!("{t}={p}")]
            })
            .collect()
    }

    fn run_args(r: &Repo, extra: &[String]) -> Report {
        let e: Vec<&str> = extra.iter().map(String::as_str).collect();
        run(&opts(r, &e)).unwrap()
    }

    #[test]
    fn usage_errors() {
        let root = PathBuf::from("/nonexistent");
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(parse_args(&[], root.clone()).unwrap_err().contains("--out"));
        for bad in [
            &["--out", "x", "--bogus"][..],
            &["--out", "x", "--nesting", "linux-x64"],
            &["--out", "x", "--nesting", "linux-x64="],
            &["--out", "x", "--nesting", "windows-x64=a.log"],
            &[
                "--out",
                "x",
                "--nesting",
                "linux-x64=a",
                "--nesting",
                "linux-x64=b",
            ],
            &["--out", "x", "--p-gates", "a", "--p-gates", "b"],
            &["--out", "x", "--p-gates"],
        ] {
            assert!(parse_args(&a(bad), root.clone()).is_err(), "{bad:?}");
        }
        let o = parse_args(
            &a(&["--out", "x", "--nesting", "linux-arm64=d/a=b.log"]),
            root,
        )
        .unwrap();
        assert_eq!(
            o.nesting,
            vec![("linux-arm64".to_string(), PathBuf::from("d/a=b.log"))]
        );
        assert_eq!(o.k_a5v_cov_rows, K_A5V_COV_ROWS);
    }

    /// The data: 8 items of 16 parts, unique part ids that start with the item number; a built
    /// producer has a reader; a part with no reader has a missing producer and reads nothing.
    #[test]
    fn the_parts_as_data() {
        let parts: Vec<&Part> = ITEMS.iter().flat_map(|i| i.parts).collect();
        assert_eq!(ITEMS.len(), 8);
        assert_eq!(parts.len(), 16);
        let mut ids: Vec<&str> = parts.iter().map(|p| p.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), parts.len());
        for p in &parts {
            match p.producer {
                Producer::Built { .. } => assert!(p.reader.is_some(), "{}", p.id),
                Producer::Missing(_) => {}
            }
            if p.reader.is_none() {
                assert!(matches!(p.producer, Producer::Missing(_)), "{}", p.id);
                assert!(p.sources.is_empty(), "{}", p.id);
            }
        }
        for (i, item) in ITEMS.iter().enumerate() {
            for p in item.parts {
                assert!(p.id.starts_with(&(i + 1).to_string()), "{}", p.id);
            }
        }
    }

    /// The live tree holds what the data names: the built producers, the decisions-log rows, the
    /// STARTUP-SET rows, the 2 tests of part 6, and the files of parts 8c and 8d.
    #[test]
    fn the_sources_are_in_this_tree() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dl = std::fs::read_to_string(root.join(DL)).unwrap();
        let set = std::fs::read_to_string(root.join(STARTUP_SET)).unwrap();
        for p in ITEMS.iter().flat_map(|i| i.parts) {
            if let Producer::Built { path, .. } = p.producer {
                assert!(root.join(path).exists(), "{}: {path}", p.id);
            }
            for s in p.sources {
                match *s {
                    Source::File(f) if !f.contains('<') => {
                        assert!(root.join(f).is_file(), "{}: {f}", p.id);
                    }
                    Source::Row { file, id } if file == DL => {
                        assert!(dl_row(&dl, id).is_ok(), "{}: {id}", p.id);
                    }
                    Source::Row { file, id } if file == STARTUP_SET => {
                        assert!(set_row(&set, id).is_some(), "{}: {id}", p.id);
                    }
                    Source::Row { file, .. } => panic!("{}: a row of {file}", p.id),
                    _ => {}
                }
            }
        }
        assert!(dl_row(&dl, REGION_ROW).is_ok());
        let cli = std::fs::read_to_string(root.join(CLI_TESTS)).unwrap();
        for t in NESTING_TESTS {
            assert!(cli.contains(&format!("fn {t}()")), "{t}");
        }
        let ci = std::fs::read_to_string(root.join(".github/workflows/ci.yml")).unwrap();
        assert!(ci.contains("--test nesting_caps --test cli"));
        assert!(ci.contains("echo \"m0-exit start: nesting_caps cli\""));
        assert!(ci.contains("matrix.name != 'windows-x64'"));
    }

    /// No input on the fixture tree: 8c and 8d PASS, 6, 7 and 8e NOT-RUN, the other parts OPEN;
    /// every item but none PASS, so the result is not PASS.
    #[test]
    fn the_fixture_with_no_input() {
        let r = repo("none");
        let rep = run_args(&r, &[]);
        let want = [
            ("1", Status::Open),
            ("2a", Status::Open),
            ("2b", Status::Open),
            ("3a", Status::Open),
            ("3b", Status::Open),
            ("4a", Status::Open),
            ("4b", Status::Open),
            ("5a", Status::Open),
            ("5b", Status::Open),
            ("6", Status::NotRun),
            ("7", Status::NotRun),
            ("8a", Status::Open),
            ("8b", Status::Open),
            ("8c", Status::Pass),
            ("8d", Status::Pass),
            ("8e", Status::NotRun),
        ];
        for (id, s) in want {
            let c = part(&rep, id);
            assert_eq!(c.status, s, "{id}: {}", c.evidence);
        }
        let states: Vec<Status> = rep.items.iter().map(|(s, _)| *s).collect();
        use Status::{NotRun, Open};
        assert_eq!(
            states,
            [Open, Open, Open, Open, Open, NotRun, NotRun, NotRun]
        );
        assert_eq!(rep.missing_inputs.len(), 4, "{:?}", rep.missing_inputs);
        assert_eq!(
            rep.missing_producers.len(),
            12,
            "{:?}",
            rep.missing_producers
        );
        assert!(
            rep.markdown
                .contains(&format!("Tree at commit `{}`", r.head))
        );
        assert!(rep.markdown.contains(
            "16 in all; 2 PASS, 0 FAIL, 11 OPEN, 3 NOT-RUN. 12 parts have no producer yet; 8 of them have no reader either."
        ));
        assert!(part(&rep, "2a").evidence.starts_with("not built"));
        assert!(
            part(&rep, "1").evidence.contains("row `ep9-e-0` is TBD"),
            "{}",
            part(&rep, "1").evidence
        );
        let c = part(&rep, "8c");
        assert!(
            c.evidence
                .contains("vscode-base-editor 1990 / 2000 = 99.500%"),
            "{}",
            c.evidence
        );
        assert!(c.evidence.contains("counted once at `01234567…34567`"));
        let c = part(&rep, "8d");
        assert!(
            c.evidence.contains("class-receiver (R12) 0.405%")
                && c.evidence.contains("D18 off-ramp (R12 form): not tripped"),
            "{}",
            c.evidence
        );
    }

    /// Parts 1, 2b, 8a: a pinned row is still OPEN (no gate reader); a missing row and a
    /// work-tree change are OPEN with the reason.
    #[test]
    fn startup_rows_are_open() {
        let r = repo_with("startup", |root| {
            write(
                root,
                STARTUP_SET,
                "ep9-e-0 pinned node:24\ntypescript-js-1-call TBD -\n",
            );
        });
        let rep = run_args(&r, &[]);
        let c = part(&rep, "1");
        assert_eq!(c.status, Status::Open);
        assert!(
            c.evidence.contains("is pinned, but no reader"),
            "{}",
            c.evidence
        );
        let c = part(&rep, "2b");
        assert!(
            c.evidence.contains("has no row `tsc/small-project`"),
            "{}",
            c.evidence
        );
        write(&r.root, STARTUP_SET, "changed\n");
        let c = part(&run_args(&r, &[]), "8a");
        assert_eq!(c.status, Status::Open);
        assert!(c.evidence.contains("work-tree change"), "{}", c.evidence);
    }

    /// Part 6: 3 good fresh logs, each from its own runner, PASS; one log (or one runner's log)
    /// for 2 targets is OPEN; a FAILED test is FAIL; a log with no such test is NOT-RUN; a stale
    /// or dirty log is OPEN; a missing target is NOT-RUN.
    #[test]
    fn part6_states() {
        let r = repo("nesting");
        let good = nesting_text(&r.head, 0, "ok");
        let c = part(&run_args(&r, &nesting_args(&r, &good)), "6");
        assert_eq!(c.status, Status::Pass, "{}", c.evidence);
        assert!(c.evidence.contains("2 of 2 tests ok"));
        assert!(c.evidence.contains("this tree (HEAD)"));
        assert!(c.evidence.contains("windows-x64: no nesting log"));
        for t in NESTING_TARGETS {
            assert!(c.evidence.contains(&format!("{t} PASS")), "{}", c.evidence);
        }

        // One log for 2 targets (the linux-x64 log given for linux-arm64 too): the later
        // target is OPEN, the earlier one keeps its state.
        let mac = input(&r, "mac.log", &on_runner(&good, "macos-arm64"));
        let x64 = input(&r, "x64.log", &on_runner(&good, "linux-x64"));
        let x64_crlf = input(
            &r,
            "x64-crlf.log",
            &on_runner(&good, "linux-x64").replace('\n', "\r\n"),
        );
        let args = |arm64: &str| -> Vec<String> {
            [
                ("macos-arm64", mac.as_str()),
                ("linux-x64", x64.as_str()),
                ("linux-arm64", arm64),
            ]
            .iter()
            .flat_map(|(t, p)| ["--nesting".to_string(), format!("{t}={p}")])
            .collect()
        };
        let c = part(&run_args(&r, &args(x64.as_str())), "6");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("linux-x64 PASS"), "{}", c.evidence);
        assert!(c.evidence.contains("linux-arm64 OPEN: "), "{}", c.evidence);
        assert!(
            c.evidence.contains("the same bytes as the linux-x64 log"),
            "{}",
            c.evidence
        );
        // The same runner's log in other bytes (CRLF line ends): the same source line, OPEN.
        let c = part(&run_args(&r, &args(x64_crlf.as_str())), "6");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("linux-x64 PASS"), "{}", c.evidence);
        assert!(
            c.evidence
                .contains("the same m1-exit source line (runner host) as the linux-x64 log"),
            "{}",
            c.evidence
        );

        let bad = nesting_text(&r.head, 0, "FAILED");
        let c = part(&run_args(&r, &nesting_args(&r, &bad)), "6");
        assert_eq!(c.status, Status::Fail, "{}", c.evidence);

        let old = good.replace("deep_recursion_100k_uncaught_exits_1", "other_test");
        let c = part(&run_args(&r, &nesting_args(&r, &old)), "6");
        assert_eq!(c.status, Status::NotRun, "{}", c.evidence);

        let stale = nesting_text("ffffffffffffffffffffffffffffffffffffffff", 0, "ok");
        let c = part(&run_args(&r, &nesting_args(&r, &stale)), "6");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("stale input"), "{}", c.evidence);

        let dirty = nesting_text(&r.head, 2, "ok");
        let c = part(&run_args(&r, &nesting_args(&r, &dirty)), "6");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);

        let killed = good.replace("m0-exit status: 0\n", "");
        let c = part(&run_args(&r, &nesting_args(&r, &killed)), "6");
        assert_eq!(c.status, Status::Fail, "{}", c.evidence);

        let mut two = nesting_args(&r, &good);
        two.truncate(4);
        let rep = run_args(&r, &two);
        assert_eq!(part(&rep, "6").status, Status::NotRun);
        assert_eq!(rep.missing_inputs.len(), 2, "{:?}", rep.missing_inputs);
    }

    /// Part 7: P3 and P5 read in a committed file PASS (a tripped gate is named); a missing row
    /// or a file that is not committed is OPEN.
    #[test]
    fn part7_states() {
        let table = |p5: &str| {
            format!("| Gate | Result |\n|---|---|\n| P3 | not tripped |\n| P5 | {p5} |\n")
        };
        let r = repo_with("pgates", |root| {
            write(root, "docs/measurements/p-gates.md", &table("tripped"));
            write(
                root,
                "docs/measurements/p-gates-p3.md",
                "| Gate | Result |\n|---|---|\n| P3 | not tripped |\n",
            );
        });
        let p = r
            .root
            .join("docs/measurements/p-gates.md")
            .display()
            .to_string();
        let c = part(&run_args(&r, &["--p-gates".into(), p]), "7");
        assert_eq!(c.status, Status::Pass, "{}", c.evidence);
        assert!(c.evidence.contains("P3 not tripped, P5 tripped"));
        assert!(
            c.evidence.contains("tripped: P5; option D"),
            "{}",
            c.evidence
        );

        let p = r
            .root
            .join("docs/measurements/p-gates-p3.md")
            .display()
            .to_string();
        let c = part(&run_args(&r, &["--p-gates".into(), p]), "7");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("no P5 row"));

        let p = input(&r, "p.md", &table("not tripped"));
        let c = part(&run_args(&r, &["--p-gates".into(), p]), "7");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("not committed"));
    }

    /// Part 8c: a group under the line is FAIL; another head, a missing row, a gate word that
    /// does not match, an extra group or a work-tree change is OPEN.
    #[test]
    fn part8c_states() {
        let json = std::fs::read_to_string(fixture().join(HINT_JSON)).unwrap();
        let under = json
            .replace(
                "\"value_joined\":1990,\"value_nodes\":2000,\"share\":99.5000,\"gate\":\"PASS\"",
                "\"value_joined\":1989,\"value_nodes\":2000,\"share\":99.4500,\"gate\":\"FAIL\"",
            )
            .replace(
                "\"gate\":\"PASS\",\"off_ramp",
                "\"gate\":\"FAIL\",\"off_ramp",
            );
        assert_ne!(under, json);
        let r = repo_with("under", |root| write(root, HINT_JSON, &under));
        let c = part(&run_args(&r, &[]), "8c");
        assert_eq!(c.status, Status::Fail, "{}", c.evidence);
        assert!(c.evidence.contains("1989 / 2000 = 99.450%"));

        // The JSON says PASS for a group under the line.
        let word = json.replace(
            "\"value_joined\":1990,\"value_nodes\":2000",
            "\"value_joined\":1989,\"value_nodes\":2000",
        );
        let r = repo_with("word", |root| write(root, HINT_JSON, &word));
        let c = part(&run_args(&r, &[]), "8c");
        assert_eq!(c.status, Status::Fail, "{}", c.evidence);
        assert!(c.evidence.contains("does not match"), "{}", c.evidence);

        let other = json.replace(FIX_HEAD, "1123456789abcdef0123456789abcdef01234567");
        let r = repo_with("head", |root| write(root, HINT_JSON, &other));
        let c = part(&run_args(&r, &[]), "8c");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("not the head"), "{}", c.evidence);

        let dl = std::fs::read_to_string(fixture().join(DL)).unwrap();
        let no_read = dl.replace("| A1H-HINTSET-READ-2 |", "| OTHER |");
        let r = repo_with("row", |root| write(root, DL, &no_read));
        let rep = run_args(&r, &[]);
        for id in ["8c", "8d"] {
            let c = part(&rep, id);
            assert_eq!(c.status, Status::Open, "{}", c.evidence);
            assert!(
                c.evidence.contains("no row A1H-HINTSET-READ-2"),
                "{}",
                c.evidence
            );
        }

        let drops = json.replace("\"drops_only\":false", "\"drops_only\":true");
        let r = repo_with("drops", |root| write(root, HINT_JSON, &drops));
        assert_eq!(part(&run_args(&r, &[]), "8c").status, Status::Open);

        let fewer = "ts-compiler pinned a\nvscode-base-editor pinned b\nhono TBD -\n";
        let r = repo_with("extra", |root| write(root, HINT_SET, fewer));
        let c = part(&run_args(&r, &[]), "8c");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(
            c.evidence.contains("hono is not a pinned group"),
            "{}",
            c.evidence
        );

        let r = repo("edit");
        write(&r.root, HINT_JSON, &json.replace("1990", "1999"));
        let c = part(&run_args(&r, &[]), "8c");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("work-tree change"), "{}", c.evidence);

        let r = repo_with("gone", |root| {
            std::fs::remove_file(root.join("scripts/hint-set-run.sh")).unwrap();
        });
        let c = part(&run_args(&r, &[]), "8c");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(
            c.evidence
                .contains("the producer scripts/hint-set-run.sh is not in this tree")
        );
    }

    /// Part 8d: no report, another title or a missing share is OPEN.
    #[test]
    fn part8d_states() {
        let r = repo_with("no-report", |root| {
            std::fs::remove_file(root.join(PRECISION_MD)).unwrap();
        });
        let c = part(&run_args(&r, &[]), "8d");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("is not in HEAD"), "{}", c.evidence);

        let r = repo_with("title", |root| write(root, PRECISION_MD, "# Other\n"));
        assert_eq!(part(&run_args(&r, &[]), "8d").status, Status::Open);

        let json = std::fs::read_to_string(fixture().join(HINT_JSON)).unwrap();
        let no_share = json.replacen("\"slot_found_share\":0.1536,", "", 1);
        let r = repo_with("share", |root| write(root, HINT_JSON, &no_share));
        let rep = run_args(&r, &[]);
        let c = part(&rep, "8d");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(
            c.evidence
                .contains("ts-compiler: precision.slot_found_share is not a share")
        );
        // The join gate does not read the shares.
        assert_eq!(part(&rep, "8c").status, Status::Pass);
    }

    /// Part 8e: a report with no K-A5v-cov row is OPEN; with a row of the code list that is in
    /// the decisions log, PASS; without the producer row, OPEN.
    #[test]
    fn part8e_states() {
        let report = "docs/measurements/2026-12-09-sp-region-coverage.md";
        let r = repo_with("region", |root| {
            write(root, report, "# SP-RegionCoverage (fixture)\n");
            let dl = std::fs::read_to_string(root.join(DL)).unwrap();
            write(
                root,
                DL,
                &format!("{dl}| K-COV-TEST | (fixture) K-A5v-cov applied. | - | - |\n"),
            );
        });
        let c = part(&run_args(&r, &[]), "8e");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(
            c.evidence.contains("K-A5v-cov is not applied"),
            "{}",
            c.evidence
        );
        let o = Options {
            k_a5v_cov_rows: &["K-COV-TEST"],
            ..opts(&r, &[])
        };
        let c = part(&run(&o).unwrap(), "8e");
        assert_eq!(c.status, Status::Pass, "{}", c.evidence);
        assert!(c.evidence.contains(report));
        let o = Options {
            k_a5v_cov_rows: &["K-COV-MISSING"],
            ..opts(&r, &[])
        };
        assert_eq!(part(&run(&o).unwrap(), "8e").status, Status::Open);

        let dl = std::fs::read_to_string(fixture().join(DL)).unwrap();
        let r = repo_with("region-row", |root| {
            write(
                root,
                DL,
                &dl.replace("| A1H-D7-REGION-FACTS |", "| OTHER |"),
            );
        });
        let c = part(&run_args(&r, &[]), "8e");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
    }

    /// The row head reader: the first full commit after `Head:`.
    #[test]
    fn row_head_reads_the_prereg_form() {
        assert_eq!(
            row_head(&format!(
                "| X | a. Head: m2m16/a1h-4-6 {FIX_HEAD}. Pins: b |"
            )),
            Some(FIX_HEAD)
        );
        assert_eq!(row_head("| X | Head: abc. Pins |"), None);
        assert_eq!(row_head("| X | no head |"), None);
    }
}

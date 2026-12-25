//! `cargo xtask m4-exit` (M4 exit check, docs/plan/09-milestones.md section 2.2, M4 exit 1-8;
//! lane L2, the code half of the forward plan row M5-RF): the 8 M4 exit items in one column,
//! each with a state. Where a part has no producer yet, the report says what it needs.
//!
//! ```text
//! cargo xtask m4-exit --out m4-exit.md [--root <git top dir>]
//!     [--nesting <target>=<log>]...  nesting.log of the CI artifact m0-exit-inputs-<target>   item 6
//!     [--log <target>=<log>]...      m4-exit.log of the same artifact                         items 5, 6, 8b
//!     [--g13 <target>=<json>]...     a JSON of tools/bench/startup/g13.mjs                     items 1, 2b, 8a
//!     [--tools <target>=<json>]...   a report of tools/m4-tools/run.mjs                        item 3
//!     [--p-gates <tree path>]        a committed P-gate file with the rows P3 and P5         item 7
//! ```
//!
//! The targets are the CI matrix names: macos-arm64, linux-x64, linux-arm64, windows-x64. `--g13` can
//! stand more than once for a target: one JSON for each build, or one for some of the rows.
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
//! | OPEN | not built (no producer: the report names it), or the data cannot be read, is in another form or is stale, or it is a speed number of a machine that is no gate host ("provisional") |
//! | NOT-RUN | a reader exists, but there is no data yet: an input that was not given (part 7: its producer is not built either; the report names it), or no report in the tree |
//!
//! The tool never makes a PASS from no data. It reads a tree source only when the work tree
//! holds HEAD's bytes of it (else OPEN). A built producer must be in the tree (else OPEN). The
//! tree root is `--root`, or the git top dir of the current dir (`exit::default_root`). A
//! `--root` below the git top dir is a usage error: git reads `HEAD:<path>` from the top dir, but
//! the tool would read `<root>/<path>`, a file that git did not check (Codex r1 F4).
//!
//! | Part | Reader |
//! |---|---|
//! | 1, 2b, 8a | `--g13` (`startup.rs`): the row of the part in a JSON with the pins that STARTUP-SET has at HEAD. Best of N against the line, on macos-arm64 and linux-x64; the other targets stand beside it. Without a gate host in a quiet window the state is OPEN: "provisional", with "met" or "NOT MET" |
//! | 2a | says "not built": whether M4 builds a snapshot is a question to the owner |
//! | 3a, 3b | `--tools` (`tools.rs`): the form of tools/m4-tools/README.md. On each target a run in T0 with the pinned package and input, no shim, and every file equal to node |
//! | 4a, 4b | none: not built (OPEN) |
//! | 5a, 5b | `--log` (`log.rs`): the scripts of tools/cdp pass in T0 and with every function in T1, on each target, and the run ended with status 0 (or a `FAIL` line of another script says why not) |
//! | 6 | `--nesting`: the cargo run `nesting_caps cli` exited 0 and printed `ok` for the 2 tests of [`NESTING_TESTS`], and the log has the m1-exit form (start and status lines, no cargo failure). `--log`: the part "recursion" has `ok` for the 4 tests of `RECURSION_TESTS`: each kind of call, one process for each |
//! | 8b | `--log`: each of the 37 rows of expectations/a1-invalidation.txt has `ok` for its test in each place that the row names, on each target. A row that waits for another lane, or whose test does not exist yet, is OPEN |
//! | 7 | `--p-gates`: one row each for P3 and P5 with the result `not tripped` or `tripped` (the m2-exit P-gate reader), in a file that HEAD holds, with no work-tree change (`m3_exit::same_as_head`). The path is a tree path: relative to the root (not to the current dir), or an absolute path in the root (Codex r1 F1). A tripped gate is named in the evidence and does not change the state (as m2-exit item 9) |
//! | 8c | the counted HINT-SET run: the rows [`PREREG_ROW`], [`READ_ROW`] and [`MERGE_ROW`] are in the decisions log; the JSON's sha256 is the one that [`MERGE_ROW`] records for it (Codex r1 F3); the JSON is of the `hint_set` tool, not drops only, line 99.5%, P = 80, and of the head that the prereg row names; each pinned group of `expectations/hint-set.txt` is in it once, read `ok`, and joins >= 99.5% of its value nodes (recounted; the JSON's gate words must agree) |
//! | 8d | the report file starts with its SP-HintPrecision title and names the sha256 of the counted JSON (Codex r1 F3); the JSON passes the 8c run checks, and each pinned group has the 5 shares of [`PRECISION_KEYS`]; the D18 off-ramp line is printed |
//! | 8e | a `docs/measurements/<date>-sp-region-coverage.md` report (the name of tools/hint-set/region/README.md step 8) with its title, and a decisions-log row of the code list [`K_A5V_COV_ROWS`] that applies K-A5v-cov and names the newest report. No report: NOT-RUN |
//!
//! Provenance of a log or JSON: it names its CI target, a full commit, dirty 0, pinned forks and a
//! clean build of `ep9` from that commit, and it is fresh in [`nesting_paths`] (nesting.log) or in
//! [`input_paths`] (the others), or its tree ids of them equal HEAD's: a merge commit of CI. An input
//! that fails this is OPEN, whatever its test lines say (Codex r1 F6).
//!
//! Parts 8c and 8d read the run that was counted once (rule 96). The reader does not ask for a
//! run at HEAD.
//!
//! Exit 0 when every item is PASS, 1 otherwise, 2 on a usage error or an input file that cannot
//! be read.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use crate::exit::cross::fresh_since;
use crate::exit::forks;
use crate::exit::json::{Json, parse_json};
use crate::exit::logs::{Invocation, cargo_failure, invocation_check, invocations};
use crate::exit::report::{Cell, Status, cell, not_given, short, some_paths};
use crate::exit::t262::pct;
use crate::exit::{git, read};
use crate::m1_exit::{Source as LogSource, same_trees as same_log_trees};
use crate::m2_exit::{ENGINE_PATHS, P_RESULTS, because, is_full_sha, p_gate_rows};
use crate::m3_exit::{same_as_head, whole};

mod log;
mod startup;
mod tools;

#[cfg(test)]
mod reader_tests;

/// The CI matrix names.
const TARGETS: [&str; 4] = ["macos-arm64", "linux-x64", "linux-arm64", "windows-x64"];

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
const REGION_TITLE: &str = "# SP-RegionCoverage";
/// The prereg row of the counted HINT-SET run: its text names the head (`Head: <branch> <sha>`).
const PREREG_ROW: &str = "A1H-HINTSET-PREREG-2";
/// The read row of that run.
const READ_ROW: &str = "A1H-HINTSET-READ-2";
/// The merge row of the AOT lane: its Evidence records the sha256 of [`HINT_JSON`]
/// (`` `<HINT_JSON>` sha256 <64 hex> ``).
const MERGE_ROW: &str = "AOT-MERGE";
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
/// Part 8e: the decisions-log rows that apply K-A5v-cov to an SP-RegionCoverage report. While none
/// of them is in the decisions log, part 8e reads OPEN.
const K_A5V_COV_ROWS: &[&str] = &["M4-REGION-COV-READ"];

/// Part 6: the tests of the M4 exit 6 forms (their doc says "M4 exit 6").
const CLI_TESTS: &str = "crates/ep9_cli/tests/cli.rs";
const NESTING_TESTS: [&str; 2] = [
    "deep_recursion_100k_through_native_frames",
    "deep_recursion_100k_uncaught_exits_1",
];
/// The label of the cargo run of the 2 tests in nesting.log.
const NESTING_RUN: &str = "nesting_caps cli";
const NESTING_HOW: &str = "the nesting.log of the CI artifact m0-exit-inputs-<target> (the test262 job, step \"nesting caps (m0-exit item 7 log)\")";
/// Why a log with no `m4-exit target:` line is OPEN (Codex r1 F2).
const NO_TARGET: &str = "the log does not name its CI target (a log from before route CI-NESTING-TARGET), so it is no proof of this target";
/// Part 6 (Codex r1 F5): the paths besides [`ENGINE_PATHS`] whose change after the commit of a
/// nesting log makes it stale: the cargo config dir (cargo merges `.cargo/config.toml` into each
/// build) and the CI file of the step.
const NESTING_EXTRA_PATHS: [&str; 2] = [".cargo", ".github/workflows/ci.yml"];

/// The tools that make the other inputs (`--log`, `--g13`, `--tools`): a session, a check or a timer
/// that changed since makes an input stale too.
const TOOL_PATHS: [&str; 6] = [
    "scripts/m4-exit-log.sh",
    ".github/scripts/rt-guards.mjs",
    "tools/cdp",
    "tools/m4-tools",
    "tools/bench/startup/g13.mjs",
    "tools/bench/startup/starts.rs",
];

/// What nesting.log is made of: [`ENGINE_PATHS`] and [`NESTING_EXTRA_PATHS`]. Its trees line names no
/// id of the extra paths; its target line does.
fn nesting_paths() -> Vec<&'static str> {
    ENGINE_PATHS
        .iter()
        .chain(&NESTING_EXTRA_PATHS)
        .copied()
        .collect()
}

/// What the other inputs are made of: [`nesting_paths`] and [`TOOL_PATHS`].
fn input_paths() -> Vec<&'static str> {
    let mut v = nesting_paths();
    v.extend(TOOL_PATHS);
    v
}

/// Part 7 (01-front-end.md P-gates: P3 and P5 at M4 exit).
const P_GATES: [&str; 2] = ["P3", "P5"];
const P_GATES_HOW: &str = "a committed docs/measurements/<date>-p-gates*.md: the first table with Gate and Result columns, one row each for P3 and P5 (Result: not tripped or tripped)";

const USAGE: &str = "usage: cargo xtask m4-exit --out <file.md> [--root <git top dir>] \
     [--nesting <target>=<log>]... [--log <target>=<log>]... [--g13 <target>=<json>]... \
     [--tools <target>=<json>]... [--p-gates <tree path>]";

/// The source of the parts that read the M4 exit log.
const M4_LOG: Source = Source::Artifact {
    name: "m0-exit-inputs-<target>",
    file: "m4-exit.log",
    flag: "--log <target>=<log>",
};
const G13: Source = Source::Input {
    flag: "--g13 <target>=<json>",
    form: "a JSON of tools/bench/startup/g13.mjs with the row",
};
const TOOLS: Source = Source::Input {
    flag: "--tools <target>=<json>",
    form: "a report of tools/m4-tools/run.mjs (tools/m4-tools/README.md)",
};
const G13_PRODUCER: Producer = Producer::Built {
    path: "tools/bench/startup/g13.mjs",
    how: "pairs of whole processes in turn, 20 rounds or more, the rows of STARTUP-SET. No CI job runs it, because a number of a CI machine is provisional: a gate read needs a gate host (tools/bench/hosts)",
};
const TOOLS_PRODUCER: Producer = Producer::Built {
    path: "tools/m4-tools/run.mjs",
    how: "tsc and prettier in ep9 and in node, and a compare of every file (lane tools-gate)",
};
const CDP_PRODUCER: Producer = Producer::Built {
    path: "crates/ep9_cli/tests/cdp.rs",
    how: "the scripts of tools/cdp against ep9 with its debugger (lane debugger); scripts/m4-exit-log.sh runs them once this file is there",
};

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
            sources: &[
                Source::Row {
                    file: STARTUP_SET,
                    id: "ep9-e-0",
                },
                G13,
            ],
            producer: G13_PRODUCER,
            reader: Some(startup::startup_row),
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
                reader: Some(snapshot),
            },
            Part {
                id: "2b",
                line: "Warm `tsc` with code cache >= 1.5x faster than cold (est.)",
                sources: &[
                    Source::Row {
                        file: STARTUP_SET,
                        id: "tsc/small-project",
                    },
                    G13,
                ],
                producer: G13_PRODUCER,
                reader: Some(startup::startup_row),
            },
        ],
    },
    Item {
        title: "tsc and prettier gates (07-runtime.md section 6)",
        parts: &[
            Part {
                id: "3a",
                line: "typescript@6.0.3 `tsc` builds a reference project; the output equals node",
                sources: &[TOOLS],
                producer: TOOLS_PRODUCER,
                reader: Some(tools::tool_gate),
            },
            Part {
                id: "3b",
                line: "prettier formats a 100-file corpus; the output equals node",
                sources: &[TOOLS],
                producer: TOOLS_PRODUCER,
                reader: Some(tools::tool_gate),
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
                sources: &[M4_LOG],
                producer: CDP_PRODUCER,
                reader: Some(log::cdp_session),
            },
            Part {
                id: "5b",
                line: "The session runs the R18 debugger probes (B28, B28c, interrupt-poll `Runtime.evaluate`) under `--force-tier` for each tier: a local write lands in a T0 frame or returns a protocol error; no wrong-type read and no crash",
                sources: &[M4_LOG],
                producer: CDP_PRODUCER,
                reader: Some(log::cdp_probes),
            },
        ],
    },
    Item {
        title: "100k-deep JS recursion gives RangeError; the process stays alive",
        parts: &[Part {
            id: "6",
            line: "100k-deep JS recursion gives RangeError. The process stays alive",
            sources: &[
                Source::Artifact {
                    name: "m0-exit-inputs-<target>",
                    file: "nesting.log",
                    flag: "--nesting <target>=<log>",
                },
                M4_LOG,
            ],
            producer: Producer::Built {
                path: CLI_TESTS,
                how: "its tests deep_recursion_100k_through_native_frames and deep_recursion_100k_uncaught_exits_1, and tests/recursion.rs beside it (103 kinds of call, one process for each, in T0 and in T1). The CI job test262 writes their output to nesting.log and m4-exit.log of the artifact m0-exit-inputs-<target>",
            },
            reader: Some(log::recursion),
        }],
    },
    Item {
        title: "P3 and P5 checked",
        parts: &[Part {
            id: "7",
            line: "P3 and P5 checked (01-front-end.md P-gates)",
            sources: &[Source::Input {
                flag: "--p-gates <tree path>",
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
                sources: &[
                    Source::Row {
                        file: STARTUP_SET,
                        id: "typescript-js-1-call",
                    },
                    G13,
                ],
                producer: G13_PRODUCER,
                reader: Some(startup::startup_row),
            },
            Part {
                id: "8b",
                line: "100% of invalidation tests pass",
                sources: &[Source::File(log::INVALIDATION), M4_LOG],
                producer: Producer::Built {
                    path: "scripts/m4-exit-log.sh",
                    how: "the tests of the list in ep9_unit, ep9_cli and ep9c, and the lock guard of rt-guards.mjs; the CI job test262, step \"M4 exit log\"",
                },
                reader: Some(log::invalidation),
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
                    Source::Row {
                        file: DL,
                        id: MERGE_ROW,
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
                    Source::Row {
                        file: DL,
                        id: MERGE_ROW,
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
                    path: "tools/hint-set/region/run.sh",
                    how: "region-facts and the CPU profiles of the HINT-SET groups (DL A1H-D7-REGION-FACTS); the steps are in tools/hint-set/region/README.md. The report and the K-A5v-cov row are written from its tables",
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
    /// (CI matrix name, path), one per target; `g13` can have more of one target.
    nesting: Vec<(String, PathBuf)>,
    logs: Vec<(String, PathBuf)>,
    tools: Vec<(String, PathBuf)>,
    g13: Vec<(String, PathBuf)>,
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
            "--nesting" | "--log" | "--tools" | "--g13" => {
                let v = val()?;
                let (t, p) = v
                    .split_once('=')
                    .filter(|(_, p)| !p.is_empty())
                    .ok_or_else(|| format!("{a} needs <target>=<file>, not {v:?}"))?;
                if !TARGETS.contains(&t) {
                    return Err(format!("{a} {t}: not a CI target ({})", TARGETS.join(", ")));
                }
                let (list, many) = match a.as_str() {
                    "--nesting" => (&mut o.nesting, false),
                    "--log" => (&mut o.logs, false),
                    "--tools" => (&mut o.tools, false),
                    _ => (&mut o.g13, true),
                };
                if !many && list.iter().any(|(x, _)| x == t) {
                    return Err(format!("{a} {t} given twice; give one file per target"));
                }
                list.push((t.to_string(), PathBuf::from(p)));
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
    /// CI matrix name -> (path, text or JSON).
    nesting: BTreeMap<String, (PathBuf, String)>,
    logs: BTreeMap<String, (PathBuf, String)>,
    tools: BTreeMap<String, (PathBuf, Json)>,
    g13: Vec<(String, PathBuf, Json)>,
    /// `--p-gates`: (the path as given, its tree path ([`tree_path`]; None: not in the root),
    /// the text).
    p_gates: Option<(PathBuf, Option<String>, String)>,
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
    top_dir(&o.root)?;
    let texts = |list: &[(String, PathBuf)]| {
        list.iter()
            .map(|(t, p)| Ok((t.clone(), (p.clone(), read(p)?))))
            .collect::<Result<BTreeMap<_, _>, String>>()
    };
    let json = |p: &PathBuf| parse_json(&read(p)?).map_err(|e| format!("{}: {e}", p.display()));
    let p_gates = match &o.p_gates {
        Some(p) => {
            let rel = tree_path(&o.root, p);
            let text = read(&rel.as_ref().map_or_else(|| p.clone(), |r| o.root.join(r)))?;
            Some((p.clone(), rel, text))
        }
        None => None,
    };
    let c = Ctx {
        root: o.root.clone(),
        nesting: texts(&o.nesting)?,
        logs: texts(&o.logs)?,
        tools: o
            .tools
            .iter()
            .map(|(t, p)| Ok((t.clone(), (p.clone(), json(p)?))))
            .collect::<Result<_, String>>()?,
        g13: o
            .g13
            .iter()
            .map(|(t, p)| Ok((t.clone(), p.clone(), json(p)?)))
            .collect::<Result<_, String>>()?,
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
    for t in TARGETS {
        let mut need = |given: bool, what: String, how: &str| {
            if !given {
                missing_inputs.push(format!("{what}: {}", how.replace("<target>", t)));
            }
        };
        need(
            c.nesting.contains_key(t),
            format!("--nesting {t}=<log> (item 6)"),
            NESTING_HOW,
        );
        need(
            c.logs.contains_key(t),
            format!("--log {t}=<log> (items 5, 6, 8b)"),
            log::LOG_HOW,
        );
        need(
            c.tools.contains_key(t),
            format!("--tools {t}=<json> (item 3)"),
            tools::TOOLS_HOW,
        );
        need(
            c.g13.iter().any(|(x, ..)| x == t) || !startup::HARD.contains(&t),
            format!("--g13 {t}=<json> (items 1, 2b, 8a)"),
            startup::G13_HOW,
        );
    }
    if c.p_gates.is_none() {
        missing_inputs.push(format!("--p-gates <tree path> (item 7): {P_GATES_HOW}"));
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

/// Codex r1 F4: the root must be the git top dir. `same_as_head` asks git for `HEAD:<path>`,
/// which git reads from the top dir, but its `git diff` and the read take `<root>/<path>`: from a
/// sub dir, an untracked copy there would read as HEAD's file. Err is the usage error. A dir that
/// is not in a git work tree passes here; each tree read of it is OPEN.
fn top_dir(root: &Path) -> Result<(), String> {
    match git(root, &["rev-parse", "--show-prefix"]) {
        None => Ok(()),
        Some(prefix) => Err(format!(
            "--root {}: not the git top dir (it is `{prefix}` below it); give the top dir\n{USAGE}",
            root.display()
        )),
    }
}

/// Codex r1 F1: the tree path (`a/b`) of an input path: a relative path is relative to the root
/// (not to the current dir); an absolute path must be in the root. None: the path is not in the
/// root (a `..` part, or an absolute path elsewhere).
fn tree_path(root: &Path, p: &Path) -> Option<String> {
    let rel = if p.is_relative() {
        p.to_path_buf()
    } else {
        let canon = |x: &Path| std::fs::canonicalize(x).ok();
        match p.strip_prefix(root) {
            Ok(r) => r.to_path_buf(),
            Err(_) => canon(p)?.strip_prefix(canon(root)?).ok()?.to_path_buf(),
        }
    };
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str()?.to_string()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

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

// ---- part 2a, and the shared half of the readers ---------------------------------------------

fn snapshot(_c: &Ctx, _p: &Part) -> Cell {
    cell(
        Status::Open,
        "not built: ep9 has no start-up snapshot. Whether M4 builds one is a question to the owner",
    )
}

/// One cell from a cell for each target (or for each target and build).
fn join(cells: Vec<(String, Cell)>) -> Cell {
    let status = cells.iter().map(|(_, c)| c.status).max();
    let text: Vec<String> = cells
        .iter()
        .map(|(name, c)| format!("{name} {}: {}", c.status.name(), c.evidence))
        .collect();
    cell(status.unwrap_or(Status::Open), text.join(". "))
}

/// The provenance of a JSON: the fields `commit`, `dirty`, `tree`, `forks` and `engine` (the build
/// line of the tested `ep9`). Err is the OPEN reason.
fn json_fresh(root: &Path, j: &Json) -> Result<String, String> {
    let s = |k: &str| j.get(k).and_then(Json::str).map(str::to_string);
    let paths = input_paths();
    let id = |p: &&str| Some((p.to_string(), j.path(&["tree", p])?.str()?.to_string()));
    let mut src = LogSource::default();
    src.commit = s("commit");
    src.dirty = j.get("dirty").and_then(Json::bool);
    src.trees = paths.iter().filter_map(id).collect();
    src.forks = s("forks");
    let text = log_fresh(root, &src, &paths).map_err(|e| format!("stale input: {e}"))?;
    let want = format!("commit {} clean", src.commit.as_deref().unwrap_or(""));
    match s("engine") {
        Some(e) if e == want => Ok(text),
        e => Err(format!("the build line of its ep9 is {e:?}, not {want:?}")),
    }
}

/// The provenance of a log (the m1-exit source, trees and forks lines, and the ids of the target
/// line): a full commit, dirty 0, the forks pinned (on a tree with the shared fork check), and fresh
/// in `paths`, or its tree ids of those paths equal HEAD's (a CI merge commit). Err is the OPEN
/// reason.
fn log_fresh(root: &Path, s: &LogSource, paths: &[&str]) -> Result<String, String> {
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
    match fresh_since(root, commit, paths) {
        Ok(t) => Ok(format!("commit `{}`: {t}", short(commit))),
        Err(_) if same_log_trees(root, &s.trees, paths) => Ok(format!(
            "commit `{}`, not HEAD or its ancestor, but its ids of the paths equal HEAD's",
            short(commit)
        )),
        Err(e) => Err(e),
    }
}

// ---- part 7: P3 and P5 -----------------------------------------------------------------------

fn p_gates(c: &Ctx, _p: &Part) -> Cell {
    let Some((path, rel, md)) = &c.p_gates else {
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
    // Codex r1 F1: HEAD's bytes of a tree path, not an index entry (`git ls-files` lists a
    // staged file too) or a file of the current dir.
    let committed = match rel {
        Some(rel) => same_as_head(&c.root, &[rel.as_str()]),
        None => Err("it is not a file in the tree root".into()),
    };
    if let Err(e) = committed {
        status = status.max(Status::Open);
        why.push(e);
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

/// The sha256 that a decisions-log row records for the tree file `rel`
/// (`` `<rel>` sha256 <64 hex> ``), once. Err is the OPEN reason.
fn recorded_sha256(row: &str, id: &str, rel: &str) -> Result<String, String> {
    let mark = format!("`{rel}` sha256 ");
    let all: Vec<&str> = row
        .match_indices(&mark)
        .filter_map(|(i, _)| {
            row[i + mark.len()..]
                .split(|ch: char| !ch.is_ascii_alphanumeric())
                .next()
        })
        .collect();
    match all.as_slice() {
        [h] if h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) => {
            Ok(h.to_string())
        }
        [h] => Err(format!(
            "the row {id} records the sha256 of {rel} as {h:?}, not 64 hex digits"
        )),
        [] => Err(format!(
            "the row {id} records no sha256 of {rel} (`` `{rel}` sha256 <64 hex> ``)"
        )),
        _ => Err(format!(
            "the row {id} records {} sha256 of {rel}",
            all.len()
        )),
    }
}

/// SHA-256 (FIPS 180-4) of `data`, as 64 lower-case hex digits. xtask has no hash crate, and a
/// new one changes Cargo.lock (a switch-list path). The tests check it against the FIPS 180-2
/// examples and against the sha256 that the live [`MERGE_ROW`] records (made by `shasum`).
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&(data.len() as u64).wrapping_mul(8).to_be_bytes());
    // The padding makes the length a multiple of 64: no rest.
    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (wi, b) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *wi = u32::from_be_bytes(*b);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for (k, wi) in K.iter().zip(w) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(*k)
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

/// The counted run of parts 8c and 8d after its run checks: (JSON, its head, the pinned
/// groups, the JSON's sha256 as [`MERGE_ROW`] records it). Err is the OPEN reason.
fn hint_run(c: &Ctx) -> Result<(Json, String, Vec<String>, String), String> {
    let dl = tree_file(c, DL)?;
    let prereg = dl_row(&dl, PREREG_ROW)?;
    dl_row(&dl, READ_ROW)?;
    let want = row_head(prereg).ok_or_else(|| {
        format!("the row {PREREG_ROW} names no full head commit (`Head: <branch> <40 hex>`)")
    })?;
    // Codex r1 F3: the bytes of the counted run, not a JSON put in its place.
    let sha = recorded_sha256(dl_row(&dl, MERGE_ROW)?, MERGE_ROW, HINT_JSON)?;
    let text = tree_file(c, HINT_JSON)?;
    let got = sha256_hex(text.as_bytes());
    if got != sha {
        return Err(format!(
            "{HINT_JSON}: sha256 {got}, not the sha256 {sha} of the counted run ({DL} {MERGE_ROW})"
        ));
    }
    let j = parse_json(&text).map_err(|e| format!("{HINT_JSON}: {e}"))?;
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
    Ok((j, want.to_string(), pinned, sha))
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
    let (j, head, pinned, sha) = match hint_run(c) {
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
            "{HINT_JSON}: {}; line {GATE_LINE}% per pinned group (value form); the run counted once at `{}` ({DL} {PREREG_ROW}, read in {READ_ROW}; sha256 `{}` as in {MERGE_ROW}){}",
            if read.is_empty() {
                "no group read".to_string()
            } else {
                read.join(", ")
            },
            short(&head),
            short(&sha),
            because(&why)
        ),
    )
}

fn hint_precision(c: &Ctx, _p: &Part) -> Cell {
    let mut why = Vec::new();
    let report = match tree_file(c, PRECISION_MD) {
        Ok(t) if t.starts_with(PRECISION_TITLE) => Some(t),
        Ok(_) => {
            why.push(format!(
                "{PRECISION_MD} does not start with {PRECISION_TITLE:?}"
            ));
            None
        }
        Err(e) => {
            why.push(format!("{PRECISION_MD}: {e}"));
            None
        }
    };
    let (j, _, pinned, sha) = match hint_run(c) {
        Ok(x) => x,
        Err(e) => {
            why.push(e);
            return cell(Status::Open, why.join("; "));
        }
    };
    // Codex r1 F3: the report of the counted run names the sha256 of its JSON.
    if report.is_some_and(|t| !t.contains(sha.as_str())) {
        why.push(format!(
            "{PRECISION_MD} does not name the sha256 `{}` of the counted JSON",
            short(&sha)
        ));
    }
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
    match tree_file(c, &rep) {
        Ok(t) if t.starts_with(REGION_TITLE) => {}
        Ok(_) => {
            return cell(
                Status::Open,
                format!("{rep} does not start with {REGION_TITLE:?}"),
            );
        }
        Err(e) => return cell(Status::Open, format!("{rep}: {e}")),
    }
    // The row was written from this report: a newer report needs a new read of the rule.
    let applied: Vec<&str> = c
        .k_a5v_cov_rows
        .iter()
        .copied()
        .filter(|r| dl_row(&dl, r).is_ok_and(|row| row.contains(&rep)))
        .collect();
    if applied.is_empty() {
        cell(
            Status::Open,
            format!(
                "{rep} exists; K-A5v-cov is not applied: no row of the code list K_A5V_COV_ROWS ([{}]) is in {DL} and names this report",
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
            Producer::Built { path, how } if !c.root.join(path).exists() => {
                Some(format!("{}: `{path}` is not in this tree: {how}", p.id))
            }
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
        for (p, got) in item.parts.iter().zip(cells) {
            let _ = writeln!(md, "- {} {}: {}", p.id, got.status.name(), got.evidence);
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
                    let there = c.root.join(path).exists();
                    let word = if there { "built" } else { "NOT IN THIS TREE" };
                    writeln!(md, "  - Producer: {word}: `{path}`: {how}")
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
    pub(super) const FIX_HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    pub(super) const INVALIDATION_LIST: &str =
        include_str!("../../../expectations/a1-invalidation.txt");

    pub(super) fn write(root: &Path, rel: &str, text: &str) {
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

    /// A scratch git repo: the fixture tree (tests/m4_exit/tree) plus the producer paths and the
    /// invalidation list of this tree, committed. Removed at the end.
    pub(super) struct Repo {
        pub(super) root: PathBuf,
        pub(super) head: String,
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
    pub(super) fn repo_with(name: &str, edit: impl FnOnce(&Path)) -> Repo {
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
        write(&root, log::INVALIDATION, INVALIDATION_LIST);
        write(&root, ".gitignore", "/inputs/\n");
        edit(&root);
        git_in(&root, &["init", "-q"]);
        git_in(&root, &["add", "-A"]);
        git_in(&root, &["commit", "-q", "-m", "fixture"]);
        let head = git_in(&root, &["rev-parse", "HEAD"]);
        Repo { root, head }
    }

    pub(super) fn repo(name: &str) -> Repo {
        repo_with(name, |_| {})
    }

    fn opts(r: &Repo, extra: &[&str]) -> Options {
        let mut a: Vec<String> = vec!["--out".into(), r.root.join("out.md").display().to_string()];
        a.extend(extra.iter().map(|s| s.to_string()));
        parse_args(&a, r.root.clone()).unwrap()
    }

    /// The cell of part `id`.
    pub(super) fn part(rep: &Report, id: &str) -> Cell {
        ITEMS
            .iter()
            .zip(&rep.items)
            .flat_map(|(i, (_, cells))| i.parts.iter().zip(cells))
            .find(|(p, _)| p.id == id)
            .map(|(_, c)| c.clone())
            .unwrap_or_else(|| panic!("no part {id}"))
    }

    pub(super) fn input(r: &Repo, name: &str, text: &str) -> String {
        write(&r.root, &format!("inputs/{name}"), text);
        r.root.join("inputs").join(name).display().to_string()
    }

    pub(super) fn run_args(r: &Repo, extra: &[String]) -> Report {
        let e: Vec<&str> = extra.iter().map(String::as_str).collect();
        run(&opts(r, &e)).unwrap()
    }

    /// Writes `json` as the HINT-SET JSON and puts its sha256 where the fixture names the old one
    /// (the AOT-MERGE row and the precision report): a case that reads another counted run.
    fn with_json(root: &Path, json: &str) {
        let old = sha256_hex(&std::fs::read(root.join(HINT_JSON)).unwrap());
        let new = sha256_hex(json.as_bytes());
        write(root, HINT_JSON, json);
        for f in [DL, PRECISION_MD] {
            let t = std::fs::read_to_string(root.join(f)).unwrap();
            assert!(t.contains(&old), "{f} does not name {old}");
            write(root, f, &t.replace(&old, &new));
        }
    }

    /// Commits all changes of the scratch repo.
    pub(super) fn commit_all(root: &Path, msg: &str) {
        git_in(root, &["add", "-A"]);
        git_in(root, &["commit", "-q", "-m", msg]);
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
            &["--out", "x", "--nesting", "macos-x64=a.log"],
            &["--out", "x", "--g13", "linux-x64"],
            &["--out", "x", "--log", "linux-x64=a", "--log", "linux-x64=b"],
            &[
                "--out",
                "x",
                "--tools",
                "linux-x64=a",
                "--tools",
                "linux-x64=b",
            ],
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
            &a(&[
                "--out",
                "x",
                "--nesting",
                "linux-arm64=d/a=b.log",
                "--g13",
                "linux-x64=jit",
                "--g13",
                "linux-x64=jitless",
            ]),
            root,
        )
        .unwrap();
        assert_eq!(
            o.nesting,
            vec![("linux-arm64".to_string(), PathBuf::from("d/a=b.log"))]
        );
        assert_eq!(o.g13.len(), 2);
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

    /// The producers of lanes that are not joined yet. The test fails when one is there: then its line
    /// here is old.
    const NOT_JOINED: [&str; 2] = ["tools/m4-tools/run.mjs", "crates/ep9_cli/tests/cdp.rs"];

    /// The live tree holds what the data names: the built producers, the decisions-log rows, the
    /// STARTUP-SET rows, the tests of part 6, and the files of parts 8b, 8c and 8d.
    #[test]
    fn the_sources_are_in_this_tree() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dl = std::fs::read_to_string(root.join(DL)).unwrap();
        let set = std::fs::read_to_string(root.join(STARTUP_SET)).unwrap();
        for p in ITEMS.iter().flat_map(|i| i.parts) {
            if let Producer::Built { path, .. } = p.producer {
                let there = root.join(path).exists();
                assert_eq!(there, !NOT_JOINED.contains(&path), "{}: {path}", p.id);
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
        let each = std::fs::read_to_string(root.join("crates/ep9_cli/tests/recursion.rs")).unwrap();
        for t in log::RECURSION_TESTS {
            let file = if NESTING_TESTS.contains(&t) {
                &cli
            } else {
                &each
            };
            assert!(file.contains(&format!("fn {t}()")), "{t}");
        }
        let ci = std::fs::read_to_string(root.join(".github/workflows/ci.yml")).unwrap();
        assert!(ci.contains("--test nesting_caps --test cli"));
        assert!(ci.contains("echo \"m0-exit start: nesting_caps cli\""));
        assert!(ci.contains("echo \"m4-exit target: ${{ matrix.name }} "));
        assert!(ci.contains("bash scripts/m4-exit-log.sh ${{ matrix.name }} m4-exit.log"));
        // Codex r1 F3: the live JSON is the counted run's bytes (the row's sha256 was made by
        // shasum, so this also checks sha256_hex on 16 KB), and the report names it.
        let sha = recorded_sha256(dl_row(&dl, MERGE_ROW).unwrap(), MERGE_ROW, HINT_JSON).unwrap();
        assert_eq!(
            sha256_hex(&std::fs::read(root.join(HINT_JSON)).unwrap()),
            sha
        );
        let report = std::fs::read_to_string(root.join(PRECISION_MD)).unwrap();
        assert!(report.starts_with(PRECISION_TITLE) && report.contains(&sha));
        // The 3 tools that write the provenance name the same paths as this reader.
        let quoted = |text: &str, from: &str, to: &str| -> Vec<String> {
            let rest = &text[text.find(from).expect(from) + from.len()..];
            rest[..rest.find(to).expect(to)]
                .split(|ch: char| ch.is_whitespace() || ch == ',' || ch == '"')
                .filter(|w| !w.is_empty())
                .map(str::to_string)
                .collect()
        };
        let read = |rel: &str| std::fs::read_to_string(root.join(rel)).unwrap();
        let sh = read("scripts/m4-exit-log.sh");
        assert_eq!(quoted(&sh, "\nPATHS=\"", "\"\n"), input_paths());
        let g13 = read("tools/bench/startup/g13.mjs");
        assert_eq!(
            quoted(&g13, "\nexport const PATHS = [", "];"),
            input_paths()
        );
        for p in TOOL_PATHS {
            assert!(root.join(p).exists(), "{p}");
        }
    }

    /// Codex r1 F3: sha256_hex against the FIPS 180-2 examples (0, 1 and 2 blocks).
    #[test]
    fn sha256_of_the_fips_examples() {
        for (data, want) in [
            (
                &b""[..],
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                b"abc",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
        ] {
            assert_eq!(sha256_hex(data), want);
        }
        let h = "0bace44b3421d29f96cb1479158e165d6d2c35e4c47c20eb657f043781d834f2";
        let row = format!("| X | a | `{HINT_JSON}` sha256 {h} |");
        assert_eq!(recorded_sha256(&row, "X", HINT_JSON).as_deref(), Ok(h));
        assert!(recorded_sha256("| X | a |", "X", HINT_JSON).is_err());
        let short_hex = format!("| X | `{HINT_JSON}` sha256 0bace44b |");
        assert!(recorded_sha256(&short_hex, "X", HINT_JSON).is_err());
        let two = format!("{row} `{HINT_JSON}` sha256 {h}");
        assert!(recorded_sha256(&two, "X", HINT_JSON).is_err());
    }

    /// Codex r1 F1: a relative input path is a tree path; an absolute one must be in the root.
    #[test]
    fn tree_path_of_an_input() {
        let r = repo("tree-path");
        let abs = r.root.join("docs/measurements/x.md");
        for (p, want) in [
            (
                PathBuf::from("docs/measurements/x.md"),
                Some("docs/measurements/x.md"),
            ),
            (PathBuf::from("./docs/x.md"), Some("docs/x.md")),
            (PathBuf::from("../x.md"), None),
            (PathBuf::from("docs/../../x.md"), None),
            (abs, Some("docs/measurements/x.md")),
            (std::env::temp_dir().join("x.md"), None),
        ] {
            assert_eq!(tree_path(&r.root, &p).as_deref(), want, "{}", p.display());
        }
    }

    /// Codex r1 F4: a root below the git top dir is a usage error (an untracked copy there
    /// would read as HEAD's file); the top dir is not.
    #[test]
    fn the_root_is_the_git_top_dir() {
        let r = repo_with("top", |root| write(root, "sub/keep.txt", "x\n"));
        let sub = r.root.join("sub");
        copy_dir(&fixture(), &sub);
        let o = Options {
            root: sub,
            ..opts(&r, &[])
        };
        let e = run(&o).unwrap_err();
        assert!(
            e.contains("not the git top dir (it is `sub/` below it)"),
            "{e}"
        );
        assert!(top_dir(&r.root).is_ok());
        assert_eq!(
            part(&run(&opts(&r, &[])).unwrap(), "8c").status,
            Status::Pass
        );
    }

    /// No input on the fixture tree: 8c and 8d PASS; 3, 5, 6, 7, 8b and 8e NOT-RUN; the others OPEN;
    /// every item but none PASS, so the result is not PASS.
    #[test]
    fn the_fixture_with_no_input() {
        let r = repo("none");
        let rep = run_args(&r, &[]);
        let want = [
            ("1", Status::Open),
            ("2a", Status::Open),
            ("2b", Status::Open),
            ("3a", Status::NotRun),
            ("3b", Status::NotRun),
            ("4a", Status::Open),
            ("4b", Status::Open),
            ("5a", Status::NotRun),
            ("5b", Status::NotRun),
            ("6", Status::NotRun),
            ("7", Status::NotRun),
            ("8a", Status::Open),
            ("8b", Status::NotRun),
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
            [Open, Open, NotRun, Open, NotRun, NotRun, NotRun, NotRun]
        );
        assert_eq!(rep.missing_inputs.len(), 15, "{:?}", rep.missing_inputs);
        assert_eq!(
            rep.missing_producers.len(),
            4,
            "{:?}",
            rep.missing_producers
        );
        assert!(
            rep.markdown
                .contains(&format!("Tree at commit `{}`", r.head))
        );
        assert!(rep.markdown.contains(
            "16 in all; 2 PASS, 0 FAIL, 6 OPEN, 8 NOT-RUN. 4 parts have no producer yet; 2 of them have no reader either."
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

    /// Part 7: P3 and P5 read in a committed file PASS (a tripped gate is named); a missing row
    /// is OPEN. Codex r1 F1: a relative path is read in the root, not in the current dir; a file
    /// that HEAD does not hold (untracked, or staged only), a work-tree change, or a file out of
    /// the root is OPEN.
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
        let read7 = |p: String| part(&run_args(&r, &["--p-gates".into(), p]), "7");
        let abs = |rel: &str| r.root.join(rel).display().to_string();
        // An absolute path in the root, and the same file as a tree path (the tests run in the
        // crate dir, not in the root).
        for p in [
            abs("docs/measurements/p-gates.md"),
            "docs/measurements/p-gates.md".to_string(),
        ] {
            let c = read7(p);
            assert_eq!(c.status, Status::Pass, "{}", c.evidence);
            assert!(c.evidence.contains("P3 not tripped, P5 tripped"));
            assert!(
                c.evidence.contains("tripped: P5; option D"),
                "{}",
                c.evidence
            );
        }

        let c = read7(abs("docs/measurements/p-gates-p3.md"));
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("no P5 row"));

        let c = read7(input(&r, "p.md", &table("not tripped")));
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(
            c.evidence.contains("inputs/p.md is not in HEAD"),
            "{}",
            c.evidence
        );

        // Staged, not committed.
        write(
            &r.root,
            "docs/measurements/p-gates-new.md",
            &table("not tripped"),
        );
        git_in(&r.root, &["add", "docs/measurements/p-gates-new.md"]);
        let c = read7("docs/measurements/p-gates-new.md".into());
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("is not in HEAD"), "{}", c.evidence);

        // Committed, then changed in the work tree.
        write(
            &r.root,
            "docs/measurements/p-gates.md",
            &table("not tripped"),
        );
        let c = read7("docs/measurements/p-gates.md".into());
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("work-tree change"), "{}", c.evidence);

        // A file out of the root.
        let out = std::env::temp_dir().join(format!("ep9-m4-exit-{}-p.md", std::process::id()));
        std::fs::write(&out, table("not tripped")).unwrap();
        let c = read7(out.display().to_string());
        let _ = std::fs::remove_file(out);
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(
            c.evidence.contains("it is not a file in the tree root"),
            "{}",
            c.evidence
        );
    }

    /// Part 8c: a group under the line is FAIL; another head, a missing row, a gate word that
    /// does not match, an extra group or a work-tree change is OPEN. Codex r1 F3: a committed
    /// JSON that is not the bytes AOT-MERGE records, or no such record, is OPEN. The cases that
    /// read another run record its sha256 first ([`with_json`]).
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
        let r = repo_with("under", |root| with_json(root, &under));
        let c = part(&run_args(&r, &[]), "8c");
        assert_eq!(c.status, Status::Fail, "{}", c.evidence);
        assert!(c.evidence.contains("1989 / 2000 = 99.450%"));

        // The JSON says PASS for a group under the line.
        let word = json.replace(
            "\"value_joined\":1990,\"value_nodes\":2000",
            "\"value_joined\":1989,\"value_nodes\":2000",
        );
        let r = repo_with("word", |root| with_json(root, &word));
        let c = part(&run_args(&r, &[]), "8c");
        assert_eq!(c.status, Status::Fail, "{}", c.evidence);
        assert!(c.evidence.contains("does not match"), "{}", c.evidence);

        let other = json.replace(FIX_HEAD, "1123456789abcdef0123456789abcdef01234567");
        let r = repo_with("head", |root| with_json(root, &other));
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
        let r = repo_with("drops", |root| with_json(root, &drops));
        let c = part(&run_args(&r, &[]), "8c");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(c.evidence.contains("a drops-only run"), "{}", c.evidence);

        // Codex r1 F3: a committed JSON put in the place of the counted run (all its checks
        // hold) is OPEN; so is a decisions log with no record of the run's sha256.
        let forged = json.replace("1990", "1999");
        let r = repo_with("forged", |root| write(root, HINT_JSON, &forged));
        let rep = run_args(&r, &[]);
        for id in ["8c", "8d"] {
            let c = part(&rep, id);
            assert_eq!(c.status, Status::Open, "{}", c.evidence);
            assert!(
                c.evidence
                    .contains("of the counted run (docs/decisions-log.md AOT-MERGE)"),
                "{}",
                c.evidence
            );
        }
        let sha = sha256_hex(json.as_bytes());
        for (name, text, why) in [
            (
                "merge-row",
                dl.replace("| AOT-MERGE |", "| OTHER |"),
                "no row AOT-MERGE",
            ),
            (
                "merge-sha",
                dl.replace(&format!(" sha256 {sha}"), ""),
                "the row AOT-MERGE records no sha256 of docs/measurements/2026-12-03-hint-set.json",
            ),
        ] {
            let r = repo_with(name, |root| write(root, DL, &text));
            let c = part(&run_args(&r, &[]), "8c");
            assert_eq!(c.status, Status::Open, "{}", c.evidence);
            assert!(c.evidence.contains(why), "{}", c.evidence);
        }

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

    /// Part 8d: no report, another title or a missing share is OPEN. Codex r1 F3: a report that
    /// does not name the sha256 of the counted JSON is OPEN.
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

        let r = repo_with("title-only", |root| {
            write(root, PRECISION_MD, "# SP-HintPrecision\n")
        });
        let c = part(&run_args(&r, &[]), "8d");
        assert_eq!(c.status, Status::Open, "{}", c.evidence);
        assert!(
            c.evidence.contains("does not name the sha256 `0bace44b"),
            "{}",
            c.evidence
        );

        let json = std::fs::read_to_string(fixture().join(HINT_JSON)).unwrap();
        let no_share = json.replacen("\"slot_found_share\":0.1536,", "", 1);
        let r = repo_with("share", |root| with_json(root, &no_share));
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
    /// the decisions log and names the report, PASS; with a newer report, another title or no
    /// producer row, OPEN.
    #[test]
    fn part8e_states() {
        let report = "docs/measurements/2026-12-09-sp-region-coverage.md";
        let r = repo_with("region", |root| {
            write(root, report, "# SP-RegionCoverage (fixture)\n");
            let dl = std::fs::read_to_string(root.join(DL)).unwrap();
            write(
                root,
                DL,
                &format!("{dl}| K-COV-TEST | (fixture) K-A5v-cov applied. | - | {report} |\n"),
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
        // A report with another title, and one that is newer than the row.
        let o = Options {
            k_a5v_cov_rows: &["K-COV-TEST"],
            ..opts(&r, &[])
        };
        for (path, text, why) in [
            (report, "", "does not start with"),
            (
                "docs/measurements/2026-12-10-sp-region-coverage.md",
                "# SP-RegionCoverage\n",
                "names this report",
            ),
        ] {
            write(&r.root, path, text);
            commit_all(&r.root, path);
            let c = part(&run(&o).unwrap(), "8e");
            assert_eq!(c.status, Status::Open, "{}", c.evidence);
            assert!(c.evidence.contains(why), "{}", c.evidence);
        }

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

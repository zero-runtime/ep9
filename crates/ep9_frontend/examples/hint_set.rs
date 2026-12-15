//! The A1h join gate and the SP-HintPrecision tables of HINT-SET (H37 A1h items 4 and 5;
//! `tools/hint-set/README.md`). An example binary of `ep9_frontend` (DL A1H-D6-TOOL-HOME,
//! option (b): no new workspace member, so Cargo.lock does not change). It joins and counts;
//! no codegen reads a hint (S9).
//!
//! ```text
//! usage (from the repo root; scripts/hint-set-run.sh runs it):
//!   cargo run --release --locked -p ep9_frontend --example hint_set -- --work <dir>
//!     [--table tools/hint-set/groups.txt] [--group <id>]... [--drops-only]
//!     [--min-product-share <percent>] [--head <sha>]
//! ```
//!
//! Per group `<id>` (a row of the table; every row when no `--group` is given):
//! - `<work>/<id>.ep9h` and `<work>/<id>.stats.json`: `ep9-typecheck <tsconfig> --out --stats`.
//! - `<table dir>/groups/<id>/roots.txt`: the counted files, relative to the checkout.
//! - The checkout: `third_party/<pin>`; the pin `-` names the group directory (a fixture).
//! - The path of a root in the `.ep9h` file table: the path from the group directory (where the
//!   tsconfig is) to the root, as ep9-typecheck writes it.
//!
//! Output: `<work>/hint-set.json` and `<work>/hint-set.md`; both also go to stdout (the job log).
//! Exit status: 0 when the tables are written (a FAIL gate is a result); 2 on a usage or input
//! error.
//!
//! The definitions (DL A1H-D4-DEFS with its fixes F1, F2, F3 and F11; fix F10 below):
//! - The table is read with the TS flags of the group row (S5, F10), never with the flags of
//!   its own header. A whole-input drop gives no node count: the group gate is FAIL.
//! - Gate share of a group: the value-position nodes of the 24 R13 core kinds that a record
//!   joined, over all such nodes of every root (F1, F2; `HintJoin::value_nodes`). It is a key
//!   measure (as R13), so it reads the records of a file with type errors too (a measure copy
//!   of the table with `has_type_errors` cleared). A root that still drops (not in the table, a
//!   hash mismatch, a kind mismatch) is joined again with an empty table of its own: its nodes
//!   count, with 0 joined. A root that does not compile, cannot be read, or is not a JS or TS
//!   path gives no node count: the group gate is FAIL, with the list.
//! - The gate is PASS when each group is at 99.5% or more (F3). The pooled share prints, but it
//!   is not the gate. A run of only some rows of the table (`--group`) prints PARTIAL, never
//!   PASS, and does not read the off-ramp; a group id given twice is a usage error. The
//!   all-node form (every key, also type subtrees and method holders) prints beside the value
//!   form.
//! - Precision (the product view: the roots that join as the engine joins them, so a file with
//!   type errors drops): class-receiver = member records (kinds 3-5) with a class id;
//!   slot-found = member records with a slot; call-target = call and new records with a
//!   target in the table or with the dts/lib bit (a resolved declaration in a `.d.ts` or lib
//!   file; F11b; the in-table form prints beside it); each over the value-position member (or
//!   call and new) nodes of those roots. The records are value keys: ep9-typecheck writes none
//!   in a type subtree or on a method holder. The any share: the value nodes typed any, unknown
//!   or error over the value nodes of the roots, from the stats JSON (R13 precision.py
//!   VALUE_KINDS).
//! - Class-receiver prints in 2 forms. The record form is the one above. The R12 form is the
//!   base of the off-ramp line and of its expected shares (05-aot.md section 5; R12,
//!   docs/research/12-ts-type-soundness.md:102): `a.b` and `a.#b` with no namespace, enum,
//!   module or static (class constructor) receiver, and of those the ones whose receiver is an
//!   own class instance; ep9-typecheck counts both per file in the stats JSON
//!   (`dynamic_access`, `own_class_receiver`), and the tool sums them over the same
//!   product-joined roots. The record form also counts the static, namespace and enum accesses
//!   and `a[k]`, which have no class id, so it reads lower: with it the off-ramp trips more
//!   easily. A product-joined root with no stats row gives no R12 share.
//! - A group's precision counts for the D18 off-ramp only when its product-joined roots hold at
//!   least `--min-product-share` percent of its core value nodes (F11c) and every root has a
//!   node count; else it is VOID. With no `--min-product-share` the off-ramp is not read.
//! - D18 off-ramp: class-receiver < 5% and slot-found < 5% on at least 2 of the 3 real-app
//!   groups -> D18 = (c). It prints once per class-receiver form (R12 and record); the
//!   pre-registration row of the counted run names the form that is read.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;

use ep9_frontend::hints::{HintJoin, JoinCounts, JoinError, decoded_text, join_hints, text_hash};
use ep9_frontend::{SourceOpts, Strictness};
use ep9_hints::{DropReason, Expect, FileEntry, Header, Hints, NodeKind, TsFlags};

/// The `ep9_facts::FACT_SCHEMA_VERSION` that the table must name (S5). The example cannot
/// depend on `ep9_facts` (a new edge would change Cargo.lock), so a test reads the constant
/// from its source, as ep9-typecheck does.
const FACT_SCHEMA_VERSION: u32 = 2;

/// The gate line: 99.5% (H37 "Validated by"), in per mille, so the check is in integers.
const GATE_PER_MILLE: u64 = 995;

/// The D18 off-ramp line of class-receiver and slot-found, in percent.
const OFF_RAMP_PERCENT: f64 = 5.0;

/// One slot per `NodeKind` code (1 to `NodeKind::ALL.len()`); slot 0 is not used.
const SLOTS: usize = NodeKind::ALL.len() + 1;

/// The R13 core kinds (`CORE` in docs/research/artifacts/tsrs-type-oracle/scripts/join.py; the
/// `ep9_hints` test `r13_core_kinds_have_a_code`). oxc's `FunctionExpression` is `Function`;
/// the value form leaves out the declarations and the method holders, as R13 did.
const CORE: [NodeKind; 24] = [
    NodeKind::IdentifierReference,
    NodeKind::StaticMemberExpression,
    NodeKind::ComputedMemberExpression,
    NodeKind::PrivateFieldExpression,
    NodeKind::CallExpression,
    NodeKind::NewExpression,
    NodeKind::BinaryExpression,
    NodeKind::LogicalExpression,
    NodeKind::AssignmentExpression,
    NodeKind::UnaryExpression,
    NodeKind::UpdateExpression,
    NodeKind::ThisExpression,
    NodeKind::ConditionalExpression,
    NodeKind::ArrayExpression,
    NodeKind::ObjectExpression,
    NodeKind::NumericLiteral,
    NodeKind::StringLiteral,
    NodeKind::TemplateLiteral,
    NodeKind::ArrowFunctionExpression,
    NodeKind::Function,
    NodeKind::AwaitExpression,
    NodeKind::TSAsExpression,
    NodeKind::TSNonNullExpression,
    NodeKind::ParenthesizedExpression,
];

/// The member kinds (H37-Q1: on these the class id is the receiver class).
const MEMBER: [NodeKind; 3] = [
    NodeKind::StaticMemberExpression,
    NodeKind::ComputedMemberExpression,
    NodeKind::PrivateFieldExpression,
];

/// The kinds with a call target.
const CALL: [NodeKind; 2] = [NodeKind::CallExpression, NodeKind::NewExpression];

/// The most lines of one list in the markdown (the JSON has every line).
const MD_LIST: usize = 40;

/// One row of the group table (`tools/hint-set/groups.txt`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    id: String,
    pin: String,
    flags: TsFlags,
    real_app: bool,
}

/// The rows of a group table: `<id> <pin> <u> <e> <m> <real-app>`; '#' starts a comment line.
fn parse_table(text: &str) -> Result<Vec<Row>, String> {
    let mut rows: Vec<Row> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        let &[id, pin, u, e, m, real] = cols.as_slice() else {
            return Err(format!("line {}: {} columns, not 6", n + 1, cols.len()));
        };
        let bit = |s: &str| match s {
            "0" => Ok(false),
            "1" => Ok(true),
            _ => Err(format!("line {}: {s:?} is not 0 or 1", n + 1)),
        };
        if rows.iter().any(|r| r.id == id) {
            return Err(format!("line {}: the group {id} is there twice", n + 1));
        }
        rows.push(Row {
            id: id.to_string(),
            pin: pin.to_string(),
            flags: TsFlags {
                use_define_for_class_fields: bit(u)?,
                experimental_decorators: bit(e)?,
                emit_decorator_metadata: bit(m)?,
            },
            real_app: bit(real)?,
        });
    }
    if rows.is_empty() {
        return Err("the table has no group row".to_string());
    }
    Ok(rows)
}

/// `a/b`, or `b` when `a` is empty.
fn join_path(a: &str, b: &str) -> String {
    if a.is_empty() {
        b.to_string()
    } else {
        format!("{a}/{b}")
    }
}

/// The path from the directory `from` to the directory `to` (both relative to one root, with
/// '/'), with a '/' at the end; empty when they are the same directory.
fn rel_prefix(from: &str, to: &str) -> String {
    let parts = |p: &str| -> Vec<String> {
        p.split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .map(str::to_string)
            .collect()
    };
    let (a, b) = (parts(from), parts(to));
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out = "../".repeat(a.len() - common);
    for part in &b[common..] {
        out.push_str(part);
        out.push('/');
    }
    out
}

/// The goal of a root: `.cts` and `.cjs` are scripts; every other root is a module (the
/// HINT-SET groups are ES module code).
fn goal_of(path: &str) -> SourceOpts {
    if path.ends_with(".cts") || path.ends_with(".cjs") {
        SourceOpts::script(Strictness::Sloppy)
    } else {
        SourceOpts::module()
    }
}

/// `s` cut to `max` chars, with "..." when it was longer.
fn clip(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().nth(max).is_some() {
        out.push_str("...");
    }
    out
}

/// Why a join gave no hints, in one line; a kind mismatch also names its source text.
fn detail(error: &JoinError, text: &str) -> String {
    match error {
        JoinError::KindMismatch { start, end, kind } => {
            let span = decoded_text(text)
                .get(*start as usize..*end as usize)
                .unwrap_or("?");
            format!(
                "kind-mismatch: {} at {start}..{end} {:?}",
                kind.name(),
                clip(span, 60)
            )
        }
        _ => clip(error.to_string().lines().next().unwrap_or(""), 200),
    }
}

/// A table with one file, `path` with the hash of `text`, and no records: the join of a root
/// that drops gives its node counts with 0 joined (F1).
fn empty_table(header: Header, path: &str, text: &str) -> Hints {
    Hints {
        header,
        files: vec![FileEntry {
            path: path.to_string(),
            text_hash: text_hash(text),
            has_type_errors: false,
            first_record: 0,
            record_count: 0,
        }],
        classes: Vec::new(),
        fields: Vec::new(),
        records: Vec::new(),
    }
}

/// The table of a group, read with the flags of its row and this fact-schema version (S5, F10).
fn read_table(bytes: &[u8], row: &Row) -> Result<Hints, DropReason> {
    ep9_hints::read(
        bytes,
        &Expect {
            fact_schema_version: FACT_SCHEMA_VERSION,
            ts_flags: row.flags,
        },
    )
}

/// `a[i] += b[i]` for each slot.
fn add_slots(a: &mut [u64; SLOTS], b: &[u64; SLOTS]) {
    for (x, y) in a.iter_mut().zip(b) {
        *x += y;
    }
}

/// The sum of the core kinds of `a`.
fn core_sum(a: &[u64; SLOTS]) -> u64 {
    CORE.iter().map(|k| a[usize::from(k.code())]).sum()
}

/// `n / d` in percent; `None` when `d` is 0.
fn pct(n: u64, d: u64) -> Option<f64> {
    if d == 0 {
        None
    } else {
        Some(n as f64 * 100.0 / d as f64)
    }
}

/// A percent for the markdown.
fn pct_text(v: Option<f64>) -> String {
    v.map_or_else(|| "-".to_string(), |v| format!("{v:.3}%"))
}

/// A percent for the JSON.
fn pct_json(v: Option<f64>) -> String {
    v.map_or_else(|| "null".to_string(), |v| format!("{v:.4}"))
}

/// The node counts per kind of a set of joins.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Kinds {
    value_nodes: [u64; SLOTS],
    value_joined: [u64; SLOTS],
    nodes: [u64; SLOTS],
    joined: [u64; SLOTS],
}

impl Kinds {
    const fn new() -> Self {
        Self {
            value_nodes: [0; SLOTS],
            value_joined: [0; SLOTS],
            nodes: [0; SLOTS],
            joined: [0; SLOTS],
        }
    }

    fn add(&mut self, join: &HintJoin) {
        for &kind in NodeKind::ALL {
            let i = usize::from(kind.code());
            self.value_nodes[i] += u64::from(join.value_nodes(kind));
            self.value_joined[i] += u64::from(join.value_joined(kind));
            self.nodes[i] += u64::from(join.nodes(kind));
            self.joined[i] += u64::from(join.joined(kind));
        }
    }

    fn add_all(&mut self, other: &Kinds) {
        add_slots(&mut self.value_nodes, &other.value_nodes);
        add_slots(&mut self.value_joined, &other.value_joined);
        add_slots(&mut self.nodes, &other.nodes);
        add_slots(&mut self.joined, &other.joined);
    }

    /// (joined, nodes) of the core kinds at value positions: the gate form.
    fn value_core(&self) -> (u64, u64) {
        (core_sum(&self.value_joined), core_sum(&self.value_nodes))
    }

    /// (joined, nodes) of the core kinds at every key: the all-node form.
    fn all_core(&self) -> (u64, u64) {
        (core_sum(&self.joined), core_sum(&self.nodes))
    }
}

/// The value-position nodes of `kinds` in one join.
fn value_sum(join: &HintJoin, kinds: &[NodeKind]) -> u64 {
    kinds.iter().map(|&k| u64::from(join.value_nodes(k))).sum()
}

/// The precision counts of the product-joined roots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Precision {
    /// The core value nodes of these roots (for the F11c share).
    core_value_nodes: u64,
    member_nodes: u64,
    class_receiver: u64,
    slot_found: u64,
    call_nodes: u64,
    call_target: u64,
    call_target_in_table: u64,
    /// The R12 base of class-receiver (stats `dynamic_access` of these roots).
    r12_access: u64,
    /// Of those, an own class receiver (stats `own_class_receiver`).
    r12_own_class: u64,
    /// These roots with no stats row (then the R12 form has no share).
    r12_no_stats: u64,
}

/// The class-receiver form of an off-ramp read (module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    /// `a.b` and `a.#b` with no namespace, enum, module or static receiver (the stats JSON).
    R12,
    /// Every member value node (kinds 3-5) of the join.
    Record,
}

impl Precision {
    fn add(&mut self, join: &HintJoin) {
        self.core_value_nodes += value_sum(join, &CORE);
        self.member_nodes += value_sum(join, &MEMBER);
        self.call_nodes += value_sum(join, &CALL);
        for record in join.records() {
            if MEMBER.contains(&record.kind) {
                self.class_receiver += u64::from(record.class.is_some());
                self.slot_found += u64::from(record.slot.is_some());
            } else if CALL.contains(&record.kind) {
                self.call_target_in_table += u64::from(record.call_target.is_some());
                self.call_target += u64::from(record.call_target.is_some() || record.dts_lib);
            }
        }
    }

    /// The R12 counts of one product-joined root, from its stats row.
    fn add_r12(&mut self, row: Option<&FileStats>) {
        match row {
            Some(st) => {
                self.r12_access += st.dynamic_access;
                self.r12_own_class += st.own_class_receiver;
            }
            None => self.r12_no_stats += 1,
        }
    }

    fn class_receiver_pct(&self) -> Option<f64> {
        pct(self.class_receiver, self.member_nodes)
    }

    fn r12_class_receiver_pct(&self) -> Option<f64> {
        if self.r12_no_stats > 0 {
            return None;
        }
        pct(self.r12_own_class, self.r12_access)
    }

    /// The class-receiver share of one form.
    fn class_receiver_of(&self, form: Form) -> Option<f64> {
        match form {
            Form::R12 => self.r12_class_receiver_pct(),
            Form::Record => self.class_receiver_pct(),
        }
    }

    fn slot_found_pct(&self) -> Option<f64> {
        pct(self.slot_found, self.member_nodes)
    }
}

/// The text of one root, or why it could not be read.
struct Root {
    /// The path in the `.ep9h` file table.
    path: String,
    text: Result<String, String>,
}

/// The joins of the roots of one group.
#[derive(Clone, Debug)]
struct Measure {
    roots: usize,
    /// The gate measure: every root with a node count.
    kinds: Kinds,
    /// The measure joins per reason (type errors read).
    measure_counts: JoinCounts,
    /// The product joins per reason (type errors drop).
    product: JoinCounts,
    precision: Precision,
    /// The roots joined again with an empty table: path, why.
    rejoined: Vec<(String, String)>,
    /// The roots with no node count (the gate is FAIL): path, why.
    no_count: Vec<(String, String)>,
}

/// The product join and the measure join of each root (module doc). `stats` is the stats JSON
/// of the group by path (the R12 form of class-receiver).
fn measure_group(hints: &Hints, roots: &[Root], stats: &BTreeMap<String, FileStats>) -> Measure {
    let mut copy = hints.clone();
    for file in &mut copy.files {
        file.has_type_errors = false;
    }
    let mut m = Measure {
        roots: roots.len(),
        kinds: Kinds::new(),
        measure_counts: JoinCounts::default(),
        product: JoinCounts::default(),
        precision: Precision::default(),
        rejoined: Vec::new(),
        no_count: Vec::new(),
    };
    for root in roots {
        let text = match &root.text {
            Ok(text) => text.as_str(),
            Err(why) => {
                m.no_count.push((root.path.clone(), why.clone()));
                continue;
            }
        };
        let opts = goal_of(&root.path);
        let product = join_hints(text, opts, &root.path, hints);
        m.product.add(&product);
        let measured = match product {
            Ok(join) => {
                m.precision.add(&join);
                m.precision.add_r12(stats.get(&root.path));
                Ok(join)
            }
            Err(JoinError::Hints(DropReason::TypeErrors)) => {
                join_hints(text, opts, &root.path, &copy)
            }
            Err(error) => Err(error),
        };
        m.measure_counts.add(&measured);
        match measured {
            Ok(join) => m.kinds.add(&join),
            Err(error @ (JoinError::Hints(_) | JoinError::KindMismatch { .. })) => {
                let why = detail(&error, text);
                let empty = empty_table(hints.header, &root.path, text);
                match join_hints(text, opts, &root.path, &empty) {
                    Ok(join) => {
                        m.kinds.add(&join);
                        m.rejoined.push((root.path.clone(), why));
                    }
                    Err(again) => m.no_count.push((
                        root.path.clone(),
                        format!("{why}; joined again: {}", detail(&again, text)),
                    )),
                }
            }
            Err(error) => m.no_count.push((root.path.clone(), detail(&error, text))),
        }
    }
    m
}

/// One file row of the stats JSON of ep9-typecheck (`records::stats_json`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct FileStats {
    has_type_errors: bool,
    value_nodes: u64,
    any: u64,
    unknown: u64,
    error: u64,
    dynamic_access: u64,
    own_class_receiver: u64,
    records: u64,
    merged: u64,
    panics: u64,
}

impl FileStats {
    fn add(&mut self, o: &FileStats) {
        self.value_nodes += o.value_nodes;
        self.any += o.any;
        self.unknown += o.unknown;
        self.error += o.error;
        self.dynamic_access += o.dynamic_access;
        self.own_class_receiver += o.own_class_receiver;
        self.records += o.records;
        self.merged += o.merged;
        self.panics += o.panics;
    }
}

/// A JSON string at the start of `s`: the value and the rest after the closing quote.
fn json_str(s: &str) -> Option<(String, &str)> {
    let mut chars = s.strip_prefix('"')?.char_indices();
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 2..])),
            '\\' => {
                let (_, e) = chars.next()?;
                match e {
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'u' => {
                        let hex: String = chars.by_ref().take(4).map(|(_, x)| x).collect();
                        let code = u32::from_str_radix(&hex, 16).ok()?;
                        out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    }
                    other => out.push(other),
                }
            }
            c => out.push(c),
        }
    }
    None
}

/// The stats JSON of ep9-typecheck: its tsrs commit and the stats of each file by path. The
/// form is the one `records::stats_json` writes: one file object per line.
fn parse_stats(text: &str) -> Result<(String, BTreeMap<String, FileStats>), String> {
    let head = text
        .strip_prefix("{\"tsrs\":")
        .ok_or("the stats JSON does not start with {\"tsrs\":")?;
    let (tsrs, _) = json_str(head).ok_or("the stats JSON has no tsrs string")?;
    let mut files = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let Some(rest) = line.strip_prefix("{\"path\":") else {
            continue;
        };
        let bad = || format!("stats line {}: not a file object", n + 1);
        let (path, rest) = json_str(rest).ok_or_else(bad)?;
        let rest = rest.trim_end().trim_end_matches(',');
        let rest = rest.strip_suffix('}').ok_or_else(bad)?;
        let mut st = FileStats::default();
        for field in rest.split(',').filter(|f| !f.is_empty()) {
            let (key, value) = field.split_once(':').ok_or_else(bad)?;
            let number = || value.parse::<u64>().map_err(|_| bad());
            match key.trim_matches('"') {
                "has_type_errors" => st.has_type_errors = value == "true",
                "value_nodes" => st.value_nodes = number()?,
                "any" => st.any = number()?,
                "unknown" => st.unknown = number()?,
                "error" => st.error = number()?,
                "dynamic_access" => st.dynamic_access = number()?,
                "own_class_receiver" => st.own_class_receiver = number()?,
                "records" => st.records = number()?,
                "merged" => st.merged = number()?,
                "panics" => st.panics = number()?,
                _ => {}
            }
        }
        if files.insert(path.clone(), st).is_some() {
            return Err(format!(
                "stats line {}: the path {path} is there twice",
                n + 1
            ));
        }
    }
    Ok((tsrs, files))
}

/// The stats of the roots (the any share base).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RootStats {
    /// The sum of the counts (not `has_type_errors`).
    sum: FileStats,
    /// The roots with type errors.
    with_type_errors: u64,
    /// The roots with no stats row.
    missing: u64,
}

fn stats_of_roots(files: &BTreeMap<String, FileStats>, roots: &[Root]) -> RootStats {
    let mut out = RootStats::default();
    for root in roots {
        match files.get(&root.path) {
            Some(st) => {
                out.sum.add(st);
                out.with_type_errors += u64::from(st.has_type_errors);
            }
            None => out.missing += 1,
        }
    }
    out
}

/// A table file that holds no code.
fn is_decl(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|e| path.ends_with(e))
}

/// The root set against the table set (F8): (code files of the table, `.d.ts` files of the
/// table, roots not in the table, code files of the table that are not roots).
fn table_side(hints: &Hints, roots: &[Root]) -> (usize, usize, Vec<String>, Vec<String>) {
    let table: BTreeSet<&str> = hints.files.iter().map(|f| f.path.as_str()).collect();
    let root_set: BTreeSet<&str> = roots.iter().map(|r| r.path.as_str()).collect();
    let decls = table.iter().filter(|p| is_decl(p)).count();
    let not_in_table = roots
        .iter()
        .filter(|r| !table.contains(r.path.as_str()))
        .map(|r| r.path.clone())
        .collect();
    let not_roots = table
        .iter()
        .filter(|p| !is_decl(p) && !root_set.contains(*p))
        .map(|p| (*p).to_string())
        .collect();
    (table.len() - decls, decls, not_in_table, not_roots)
}

/// The pins that a group run read.
#[derive(Clone, Debug, Default)]
struct Pins {
    /// `third_party/<pin>.commit`.
    commit: String,
    /// `third_party/<pin>/.ep9-stamp` (commit and patch hash of the synced checkout).
    checkout_stamp: String,
    /// `third_party/hint-types/<id>/.ep9-stamp` (the hash of types.txt at the type sync).
    types_stamp: String,
}

/// The result of one group.
struct GroupRun {
    row: Row,
    group_dir: String,
    checkout: String,
    pins: Pins,
    /// The table read, or the whole-input drop.
    read: Result<TableInfo, DropReason>,
    /// The tsrs commit that the stats JSON names.
    stats_tsrs: String,
    stats: RootStats,
}

/// A table that read.
struct TableInfo {
    tsrs: String,
    code_files: usize,
    decl_files: usize,
    not_in_table: Vec<String>,
    not_roots: Vec<String>,
    measure: Measure,
}

impl GroupRun {
    fn measure(&self) -> Option<&Measure> {
        self.read.as_ref().ok().map(|t| &t.measure)
    }

    /// The gate of the group: a node count for every root, and at least 99.5% (F1, F3).
    fn gate(&self) -> bool {
        self.measure().is_some_and(|m| {
            let (joined, nodes) = m.kinds.value_core();
            m.no_count.is_empty() && nodes > 0 && joined * 1000 >= nodes * GATE_PER_MILLE
        })
    }

    /// The share of the core value nodes in the product-joined roots (F11c).
    fn product_share(&self) -> Option<f64> {
        let m = self.measure()?;
        pct(m.precision.core_value_nodes, m.kinds.value_core().1)
    }

    /// Whether the precision counts for the off-ramp: `None` with no line given (F11c). A root
    /// with no node count is in neither side of the product share, so a group with one is VOID.
    fn counts(&self, min: Option<f64>) -> Option<bool> {
        let min = min?;
        let whole = self.measure().is_some_and(|m| m.no_count.is_empty());
        Some(whole && self.product_share().is_some_and(|s| s >= min))
    }
}

/// The D18 off-ramp read over the real-app groups (module doc), with the class-receiver share of
/// `form`. `real_total` is the number of real-app rows in the table.
fn off_ramp(groups: &[GroupRun], min: Option<f64>, real_total: usize, form: Form) -> String {
    if min.is_none() {
        return "not read (no --min-product-share)".to_string();
    }
    let (mut trips, mut open) = (0, real_total);
    for g in groups.iter().filter(|g| g.row.real_app) {
        let Some(m) = g.measure() else {
            continue;
        };
        let p = &m.precision;
        let shares = p.class_receiver_of(form).zip(p.slot_found_pct());
        if g.counts(min) != Some(true) || shares.is_none() {
            continue;
        }
        open = open.saturating_sub(1);
        if shares.is_some_and(|(c, s)| c < OFF_RAMP_PERCENT && s < OFF_RAMP_PERCENT) {
            trips += 1;
        }
    }
    if trips >= 2 {
        format!("D18 = (c): class-receiver and slot-found < 5% on {trips} real-app groups")
    } else if trips + open >= 2 {
        format!(
            "open: {trips} real-app groups trip, {open} are VOID or not run (2 of {real_total} needed)"
        )
    } else {
        format!("not tripped: {trips} of {real_total} real-app groups trip (2 needed)")
    }
}

/// The off-ramp line of a run: not read when the run holds only some rows of the table.
fn off_ramp_of(set: &Settings, groups: &[GroupRun], real_total: usize, form: Form) -> String {
    if set.partial {
        return format!(
            "not read (partial run: {} of {} groups)",
            groups.len(),
            set.table_groups
        );
    }
    off_ramp(groups, set.min, real_total, form)
}

/// The join gate of a run: PARTIAL when the run holds only some rows of the table.
fn gate_of(set: &Settings, groups: &[GroupRun]) -> &'static str {
    if set.partial {
        "PARTIAL"
    } else if !groups.is_empty() && groups.iter().all(GroupRun::gate) {
        "PASS"
    } else {
        "FAIL"
    }
}

/// A JSON string.
fn js(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A JSON list of (path, why) objects.
fn js_list(out: &mut String, rows: &[(String, String)]) {
    out.push('[');
    for (i, (path, why)) in rows.iter().enumerate() {
        out.push_str(if i == 0 {
            "\n  {\"path\":"
        } else {
            ",\n  {\"path\":"
        });
        js(out, path);
        out.push_str(",\"why\":");
        js(out, why);
        out.push('}');
    }
    out.push(']');
}

/// A JSON list of strings.
fn js_strings(out: &mut String, rows: &[String]) {
    out.push('[');
    for (i, s) in rows.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        js(out, s);
    }
    out.push(']');
}

/// A JSON object of the nonzero drop reasons and the joined files and records.
fn js_counts(out: &mut String, counts: &JoinCounts) {
    out.push_str("{\"reasons\":{");
    let mut first = true;
    for (name, n) in counts.per_reason() {
        if n > 0 {
            if !first {
                out.push(',');
            }
            first = false;
            js(out, name);
            let _ = write!(out, ":{n}");
        }
    }
    let _ = write!(
        out,
        "}},\"joined_files\":{},\"joined_records\":{}}}",
        counts.files(),
        counts.records()
    );
}

/// The nonzero drop reasons, for the markdown.
fn drops_text(counts: &JoinCounts) -> String {
    let rows: Vec<String> = counts
        .per_reason()
        .into_iter()
        .filter(|r| r.1 > 0)
        .map(|(name, n)| format!("{name} {n}"))
        .collect();
    if rows.is_empty() {
        "none".to_string()
    } else {
        rows.join(", ")
    }
}

/// A markdown list of (path, why) lines, at most `MD_LIST` of them.
fn md_list(out: &mut String, title: &str, rows: &[(String, String)]) {
    if rows.is_empty() {
        return;
    }
    let _ = writeln!(out, "- {title}: {}", rows.len());
    for (path, why) in rows.iter().take(MD_LIST) {
        let _ = writeln!(out, "  - {path}: {why}");
    }
    if rows.len() > MD_LIST {
        let _ = writeln!(
            out,
            "  - ... {} more (the JSON has all)",
            rows.len() - MD_LIST
        );
    }
}

/// The run settings that the output names.
struct Settings {
    head: String,
    tsrs_pin: String,
    oxc: String,
    drops_only: bool,
    min: Option<f64>,
    /// The run holds only some rows of the table (`--group`).
    partial: bool,
    /// The rows of the table.
    table_groups: usize,
}

/// The JSON of a run.
fn to_json(set: &Settings, groups: &[GroupRun], real_total: usize) -> String {
    let mut out = String::from("{\"tool\":\"ep9_frontend example hint_set\",\"head\":");
    js(&mut out, &set.head);
    out.push_str(",\"tsrs_pin\":");
    js(&mut out, &set.tsrs_pin);
    out.push_str(",\"oxc\":");
    js(&mut out, &set.oxc);
    let _ = write!(
        out,
        ",\"drops_only\":{},\"gate_line_percent\":99.5,\"min_product_share\":{}",
        set.drops_only,
        pct_json(set.min)
    );
    out.push_str(",\"groups\":[");
    let mut pooled = Kinds::new();
    for (gi, g) in groups.iter().enumerate() {
        out.push_str(if gi == 0 { "\n{\"id\":" } else { ",\n{\"id\":" });
        js(&mut out, &g.row.id);
        out.push_str(",\"pin\":");
        js(&mut out, &g.row.pin);
        out.push_str(",\"commit\":");
        js(&mut out, &g.pins.commit);
        out.push_str(",\"checkout_stamp\":");
        js(&mut out, &g.pins.checkout_stamp);
        out.push_str(",\"types_stamp\":");
        js(&mut out, &g.pins.types_stamp);
        out.push_str(",\"group_dir\":");
        js(&mut out, &g.group_dir);
        out.push_str(",\"checkout\":");
        js(&mut out, &g.checkout);
        let _ = write!(
            out,
            ",\"ts_flags\":{},\"real_app\":{}",
            g.row.flags.to_bits(),
            g.row.real_app
        );
        out.push_str(",\"stats_tsrs\":");
        js(&mut out, &g.stats_tsrs);
        let st = &g.stats.sum;
        let _ = write!(
            out,
            ",\"stats\":{{\"roots_with_type_errors\":{},\"records\":{},\"merged\":{},\"panics\":{},\"roots_with_no_row\":{}",
            g.stats.with_type_errors, st.records, st.merged, st.panics, g.stats.missing
        );
        if !set.drops_only {
            let _ = write!(
                out,
                ",\"value_nodes\":{},\"any\":{},\"unknown\":{},\"error\":{},\"any_share\":{}",
                st.value_nodes,
                st.any,
                st.unknown,
                st.error,
                pct_json(pct(st.any + st.unknown + st.error, st.value_nodes))
            );
        }
        out.push('}');
        let table = match &g.read {
            Err(reason) => {
                out.push_str(",\"read\":");
                js(&mut out, reason.name());
                out.push_str(",\"gate\":\"FAIL\"}");
                continue;
            }
            Ok(table) => table,
        };
        let m = &table.measure;
        out.push_str(",\"read\":\"ok\",\"ep9h_tsrs\":");
        js(&mut out, &table.tsrs);
        let _ = write!(
            out,
            ",\"roots\":{},\"table_code_files\":{},\"table_decl_files\":{}",
            m.roots, table.code_files, table.decl_files
        );
        out.push_str(",\"roots_not_in_table\":");
        js_strings(&mut out, &table.not_in_table);
        out.push_str(",\"table_code_files_not_roots\":");
        js_strings(&mut out, &table.not_roots);
        out.push_str(",\"product_drops\":");
        js_counts(&mut out, &m.product);
        out.push_str(",\"measure_drops\":");
        js_counts(&mut out, &m.measure_counts);
        out.push_str(",\"rejoined_empty\":");
        js_list(&mut out, &m.rejoined);
        out.push_str(",\"no_node_count\":");
        js_list(&mut out, &m.no_count);
        if !set.drops_only {
            pooled.add_all(&m.kinds);
            let (vj, vn) = m.kinds.value_core();
            let (aj, an) = m.kinds.all_core();
            let _ = write!(
                out,
                ",\"value_joined\":{vj},\"value_nodes\":{vn},\"share\":{},\"all_joined\":{aj},\"all_nodes\":{an},\"all_share\":{},\"gate\":\"{}\"",
                pct_json(pct(vj, vn)),
                pct_json(pct(aj, an)),
                if g.gate() { "PASS" } else { "FAIL" }
            );
            out.push_str(",\"kinds\":[");
            for (i, kind) in CORE.iter().enumerate() {
                let s = usize::from(kind.code());
                out.push_str(if i == 0 {
                    "\n  {\"kind\":"
                } else {
                    ",\n  {\"kind\":"
                });
                js(&mut out, kind.name());
                let _ = write!(
                    out,
                    ",\"value_nodes\":{},\"value_joined\":{},\"nodes\":{},\"joined\":{}}}",
                    m.kinds.value_nodes[s],
                    m.kinds.value_joined[s],
                    m.kinds.nodes[s],
                    m.kinds.joined[s]
                );
            }
            out.push(']');
            let p = &m.precision;
            let counts = match g.counts(set.min) {
                None => "null",
                Some(true) => "true",
                Some(false) => "false",
            };
            let _ = write!(
                out,
                ",\"precision\":{{\"product_core_value_nodes\":{},\"product_share\":{},\"counts\":{counts},\"member_nodes\":{},\"class_receiver\":{},\"class_receiver_share\":{},\"r12_dynamic_access\":{},\"r12_own_class_receiver\":{},\"r12_class_receiver_share\":{},\"r12_roots_with_no_stats\":{},\"slot_found\":{},\"slot_found_share\":{},\"call_nodes\":{},\"call_target\":{},\"call_target_share\":{},\"call_target_in_table\":{},\"call_target_in_table_share\":{}}}",
                p.core_value_nodes,
                pct_json(g.product_share()),
                p.member_nodes,
                p.class_receiver,
                pct_json(p.class_receiver_pct()),
                p.r12_access,
                p.r12_own_class,
                pct_json(p.r12_class_receiver_pct()),
                p.r12_no_stats,
                p.slot_found,
                pct_json(p.slot_found_pct()),
                p.call_nodes,
                p.call_target,
                pct_json(pct(p.call_target, p.call_nodes)),
                p.call_target_in_table,
                pct_json(pct(p.call_target_in_table, p.call_nodes))
            );
        }
        out.push('}');
    }
    out.push_str("\n]");
    if !set.drops_only {
        let (vj, vn) = pooled.value_core();
        let _ = write!(
            out,
            ",\"pooled\":{{\"value_joined\":{vj},\"value_nodes\":{vn},\"share\":{}}},\"gate\":\"{}\",\"off_ramp_r12_form\":",
            pct_json(pct(vj, vn)),
            gate_of(set, groups)
        );
        let r12 = off_ramp_of(set, groups, real_total, Form::R12);
        let record = off_ramp_of(set, groups, real_total, Form::Record);
        js(&mut out, &r12);
        out.push_str(",\"off_ramp_record_form\":");
        js(&mut out, &record);
    }
    out.push_str("}\n");
    out
}

/// The markdown of a run.
fn to_markdown(set: &Settings, groups: &[GroupRun], real_total: usize) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# HINT-SET {} (H37 A1h items 4 and 5)\n",
        if set.drops_only {
            "drops (shakedown: no share)"
        } else {
            "join gate and SP-HintPrecision"
        }
    );
    let _ = writeln!(
        out,
        "- head {}, tsrs pin {}, {}",
        set.head, set.tsrs_pin, set.oxc
    );
    let _ = writeln!(
        out,
        "- gate line 99.5% per group (value form, 24 R13 core kinds); --min-product-share {}\n",
        pct_text(set.min)
    );
    let mut pooled = Kinds::new();
    for g in groups {
        let _ = writeln!(out, "## {} ({} {})\n", g.row.id, g.row.pin, g.pins.commit);
        let _ = writeln!(
            out,
            "- checkout stamp {}; types stamp {}; TS flags {} (from the group row); real-app {}",
            g.pins.checkout_stamp,
            g.pins.types_stamp,
            g.row.flags.to_bits(),
            u8::from(g.row.real_app)
        );
        let st = &g.stats.sum;
        let _ = writeln!(
            out,
            "- ep9-typecheck stats (tsrs {}): roots with type errors {}; records {}, merged {}, panics {}; roots with no stats row {}",
            g.stats_tsrs,
            g.stats.with_type_errors,
            st.records,
            st.merged,
            st.panics,
            g.stats.missing
        );
        let table = match &g.read {
            Err(reason) => {
                let _ = writeln!(
                    out,
                    "- read: the whole input drops ({}): no node count, gate FAIL\n",
                    reason.name()
                );
                continue;
            }
            Ok(table) => table,
        };
        let m = &table.measure;
        let _ = writeln!(
            out,
            "- read: ok (tsrs {}); roots {}; table: {} code files, {} .d.ts files",
            table.tsrs, m.roots, table.code_files, table.decl_files
        );
        let _ = writeln!(
            out,
            "- roots not in the table: {}; table code files that are not roots: {}",
            table.not_in_table.len(),
            table.not_roots.len()
        );
        for path in table.not_roots.iter().take(10) {
            let _ = writeln!(out, "  - not a root: {path}");
        }
        let _ = writeln!(out, "- product drops: {}", drops_text(&m.product));
        let _ = writeln!(
            out,
            "- measure drops (type errors read): {}",
            drops_text(&m.measure_counts)
        );
        md_list(&mut out, "joined again with an empty table", &m.rejoined);
        md_list(&mut out, "no node count (gate FAIL)", &m.no_count);
        if set.drops_only {
            out.push('\n');
            continue;
        }
        pooled.add_all(&m.kinds);
        let (vj, vn) = m.kinds.value_core();
        let (aj, an) = m.kinds.all_core();
        let _ = writeln!(
            out,
            "- **gate: {vj} / {vn} = {} -> {}** (all-node form {aj} / {an} = {})",
            pct_text(pct(vj, vn)),
            if g.gate() { "PASS" } else { "FAIL" },
            pct_text(pct(aj, an))
        );
        let p = &m.precision;
        let counts = match g.counts(set.min) {
            None => "not read".to_string(),
            Some(true) => "counts".to_string(),
            Some(false) if !m.no_count.is_empty() => {
                format!("VOID (roots with no node count: {})", m.no_count.len())
            }
            Some(false) => "VOID".to_string(),
        };
        let _ = writeln!(
            out,
            "- precision (product view; {} of the core value nodes, {counts}): class-receiver, record form {} / {} = {}; class-receiver, R12 form {} / {} = {} (roots with no stats row {}); slot-found {} = {}; call-target {} / {} = {} (in the table {} = {}); any share {} (any {}, unknown {}, error {} of {} value nodes)\n",
            pct_text(g.product_share()),
            p.class_receiver,
            p.member_nodes,
            pct_text(p.class_receiver_pct()),
            p.r12_own_class,
            p.r12_access,
            pct_text(p.r12_class_receiver_pct()),
            p.r12_no_stats,
            p.slot_found,
            pct_text(p.slot_found_pct()),
            p.call_target,
            p.call_nodes,
            pct_text(pct(p.call_target, p.call_nodes)),
            p.call_target_in_table,
            pct_text(pct(p.call_target_in_table, p.call_nodes)),
            pct_text(pct(st.any + st.unknown + st.error, st.value_nodes)),
            st.any,
            st.unknown,
            st.error,
            st.value_nodes
        );
        out.push_str("| kind | value nodes | value joined | share | all nodes | all joined |\n");
        out.push_str("|---|---:|---:|---:|---:|---:|\n");
        for kind in CORE {
            let s = usize::from(kind.code());
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} | {} |",
                kind.name(),
                m.kinds.value_nodes[s],
                m.kinds.value_joined[s],
                pct_text(pct(m.kinds.value_joined[s], m.kinds.value_nodes[s])),
                m.kinds.nodes[s],
                m.kinds.joined[s]
            );
        }
        out.push('\n');
    }
    if !set.drops_only {
        let (vj, vn) = pooled.value_core();
        let _ = writeln!(out, "## Result\n");
        for g in groups {
            let _ = writeln!(
                out,
                "- {}: {}",
                g.row.id,
                if g.gate() { "PASS" } else { "FAIL" }
            );
        }
        let _ = writeln!(
            out,
            "- pooled (a print, not the gate): {vj} / {vn} = {}",
            pct_text(pct(vj, vn))
        );
        let gate = gate_of(set, groups);
        if set.partial {
            let _ = writeln!(
                out,
                "- **join gate: {gate}** ({} of {} groups; not the gate)",
                groups.len(),
                set.table_groups
            );
        } else {
            let _ = writeln!(out, "- **join gate: {gate}**");
        }
        let _ = writeln!(
            out,
            "- D18 off-ramp, R12 form of class-receiver: {}",
            off_ramp_of(set, groups, real_total, Form::R12)
        );
        let _ = writeln!(
            out,
            "- D18 off-ramp, record form of class-receiver: {}",
            off_ramp_of(set, groups, real_total, Form::Record)
        );
    }
    out
}

/// A file as text with no line end at the end, or `none`.
fn read_trim(path: &str) -> String {
    std::fs::read_to_string(path).map_or_else(|_| "none".to_string(), |s| s.trim().to_string())
}

/// The oxc version of the root Cargo.toml (the `oxc_parser` pin).
fn oxc_version() -> String {
    let text = std::fs::read_to_string("Cargo.toml").unwrap_or_default();
    text.lines()
        .find_map(|l| l.strip_prefix("oxc_parser = \"="))
        .and_then(|v| v.strip_suffix('"'))
        .map_or_else(|| "oxc ?".to_string(), |v| format!("oxc {v}"))
}

/// Runs one group (module doc).
fn run_group(row: &Row, table_dir: &str, work: &str) -> Result<GroupRun, String> {
    let group_dir = join_path(table_dir, &format!("groups/{}", row.id));
    let checkout = if row.pin == "-" {
        group_dir.clone()
    } else {
        format!("third_party/{}", row.pin)
    };
    let prefix = rel_prefix(&group_dir, &checkout);
    let pins = Pins {
        commit: if row.pin == "-" {
            "-".to_string()
        } else {
            read_trim(&format!("third_party/{}.commit", row.pin))
        },
        checkout_stamp: if row.pin == "-" {
            "-".to_string()
        } else {
            read_trim(&format!("{checkout}/.ep9-stamp"))
        },
        types_stamp: read_trim(&format!("third_party/hint-types/{}/.ep9-stamp", row.id)),
    };
    let roots_path = format!("{group_dir}/roots.txt");
    let roots_text = std::fs::read_to_string(&roots_path)
        .map_err(|e| format!("cannot read {roots_path}: {e}"))?;
    let roots: Vec<Root> = roots_text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let file = format!("{checkout}/{}", l.trim());
            Root {
                path: format!("{prefix}{}", l.trim()),
                text: std::fs::read_to_string(&file)
                    .map_err(|e| format!("cannot read {file}: {e}")),
            }
        })
        .collect();
    if roots.is_empty() {
        return Err(format!("{roots_path} has no root"));
    }
    let stats_path = format!("{work}/{}.stats.json", row.id);
    let stats_text = std::fs::read_to_string(&stats_path)
        .map_err(|e| format!("cannot read {stats_path}: {e}"))?;
    let (stats_tsrs, files) = parse_stats(&stats_text).map_err(|e| format!("{stats_path}: {e}"))?;
    let stats = stats_of_roots(&files, &roots);
    let ep9h_path = format!("{work}/{}.ep9h", row.id);
    let bytes = std::fs::read(&ep9h_path).map_err(|e| format!("cannot read {ep9h_path}: {e}"))?;
    let read = read_table(&bytes, row).map(|hints| {
        let (code_files, decl_files, not_in_table, not_roots) = table_side(&hints, &roots);
        let mut tsrs = String::new();
        for b in hints.header.tsrs_commit {
            let _ = write!(tsrs, "{b:02x}");
        }
        TableInfo {
            tsrs,
            code_files,
            decl_files,
            not_in_table,
            not_roots,
            measure: measure_group(&hints, &roots, &files),
        }
    });
    Ok(GroupRun {
        row: row.clone(),
        group_dir,
        checkout,
        pins,
        read,
        stats_tsrs,
        stats,
    })
}

/// The parsed arguments.
struct Args {
    work: String,
    table: String,
    groups: Vec<String>,
    drops_only: bool,
    min: Option<f64>,
    head: String,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut out = Args {
        work: String::new(),
        table: "tools/hint-set/groups.txt".to_string(),
        groups: Vec::new(),
        drops_only: false,
        min: None,
        head: "unknown".to_string(),
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{arg} needs a value"))
        };
        match arg.as_str() {
            "--work" => out.work = value()?,
            "--table" => out.table = value()?,
            "--group" => {
                let id = value()?;
                if out.groups.contains(&id) {
                    return Err(format!("--group {id} is given twice"));
                }
                out.groups.push(id);
            }
            "--head" => out.head = value()?,
            "--min-product-share" => {
                let v = value()?;
                let min = v
                    .parse::<f64>()
                    .ok()
                    .filter(|m| (0.0..=100.0).contains(m))
                    .ok_or_else(|| format!("--min-product-share {v}: not a percent"))?;
                out.min = Some(min);
            }
            "--drops-only" => out.drops_only = true,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if out.work.is_empty() {
        return Err("--work <dir> is needed".to_string());
    }
    Ok(out)
}

fn run(args: &Args) -> Result<(String, String), String> {
    let table_text = std::fs::read_to_string(&args.table)
        .map_err(|e| format!("cannot read {}: {e}", args.table))?;
    let rows = parse_table(&table_text).map_err(|e| format!("{}: {e}", args.table))?;
    let table_dir = Path::new(&args.table)
        .parent()
        .and_then(Path::to_str)
        .unwrap_or("")
        .to_string();
    let chosen: Vec<&Row> = if args.groups.is_empty() {
        rows.iter().collect()
    } else {
        args.groups
            .iter()
            .map(|id| {
                rows.iter()
                    .find(|r| &r.id == id)
                    .ok_or_else(|| format!("no group {id} in {}", args.table))
            })
            .collect::<Result<_, _>>()?
    };
    let partial = chosen.len() != rows.len();
    let mut groups = Vec::new();
    for row in chosen {
        groups.push(run_group(row, &table_dir, &args.work)?);
    }
    let set = Settings {
        head: args.head.clone(),
        tsrs_pin: read_trim("third_party/tsrs.commit"),
        oxc: oxc_version(),
        drops_only: args.drops_only,
        min: args.min,
        partial,
        table_groups: rows.len(),
    };
    let real_total = rows.iter().filter(|r| r.real_app).count();
    Ok((
        to_json(&set, &groups, real_total),
        to_markdown(&set, &groups, real_total),
    ))
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let result = parse_args(&argv).and_then(|args| {
        let (json, md) = run(&args)?;
        for (name, text) in [("hint-set.json", &json), ("hint-set.md", &md)] {
            let path = format!("{}/{name}", args.work);
            std::fs::write(&path, text).map_err(|e| format!("cannot write {path}: {e}"))?;
        }
        Ok((json, md))
    });
    match result {
        Ok((json, md)) => {
            println!("{md}");
            println!("```json\n{json}```");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("hint_set: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ep9_hints::{ClassEntry, DeclRef, Record, Repr};

    fn rec(start: u32, end: u32, kind: NodeKind) -> Record {
        Record {
            start,
            end,
            kind,
            repr: Repr::None,
            element: Repr::None,
            non_null: false,
            dts_lib: false,
            enum_const: None,
            confidence: 0,
            class: None,
            slot: None,
            call_target: None,
        }
    }

    /// A table of `files` (path, text, type errors, records), written and read back by
    /// `ep9_hints` (so it is canonical), with `classes` (slot counts).
    fn table(files: &[(&str, &str, bool, Vec<Record>)], classes: &[u32]) -> Hints {
        let mut sorted: Vec<&(&str, &str, bool, Vec<Record>)> = files.iter().collect();
        sorted.sort_by_key(|f| f.0);
        let mut hints = Hints {
            header: Header {
                fact_schema_version: FACT_SCHEMA_VERSION,
                ..Header::default()
            },
            files: Vec::new(),
            classes: classes
                .iter()
                .map(|&slot_count| ClassEntry {
                    decl: DeclRef { file: 0, offset: 0 },
                    slot_count,
                    first_field: 0,
                    field_count: 0,
                })
                .collect(),
            fields: Vec::new(),
            records: Vec::new(),
        };
        for (path, text, errors, records) in sorted {
            let mut records = records.clone();
            records.sort_by_key(Record::key);
            hints.files.push(FileEntry {
                path: (*path).to_string(),
                text_hash: text_hash(text),
                has_type_errors: *errors,
                first_record: u32::try_from(hints.records.len()).unwrap(),
                record_count: u32::try_from(records.len()).unwrap(),
            });
            hints.records.extend(records);
        }
        let bytes = ep9_hints::write(&hints).expect("a valid table");
        read_table(&bytes, &row("t", false)).expect("read back")
    }

    fn row(id: &str, real_app: bool) -> Row {
        Row {
            id: id.to_string(),
            pin: "-".to_string(),
            flags: TsFlags::default(),
            real_app,
        }
    }

    fn root(path: &str, text: &str) -> Root {
        Root {
            path: path.to_string(),
            text: Ok(text.to_string()),
        }
    }

    #[test]
    fn fact_schema_version_is_the_ep9_facts_one() {
        let src = include_str!("../../ep9_facts/src/lib.rs");
        let v = src
            .lines()
            .find_map(|l| l.strip_prefix("pub const FACT_SCHEMA_VERSION: u32 = "))
            .and_then(|r| r.strip_suffix(';'))
            .expect("ep9_facts has FACT_SCHEMA_VERSION");
        assert_eq!(v.parse::<u32>().unwrap(), FACT_SCHEMA_VERSION);
    }

    /// The 24 R13 core kinds, each once; not the 6 kinds of names and declarations.
    #[test]
    fn the_core_is_the_r13_core() {
        let set: BTreeSet<NodeKind> = CORE.iter().copied().collect();
        assert_eq!(set.len(), 24);
        assert_eq!(NodeKind::ALL.len() - set.len(), 6);
        for kind in [
            NodeKind::BindingIdentifier,
            NodeKind::Class,
            NodeKind::PropertyDefinition,
            NodeKind::MethodDefinition,
            NodeKind::FormalParameter,
            NodeKind::VariableDeclarator,
        ] {
            assert!(!set.contains(&kind), "{kind:?}");
        }
        assert!(MEMBER.iter().chain(&CALL).all(|k| set.contains(k)));
    }

    /// F10: the flags come from the group table (the 3 real-app rows).
    #[test]
    fn the_group_table_gives_the_flags() {
        let rows = parse_table(include_str!("../../../tools/hint-set/groups.txt")).unwrap();
        let got: Vec<(&str, &str, u32, bool)> = rows
            .iter()
            .map(|r| (r.id.as_str(), r.pin.as_str(), r.flags.to_bits(), r.real_app))
            .collect();
        assert_eq!(
            got,
            [
                ("ts-compiler", "hint-typescript", 0, true),
                ("vscode-base-editor", "hint-vscode", 2, true),
                ("hono", "hint-hono", 1, true),
            ]
        );
        assert!(parse_table("a b 0 0 0").is_err());
        assert!(parse_table("a b 0 0 2 1").is_err());
        assert!(parse_table("a b 0 0 0 1\na c 0 0 0 1").is_err());
        assert!(parse_table("# only a comment\n").is_err());
    }

    #[test]
    fn the_table_path_is_relative_to_the_group_dir() {
        assert_eq!(
            rel_prefix(
                "tools/hint-set/groups/ts-compiler",
                "third_party/hint-typescript"
            ),
            "../../../../third_party/hint-typescript/"
        );
        assert_eq!(
            rel_prefix("tools/hint-set/groups/fx", "tools/hint-set/groups/fx"),
            ""
        );
        assert_eq!(rel_prefix("a/b", "a/c/d"), "../c/d/");
        assert_eq!(join_path("", "groups/x"), "groups/x");
        assert_eq!(goal_of("src/a.ts"), SourceOpts::module());
        assert_eq!(goal_of("src/a.cts"), SourceOpts::script(Strictness::Sloppy));
    }

    /// F10, S5: a table written with other flags drops the whole input.
    #[test]
    fn a_table_with_other_flags_drops_the_whole_input() {
        let hints = Hints {
            header: Header {
                fact_schema_version: FACT_SCHEMA_VERSION,
                ts_flags: TsFlags {
                    use_define_for_class_fields: true,
                    ..TsFlags::default()
                },
                ..Header::default()
            },
            files: Vec::new(),
            classes: Vec::new(),
            fields: Vec::new(),
            records: Vec::new(),
        };
        let bytes = ep9_hints::write(&hints).unwrap();
        assert_eq!(
            read_table(&bytes, &row("t", true)).err(),
            Some(DropReason::TsFlags)
        );
        let mut hono = row("hono", true);
        hono.flags.use_define_for_class_fields = true;
        assert!(read_table(&bytes, &hono).is_ok());
    }

    /// F1: every root is in the denominator. a.ts joins; b.ts has a kind-mismatch record and
    /// c.ts type errors (the measure reads its records); z.ts is not in the table; e.tsx is no
    /// TS or JS path (no node count, so the gate is FAIL).
    #[test]
    fn every_root_is_in_the_denominator() {
        let a = "let a = 1 + 2;";
        let b = "f(x);";
        let c = "g(1);";
        let z = "h;";
        let hints = table(
            &[
                (
                    "a.ts",
                    a,
                    false,
                    vec![
                        rec(8, 13, NodeKind::BinaryExpression),
                        rec(8, 9, NodeKind::NumericLiteral),
                        rec(12, 13, NodeKind::NumericLiteral),
                    ],
                ),
                (
                    "b.ts",
                    b,
                    false,
                    vec![
                        rec(0, 4, NodeKind::CallExpression),
                        rec(0, 1, NodeKind::NumericLiteral),
                    ],
                ),
                (
                    "c.ts",
                    c,
                    true,
                    vec![
                        rec(0, 4, NodeKind::CallExpression),
                        rec(0, 1, NodeKind::IdentifierReference),
                        rec(2, 3, NodeKind::NumericLiteral),
                    ],
                ),
            ],
            &[],
        );
        let roots = [
            root("a.ts", a),
            root("b.ts", b),
            root("c.ts", c),
            root("z.ts", z),
        ];
        let none = BTreeMap::new();
        let m = measure_group(&hints, &roots, &none);
        // a: 3 of 3; b: 0 of 3 (f, x, the call); c: 3 of 3; z: 0 of 1.
        assert_eq!(m.kinds.value_core(), (6, 10));
        assert!(m.no_count.is_empty(), "{:?}", m.no_count);
        let why: Vec<&str> = m.rejoined.iter().map(|r| r.1.as_str()).collect();
        assert_eq!(why.len(), 2, "{why:?}");
        assert!(
            why[0].starts_with("kind-mismatch: NumericLiteral at 0..1 \"f\""),
            "{why:?}"
        );
        assert!(why[1].contains("not-in-table"), "{why:?}");
        let nonzero = |c: &JoinCounts| -> Vec<(&'static str, u64)> {
            c.per_reason().into_iter().filter(|r| r.1 > 0).collect()
        };
        assert_eq!(
            nonzero(&m.product),
            [
                ("not-in-table", 1),
                ("type-errors", 1),
                ("kind-mismatch", 1)
            ]
        );
        assert_eq!(
            nonzero(&m.measure_counts),
            [("not-in-table", 1), ("kind-mismatch", 1)]
        );
        // The product view holds a.ts only: 3 of the 10 core value nodes. a.ts has no stats
        // row, so the R12 form has no share.
        assert_eq!(m.precision.core_value_nodes, 3);
        assert_eq!(m.precision.r12_no_stats, 1);
        assert_eq!(m.precision.r12_class_receiver_pct(), None);
        let table_side = table_side(&hints, &roots);
        assert_eq!(table_side, (3, 0, vec!["z.ts".to_string()], Vec::new()));
        // 60% is below the line: FAIL. A root with no node count: FAIL also at 100%.
        let run = |measure: Measure| GroupRun {
            row: row("g", true),
            group_dir: String::new(),
            checkout: String::new(),
            pins: Pins::default(),
            read: Ok(TableInfo {
                tsrs: String::new(),
                code_files: 0,
                decl_files: 0,
                not_in_table: Vec::new(),
                not_roots: Vec::new(),
                measure,
            }),
            stats_tsrs: String::new(),
            stats: RootStats::default(),
        };
        assert!(!run(m).gate());
        let full = measure_group(&hints, &[root("a.ts", a)], &none);
        assert_eq!(full.kinds.value_core(), (3, 3));
        assert!(run(full).gate());
        let with_tsx = measure_group(&hints, &[root("a.ts", a), root("e.tsx", z)], &none);
        assert_eq!(with_tsx.kinds.value_core(), (3, 3));
        assert_eq!(with_tsx.no_count.len(), 1);
        assert!(
            with_tsx.no_count[0].1.contains("ts-source"),
            "{:?}",
            with_tsx.no_count
        );
        assert!(!run(with_tsx).gate());
        // A root that does not compile: no node count either.
        let bad = measure_group(&hints, &[root("a.ts", a), root("y.ts", "let = ;")], &none);
        assert_eq!(bad.no_count.len(), 1);
        assert!(
            bad.no_count[0].1.starts_with("hints dropped: not-in-table"),
            "{:?}",
            bad.no_count
        );
    }

    /// The gate line in integers: 995 of 1000 passes, 994 does not (F3 per group).
    #[test]
    fn the_gate_line_is_99_5_per_group() {
        let at = |joined: u64, nodes: u64| joined * 1000 >= nodes * GATE_PER_MILLE;
        assert!(at(995, 1000));
        assert!(!at(994, 1000));
        assert!(at(1990, 2000));
        assert!(!at(1989, 2000));
    }

    /// The precision counts of the product view (F11a, F11b): class-receiver and slot-found
    /// over the member value nodes, call-target with the dts/lib bit; the R12 form of
    /// class-receiver from the stats row of the root.
    #[test]
    fn precision_counts_member_and_call_records() {
        let src = "o.a; o.b; f(1); g();";
        assert_eq!(
            (&src[0..3], &src[5..8], &src[10..14], &src[16..19]),
            ("o.a", "o.b", "f(1)", "g()")
        );
        let mut a = rec(0, 3, NodeKind::StaticMemberExpression);
        a.class = Some(0);
        a.slot = Some(0);
        let mut b = rec(5, 8, NodeKind::StaticMemberExpression);
        b.class = Some(0);
        let mut f = rec(10, 14, NodeKind::CallExpression);
        f.call_target = Some(DeclRef { file: 0, offset: 0 });
        let mut g = rec(16, 19, NodeKind::CallExpression);
        g.dts_lib = true;
        let hints = table(&[("a.ts", src, false, vec![a, b, f, g])], &[1]);
        let row = FileStats {
            dynamic_access: 4,
            own_class_receiver: 1,
            ..FileStats::default()
        };
        let stats = BTreeMap::from([("a.ts".to_string(), row)]);
        let m = measure_group(&hints, &[root("a.ts", src)], &stats);
        let p = m.precision;
        assert_eq!((p.member_nodes, p.class_receiver, p.slot_found), (2, 2, 1));
        assert_eq!(
            (p.call_nodes, p.call_target, p.call_target_in_table),
            (2, 2, 1)
        );
        assert_eq!(p.class_receiver_pct(), Some(100.0));
        assert_eq!(p.slot_found_pct(), Some(50.0));
        assert_eq!((p.r12_access, p.r12_own_class, p.r12_no_stats), (4, 1, 0));
        assert_eq!(p.class_receiver_of(Form::R12), Some(25.0));
        assert_eq!(p.class_receiver_of(Form::Record), Some(100.0));
    }

    /// F11c and the off-ramp: a VOID group does not count; 2 of 3 real-app groups trip. Each
    /// form reads its own class-receiver share.
    #[test]
    fn the_off_ramp_needs_two_counted_real_app_groups() {
        /// The off-ramp of a table with 3 real-app rows.
        fn read(groups: &[GroupRun], min: Option<f64>, form: Form) -> String {
            off_ramp(groups, min, 3, form)
        }
        // class: of 100 member nodes (record form); r12: of 50 R12 accesses.
        let group = |id: &str, class: u64, r12_class: u64, slot: u64, product: u64| {
            let mut kinds = Kinds::new();
            kinds.value_nodes[usize::from(NodeKind::IdentifierReference.code())] = 100;
            let measure = Measure {
                roots: 1,
                kinds,
                measure_counts: JoinCounts::default(),
                product: JoinCounts::default(),
                precision: Precision {
                    core_value_nodes: product,
                    member_nodes: 100,
                    class_receiver: class,
                    slot_found: slot,
                    r12_access: 50,
                    r12_own_class: r12_class,
                    ..Precision::default()
                },
                rejoined: Vec::new(),
                no_count: Vec::new(),
            };
            GroupRun {
                row: row(id, true),
                group_dir: String::new(),
                checkout: String::new(),
                pins: Pins::default(),
                read: Ok(TableInfo {
                    tsrs: String::new(),
                    code_files: 0,
                    decl_files: 0,
                    not_in_table: Vec::new(),
                    not_roots: Vec::new(),
                    measure,
                }),
                stats_tsrs: String::new(),
                stats: RootStats::default(),
            }
        };
        let (r12, record) = (Form::R12, Form::Record);
        // Both forms 4%; both forms 40%.
        let low = |id: &str, product: u64| group(id, 4, 2, 1, product);
        let high = |id: &str| group(id, 40, 20, 10, 100);
        assert_eq!(
            read(&[low("a", 100), low("b", 100), high("c")], None, r12),
            "not read (no --min-product-share)"
        );
        for form in [r12, record] {
            let trips = read(&[low("a", 100), low("b", 100), high("c")], Some(80.0), form);
            assert!(trips.starts_with("D18 = (c)"), "{form:?}: {trips}");
        }
        // b holds 50% of its core value nodes in the product view: VOID at 80%.
        assert_eq!(low("b", 50).counts(Some(80.0)), Some(false));
        let open = read(&[low("a", 100), low("b", 50), high("c")], Some(80.0), r12);
        assert!(open.starts_with("open:"), "{open}");
        let quiet = read(&[low("a", 100), high("b"), high("c")], Some(80.0), r12);
        assert!(quiet.starts_with("not tripped"), "{quiet}");
        // The record form base also holds static, namespace and enum accesses: at 4% there and
        // 20% in the R12 form, only the record form trips.
        let mixed = |id: &str| group(id, 4, 10, 1, 100);
        let groups = [mixed("a"), mixed("b"), high("c")];
        assert!(read(&groups, Some(80.0), record).starts_with("D18 = (c)"));
        assert!(read(&groups, Some(80.0), r12).starts_with("not tripped"));
    }

    /// A group run of `measure` (a real-app row).
    fn group_run(id: &str, measure: Measure) -> GroupRun {
        GroupRun {
            row: row(id, true),
            group_dir: String::new(),
            checkout: String::new(),
            pins: Pins::default(),
            read: Ok(TableInfo {
                tsrs: String::new(),
                code_files: 0,
                decl_files: 0,
                not_in_table: Vec::new(),
                not_roots: Vec::new(),
                measure,
            }),
            stats_tsrs: String::new(),
            stats: RootStats::default(),
        }
    }

    fn settings(min: Option<f64>, partial: bool) -> Settings {
        Settings {
            head: "h".to_string(),
            tsrs_pin: "t".to_string(),
            oxc: "oxc".to_string(),
            drops_only: false,
            min,
            partial,
            table_groups: 3,
        }
    }

    /// Codex r1 finding 2: a root with no node count is in neither side of the product share,
    /// so 2 joined roots of 3 would read 100%. Such a group is VOID: no D18 vote.
    #[test]
    fn a_root_with_no_node_count_makes_the_group_void() {
        let a = "let a = 1 + 2;";
        let records = vec![
            rec(8, 13, NodeKind::BinaryExpression),
            rec(8, 9, NodeKind::NumericLiteral),
            rec(12, 13, NodeKind::NumericLiteral),
        ];
        let hints = table(&[("a.ts", a, false, records)], &[]);
        let none = BTreeMap::new();
        let m = measure_group(&hints, &[root("a.ts", a), root("y.ts", "let = ;")], &none);
        assert_eq!(m.no_count.len(), 1, "{:?}", m.no_count);
        assert_eq!(
            (m.precision.core_value_nodes, m.kinds.value_core().1),
            (3, 3)
        );
        let g = group_run("g", m);
        assert_eq!(g.product_share(), Some(100.0));
        assert_eq!(g.counts(Some(80.0)), Some(false));
        assert_eq!(g.counts(None), None);
        let md = to_markdown(&settings(Some(80.0), false), &[g], 3);
        assert!(md.contains("VOID (roots with no node count: 1)"), "{md}");
        // Without the root that does not compile the group counts.
        let whole = measure_group(&hints, &[root("a.ts", a)], &none);
        assert_eq!(group_run("g", whole).counts(Some(80.0)), Some(true));
    }

    /// Codex r1 finding 1: a group id given twice is a usage error (it would give one group 2
    /// D18 votes), and a run of some rows of the table prints PARTIAL, not PASS, and does not
    /// read the off-ramp.
    #[test]
    fn a_partial_run_is_not_the_gate() {
        let argv = |a: &[&str]| -> Vec<String> { a.iter().map(|s| (*s).to_string()).collect() };
        let twice = parse_args(&argv(&[
            "--work", "w", "--group", "hono", "--group", "hono",
        ]));
        assert_eq!(twice.err().as_deref(), Some("--group hono is given twice"));
        let two = parse_args(&argv(&["--work", "w", "--group", "hono", "--group", "ts"])).unwrap();
        assert_eq!(two.groups, ["hono", "ts"]);
        let a = "let a = 1 + 2;";
        let records = vec![
            rec(8, 13, NodeKind::BinaryExpression),
            rec(8, 9, NodeKind::NumericLiteral),
            rec(12, 13, NodeKind::NumericLiteral),
        ];
        let hints = table(&[("a.ts", a, false, records)], &[]);
        let none = BTreeMap::new();
        let one = || {
            vec![group_run(
                "hono",
                measure_group(&hints, &[root("a.ts", a)], &none),
            )]
        };
        assert!(one()[0].gate());
        let full = settings(Some(80.0), false);
        assert_eq!(gate_of(&full, &one()), "PASS");
        let part = settings(Some(80.0), true);
        assert_eq!(gate_of(&part, &one()), "PARTIAL");
        let md = to_markdown(&part, &one(), 3);
        assert!(
            md.contains("- **join gate: PARTIAL** (1 of 3 groups; not the gate)"),
            "{md}"
        );
        assert!(!md.contains("join gate: PASS"), "{md}");
        assert!(
            md.contains(
                "- D18 off-ramp, R12 form of class-receiver: not read (partial run: 1 of 3 groups)"
            ),
            "{md}"
        );
        let json = to_json(&part, &one(), 3);
        assert!(
            json.contains(",\"gate\":\"PARTIAL\",\"off_ramp_r12_form\":\"not read (partial run: 1 of 3 groups)\",\"off_ramp_record_form\":\"not read (partial run"),
            "{json}"
        );
        assert!(to_json(&full, &one(), 3).contains(",\"gate\":\"PASS\",\"off_ramp_r12_form\":"));
    }

    /// The stats JSON form of ep9-typecheck (`records::stats_json`).
    #[test]
    fn the_stats_json_reads() {
        let text = "{\"tsrs\":\"745eb10a\",\"files\":[\n\
            {\"path\":\"a \\\"q\\\".ts\",\"has_type_errors\":false,\"value_nodes\":3,\"any\":1,\"unknown\":0,\"error\":0,\"dynamic_access\":7,\"own_class_receiver\":2,\"records\":4,\"merged\":0,\"panics\":0},\n\
            {\"path\":\"b\\u000a.ts\",\"has_type_errors\":true,\"value_nodes\":5,\"any\":0,\"unknown\":1,\"error\":2,\"records\":5,\"merged\":1,\"panics\":0}\n\
            ]}\n";
        let (tsrs, files) = parse_stats(text).unwrap();
        assert_eq!(tsrs, "745eb10a");
        assert_eq!(files.len(), 2);
        let a = files["a \"q\".ts"];
        assert_eq!((a.value_nodes, a.any, a.records), (3, 1, 4));
        assert_eq!((a.dynamic_access, a.own_class_receiver), (7, 2));
        let b = files["b\n.ts"];
        assert!(b.has_type_errors);
        assert_eq!((b.unknown, b.error, b.merged), (1, 2, 1));
        let roots = [root("a \"q\".ts", ""), root("b\n.ts", ""), root("c.ts", "")];
        let st = stats_of_roots(&files, &roots);
        assert_eq!(
            (
                st.sum.value_nodes,
                st.sum.error,
                st.with_type_errors,
                st.missing
            ),
            (8, 2, 1, 1)
        );
        assert!(parse_stats("{}").is_err());
        let mut out = String::new();
        js(&mut out, "a \"q\"\n");
        assert_eq!(out, "\"a \\\"q\\\"\\u000a\"");
    }
}

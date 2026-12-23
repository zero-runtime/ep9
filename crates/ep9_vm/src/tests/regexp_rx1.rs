//! Tests of RX1 as the RegExp backend (RX1 step 5 PR 2: `regexp_rx1.rs`, the ep9_vm feature
//! `rx1`). The tests of `tests/regexp.rs` and `tests/regexp_glue.rs` run in this build too;
//! these are the RX1 ones.
//!
//! | Test | Shows |
//! |---|---|
//! | `node_pairs_rx1` | the 535 node v24.22.1 cases of `ep9_regexp`'s golden (`tests/golden/node-pairs.txt`) through `Rx1` as `Backend`: each result equals node (no known line, as for RX0) |
//! | `differential_fixtures` | RX0 and RX1 through the trait on the patterns of that golden and of the ep9_rx1 fixtures (`tests/compiler_exec.txt`, `tests/bytecode_start.txt`), on the oracle subjects and the fixture subjects, from every start `0..=length + 1`, Latin-1 and UTF-16: both refuse, or both take the pattern and give the same outcome and spans; a pair that differs is in `rx1-known.txt` with its class |
//! | `differential_test262` (ignored) | the same on the test262 pairs (`crates/ep9_rx1/tests/corpus`; needs the checkout) |
//! | `names_equal_the_scan` | the group names of RX1's parser equal the VM's engine-free scan (`regexp::group_names`) on every pattern of those corpora |
//! | `edge_items` | the edge items of the plan's table at the trait (start and `lastIndex` bounds, sticky, the start inside a surrogate pair, split's searcher, duplicate names, indices): RX1 and RX0 give node's result |
//! | `stack_overflow_is_a_range_error` | `/(a)*b/` on 6,000,000 `a` fills the backtrack stack: `RangeError: Maximum call stack size exceeded`, as node v24.22.2 |
//! | `uv_flags_text`, `too_large_text`, `compile_error_text` | the SyntaxError texts: the flags `uv` (RX0's text), a pattern whose code is too large (at the exec, as V8), a parse error (V8's text) |
//! | `native_stack_check` | near the native limit a compile and an exec that makes code (a new program, a new subject form) throw the RangeError and do not crash; an exec of code made before runs there, as with RX0; above the line all run |
//! | `rx1_native_need_covers_the_deepest_patterns` | the probe of `RX1_NATIVE_NEED`: the stack of the deepest compile, first exec of each form and drop (stack painting), below the budget of this profile (`probe_budget`); a case that runs longer than 60 s fails it |
//! | `rx1_build_time_of_optional_chains` (ignored) | not a check: the times of `a?` x k then `a` x k, whose code build is exponential in k (as in V8) and polls nowhere |
//! | `scratch_has_the_rx0_layout` | `Rx1Scratch` has the size and the alignment of `Rx0Scratch` (also const checks); prints both |

use core::hint::black_box;
use std::collections::BTreeMap;
use std::fmt::Write as _;

use ep9_regexp::{Backend, ExecResult, Flags, Input, Rx0, Rx0Scratch, Span};

use super::{config, isolate};
use crate::abi::MatchRecord;
use crate::regexp::group_names;
use crate::regexp_rx1::{RX1_NATIVE_NEED, Rx1, Rx1Scratch};
use crate::runtime::Runtime;
use crate::{Cx, Dispatch, Isolate, JsObject, JsString, Local};

// ---- the corpora ------------------------------------------------------------------------------

pub(super) fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Reads the escape form of the golden and fixture files: `\\` is a backslash, `\uXXXX` any
/// code unit, the rest as is.
fn unescape(s: &str) -> Vec<u16> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && b.get(i + 1) == Some(&b'\\') {
            out.push(u16::from(b'\\'));
            i += 2;
        } else if b[i] == b'\\' && b.get(i + 1) == Some(&b'u') {
            out.push(u16::from_str_radix(&s[i + 2..i + 6], 16).expect("\\uXXXX"));
            i += 6;
        } else {
            out.push(u16::from(b[i]));
            i += 1;
        }
    }
    out
}

/// A pattern or subject in that escape form (a backslash as `\\`, a unit outside ASCII
/// 0x20-0x7E as `\uXXXX`): the form of `rx1-known.txt` and of the failure lines.
fn escape(units: &[u16]) -> String {
    let mut s = String::new();
    for &u in units {
        match u {
            0x5c => s.push_str("\\\\"),
            0x20..=0x7e => s.push(char::from(u as u8)),
            _ => {
                let _ = write!(s, "\\u{u:04X}");
            }
        }
    }
    s
}

/// The node golden of `ep9_regexp` (535 cases, node v24.22.1).
const NODE_PAIRS: &str = include_str!("../../../ep9_regexp/tests/golden/node-pairs.txt");
/// The exec fixture of the RX1 compiler (node v26 results).
const COMPILER_EXEC: &str = include_str!("../../../ep9_rx1/tests/compiler_exec.txt");
/// The start-index fixture of the RX1 bytecode (node v26 results).
const BYTECODE_START: &str = include_str!("../../../ep9_rx1/tests/bytecode_start.txt");
/// The known differences of RX0 and RX1 (the classes are in the file's header).
const KNOWN: &str = include_str!("rx1-known.txt");

/// The tab fields of each line of a fixture file (`#` lines and blank lines left out).
fn fields(text: &str, n: usize) -> Vec<Vec<&str>> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            assert_eq!(f.len(), n, "{n} tab fields: {l}");
            f
        })
        .collect()
}

/// One (flags, pattern) of a corpus, with the subjects the corpus gives it.
struct Case {
    /// The flags text (empty for none).
    flags: String,
    pattern: Vec<u16>,
    subjects: Vec<Vec<u16>>,
}

/// Adds the subject `s` of (`flags`, `pattern`) to `out` (one case per pair).
fn add_case(out: &mut Vec<Case>, flags: &str, pattern: Vec<u16>, s: Option<Vec<u16>>) {
    let i = match out
        .iter()
        .position(|c| c.flags == flags && c.pattern == pattern)
    {
        Some(i) => i,
        None => {
            out.push(Case {
                flags: flags.to_owned(),
                pattern,
                subjects: Vec::new(),
            });
            out.len() - 1
        }
    };
    if let Some(s) = s
        && !out[i].subjects.contains(&s)
    {
        out[i].subjects.push(s);
    }
}

/// The flags column of the ep9_rx1 fixtures (`-` for none).
fn fixture_flags(f: &str) -> &str {
    if f == "-" { "" } else { f }
}

/// The cases of the node golden and of both ep9_rx1 fixtures.
fn fixture_cases() -> Vec<Case> {
    let mut out = Vec::new();
    for f in fields(NODE_PAIRS, 5) {
        add_case(&mut out, f[1], unescape(f[0]), Some(unescape(f[3])));
    }
    for f in fields(COMPILER_EXEC, 4) {
        add_case(
            &mut out,
            fixture_flags(f[0]),
            unescape(f[1]),
            Some(unescape(f[2])),
        );
    }
    for f in fields(BYTECODE_START, 5) {
        add_case(
            &mut out,
            fixture_flags(f[0]),
            unescape(f[1]),
            Some(unescape(f[2])),
        );
    }
    out
}

/// The subjects of the ep9_rx1 oracle tests (`tests_bytecode.rs` `oracle_subjects`): a few
/// fixed ones (Latin-1, case pairs, astral), the pattern, and the pattern without its syntax
/// characters, each once.
fn oracle_subjects(pattern: &[u16]) -> Vec<Vec<u16>> {
    let mut out: Vec<Vec<u16>> = ["", "aAbBzZ09_ -\n\r\t.$^", "éÉſKİı😀𐀀x", "xaaaaaaaaay"]
        .iter()
        .map(|s| units(s))
        .collect();
    out.push(pattern.to_vec());
    out.push(
        pattern
            .iter()
            .copied()
            .filter(|&u| !b"\\^$.*+?()[]{}|".iter().any(|&m| u16::from(m) == u))
            .collect(),
    );
    let mut seen = std::collections::BTreeSet::new();
    out.retain(|s| seen.insert(s.clone()));
    out
}

// ---- running a backend ------------------------------------------------------------------------

/// The polls one exec may take in the differential tests: a search longer than this many
/// poll intervals ends as `Interrupted`, and the test does not compare it.
const POLL_CAP: u32 = 20_000;

/// One exec of `program` with backend `B`, as text: `null`, `match s-e ...` (`-` for a group
/// that took no part), or the outcome's name. `latin1`: the subject in the one-byte form (every
/// unit must be below 0x100).
fn run_one<B: Backend>(
    program: &B::Program,
    subject: &[u16],
    start: usize,
    latin1: bool,
    scratch: &mut B::Scratch,
) -> String {
    let bytes: Vec<u8>;
    let input = if latin1 {
        bytes = subject
            .iter()
            .map(|&u| u8::try_from(u).expect("a Latin-1 unit"))
            .collect();
        Input::Latin1(&bytes)
    } else {
        Input::Utf16(subject)
    };
    let mut caps = Vec::new();
    let mut polls = 0u32;
    let mut poll = || {
        polls += 1;
        polls > poll_cap()
    };
    let r = B::exec(program, input, start, &mut caps, scratch, &mut poll);
    result_text(r, &caps)
}

fn result_text(r: ExecResult, caps: &[Option<Span>]) -> String {
    match r {
        ExecResult::NoMatch => "null".into(),
        ExecResult::Match => {
            let spans: Vec<String> = caps
                .iter()
                .map(|c| match c {
                    Some((s, e)) => format!("{s}-{e}"),
                    None => "-".into(),
                })
                .collect();
            format!("match {}", spans.join(" "))
        }
        other => format!("{other:?}"),
    }
}

fn is_latin1(s: &[u16]) -> bool {
    s.iter().all(|&u| u < 0x100)
}

/// The flags of a flags text, or `None` (a bad letter or a letter twice).
fn flags_of(f: &str) -> Option<Flags> {
    Flags::parse(&units(f))
}

/// RX0 against RX1 on one case: `Ok(compared)` when both refuse or both give the same result
/// on every subject, start and form (`compared` execs; an `Interrupted` one is not compared),
/// else `Err` with the first difference.
fn differ(case: &Case, s0: &mut Rx0Scratch, s1: &mut Rx1Scratch) -> Result<usize, String> {
    let Some(flags) = flags_of(&case.flags) else {
        return Ok(0);
    };
    let p0 = Rx0::compile(&case.pattern, flags);
    let p1 = Rx1::compile(&case.pattern, flags);
    let (p0, p1) = match (p0, p1) {
        (Err(_), Err(_)) => return Ok(0),
        (Ok(p0), Ok(p1)) => (p0, p1),
        (p0, p1) => {
            return Err(format!(
                "compile: rx0 {}, rx1 {}",
                p0.map_or_else(|e| e.message, |_| "ok".into()),
                p1.map_or_else(|e| e.message, |_| "ok".into())
            ));
        }
    };
    let mut subjects = oracle_subjects(&case.pattern);
    for s in &case.subjects {
        if !subjects.contains(s) {
            subjects.push(s.clone());
        }
    }
    let mut compared = 0;
    for s in &subjects {
        for latin1 in [false, true] {
            if latin1 && !is_latin1(s) {
                continue;
            }
            for start in 0..=s.len() + 1 {
                let a = run_one::<Rx0>(&p0, s, start, latin1, s0);
                let b = run_one::<Rx1>(&p1, s, start, latin1, s1);
                if not_compared(a == "Interrupted" || b == "Interrupted") {
                    continue;
                }
                if a != b {
                    return Err(format!(
                        "subject {} start {start} {}: rx0 {a}, rx1 {b}",
                        escape(s),
                        if latin1 { "Latin-1" } else { "UTF-16" }
                    ));
                }
                compared += 1;
            }
        }
    }
    Ok(compared)
}

/// The rows of `rx1-known.txt`: (flags, escaped pattern) -> class.
fn known_rows() -> BTreeMap<(String, String), String> {
    let mut m = BTreeMap::new();
    for (n, line) in KNOWN.lines().enumerate() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.splitn(4, '\t').collect();
        assert_eq!(f.len(), 4, "rx1-known.txt:{}: 4 tab fields", n + 1);
        assert!(
            KNOWN_CLASSES.contains(&f[0]),
            "rx1-known.txt:{}: a class",
            n + 1
        );
        let flags = if f[1] == "-" { "" } else { f[1] };
        let old = m.insert((flags.to_owned(), f[2].to_owned()), f[0].to_owned());
        assert!(old.is_none(), "rx1-known.txt:{}: one row per pair", n + 1);
    }
    m
}

/// Runs [`differ`] on every case; checks the differences against `rx1-known.txt`: each pair
/// that differs has a row, and each row of a pair of this corpus differs. Returns the counts
/// (cases, execs compared, known rows used).
fn check_differential(cases: &[Case]) -> (usize, usize, usize) {
    let known = known_rows();
    let (mut s0, mut s1) = (Rx0Scratch::default(), Rx1Scratch::default());
    let (mut compared, mut used) = (0, 0);
    let mut problems = Vec::new();
    for case in cases.iter().inspect(|c| case_starts(c)) {
        let key = (case.flags.clone(), escape(&case.pattern));
        let listed = known.get(&key);
        match (differ(case, &mut s0, &mut s1), listed) {
            (Ok(n), None) => compared += n,
            (Ok(_), Some(class)) => problems.push(format!(
                "listed ({class}) but RX0 and RX1 agree: /{}/{}",
                key.1, key.0
            )),
            (Err(_), Some(_)) => used += 1,
            (Err(d), None) => problems.push(format!(
                "new difference (add a row with its class): {}\t{}\n    {d}",
                if key.0.is_empty() { "-" } else { &key.0 },
                key.1
            )),
        }
    }
    assert!(
        problems.is_empty(),
        "{} problems of {} cases:\n{}",
        problems.len(),
        cases.len(),
        problems.join("\n")
    );
    (cases.len(), compared, used)
}

/// The group names of RX1's parse of a case, by group number - 1, in the form of
/// `regexp::group_names` (empty when no group has a name); `None` if RX1 refuses it.
fn rx1_names(case: &Case, flags: Flags) -> Option<Vec<Option<Box<[u16]>>>> {
    let re = Rx1::compile(&case.pattern, flags).ok()?;
    if re.named_captures().is_empty() {
        return Some(Vec::new());
    }
    let mut names = vec![None; re.capture_count()];
    for (name, index) in re.named_captures() {
        names[*index as usize - 1] = Some(name.clone().into_boxed_slice());
    }
    Some(names)
}

/// RX1's names against the scan on every case RX1 takes; the count of cases compared.
fn check_names(cases: &[Case]) -> usize {
    let mut problems = Vec::new();
    let mut compared = 0;
    for case in cases.iter().inspect(|c| case_starts(c)) {
        let Some(flags) = flags_of(&case.flags) else {
            continue;
        };
        let Some(rx1) = rx1_names(case, flags) else {
            continue;
        };
        let scan = group_names(&case.pattern, flags);
        if rx1[..] != scan[..] {
            problems.push(format!(
                "/{}/{}: rx1 {rx1:?}, scan {:?}",
                escape(&case.pattern),
                case.flags,
                &scan[..]
            ));
        }
        compared += 1;
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    compared
}

// ---- the corpus tests -------------------------------------------------------------------------

#[test]
fn node_pairs_rx1() {
    let mut problems = Vec::new();
    let mut cases = 0;
    let mut scratch = Rx1Scratch::default();
    for f in fields(NODE_PAIRS, 5) {
        cases += 1;
        let (pattern, input) = (unescape(f[0]), unescape(f[3]));
        let flags = flags_of(f[1]).expect("the golden has valid flag letters");
        let got = match Rx1::compile(&pattern, flags) {
            Err(_) => "error".to_owned(),
            Ok(p) => {
                let start = if flags.contains(Flags::GLOBAL) || flags.contains(Flags::STICKY) {
                    f[2].parse().unwrap()
                } else {
                    0
                };
                run_one::<Rx1>(&p, &input, start, is_latin1(&input), &mut scratch)
            }
        };
        if got != f[4] {
            problems.push(format!("{}\n    rx1: {got}", f.join("\t")));
        }
    }
    assert_eq!(cases, 535, "the golden has 535 cases");
    assert!(
        problems.is_empty(),
        "{} of {cases} cases differ from node:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

#[test]
fn differential_fixtures() {
    let cases = fixture_cases();
    let (n, compared, used) = super::on_big_stack(move || check_differential(&cases));
    println!("RX0 vs RX1: {n} fixture cases, {compared} execs compared, {used} known rows");
    assert!(n >= 600, "the fixtures give {n} cases");
    assert!(compared > 20_000, "{compared} execs compared");
}

#[test]
fn names_equal_the_scan() {
    let cases = fixture_cases();
    let compared = super::on_big_stack(move || check_names(&cases));
    assert!(compared > 400, "{compared} cases compared");
}

// The test262 pairs and the mjsunit pairs (the corpus helpers of ep9_rx1's own corpus tests).
#[path = "../../../ep9_rx1/tests/corpus/mod.rs"]
mod corpus;

// RX1 step 5 PR 3 added the mjsunit pairs to `differential_test262`, a time limit per case and
// the count of execs not compared. That code is at the end of this file (`corpus_cases`,
// `guarded_differential`), so the lines from here to `deep_patterns` keep their count: a row of
// docs/adr/H27 cites that function by its line number.

/// The differential and the names over the test262 pairs and the mjsunit pairs (needs
/// `third_party/test262` and `third_party/v8-mjsunit`; release, in CI's job `rx1`). The cases
/// run on a worker thread; a case that runs past [`CASE_LIMIT`] fails the test. Run:
/// `bash scripts/sync-test262.sh` and `bash scripts/sync-v8-mjsunit.sh`, then
/// `cargo test --locked --release -p ep9_vm --features rx1 --lib differential_test262 --
/// --ignored --nocapture`.
#[test]
#[ignore = "needs third_party/test262 and third_party/v8-mjsunit (scripts/sync-*.sh)"]
fn differential_test262() {
    let (cases, test262, mjsunit) = corpus_cases();
    let n = cases.len();
    // The differential, then the names of RX1's parse against the scan, on one worker.
    let ((compared, used, names, skipped), longest, slowest) = guarded_differential(cases);
    println!(
        "RX0 vs RX1: {n} cases ({test262} test262 pairs, {mjsunit} mjsunit pairs), {compared} \
         execs compared, {skipped}, {used} known rows, {names} name lists, longest case about \
         {} ms ({slowest}; limit {} s)",
        longest.as_millis(),
        CASE_LIMIT.as_secs()
    );
    // Both lists count a pair once; a pair of both is one case. A cap that stops most execs fails.
    assert!(test262 > 5_000, "{test262} test262 pairs");
    assert!(mjsunit > 1_000, "{mjsunit} mjsunit pairs");
    assert!(compared > 1_000_000, "{compared} execs compared");
}

// ---- the edge items ---------------------------------------------------------------------------

/// The edge items at the trait: (pattern, flags, subject, start, node v24.22.2's result of
/// `exec` with `lastIndex` = start). A search from `start` without `g` or `y` is node's `exec`
/// with `g` added (the same search; RegExpBuiltinExec reads `lastIndex` only with `g` or `y`).
const EDGE: &[(&str, &str, &str, usize, &str)] = &[
    // E1 lastIndex: a start past the length is no match; a start at the length runs.
    ("a", "g", "aa", 3, "null"),
    ("a", "g", "aa", 2, "null"),
    ("(?:)", "g", "aa", 2, "match 2-2"),
    ("$", "g", "aa", 2, "match 2-2"),
    ("a|", "y", "a", 1, "match 1-1"),
    // E2 sticky: only at the start.
    ("a", "y", "ba", 1, "match 1-2"),
    ("a", "y", "ab", 1, "null"),
    ("(?:)", "y", "ab", 2, "match 2-2"),
    ("b", "y", "abc", 0, "null"),
    // E3 empty matches (the builtins advance lastIndex; the engine gives the empty match).
    ("a*?", "g", "aaa", 1, "match 1-1"),
    ("a*", "g", "baa", 0, "match 0-0"),
    // E4 Unicode: a start inside a surrogate pair is the pair, with and without g or y.
    (".", "u", "\u{1F600}x", 1, "match 0-2"),
    (".", "gu", "\u{1F600}x", 1, "match 0-2"),
    (".", "yu", "\u{1F600}x", 1, "match 0-2"),
    (".", "g", "\u{1F600}x", 1, "match 1-2"),
    ("\\udc00", "gu", "\u{1F600}", 1, "null"),
    ("\\ude00", "g", "\u{1F600}", 1, "match 1-2"),
    ("x", "yv", "\u{1F600}x", 1, "null"),
    // E5 split's searcher (no y) at a q inside a pair.
    ("(?:)", "u", "\u{1F600}x", 1, "match 0-0"),
    ("x", "u", "\u{1F600}x", 1, "match 2-3"),
    // E6 v: a set difference.
    ("[\\p{L}--[a-z]]", "v", "abcD", 0, "match 3-4"),
    // E7 duplicate names in two alternatives.
    ("(?<a>x)|(?<a>y)", "", "y", 0, "match 0-1 - 0-1"),
    ("(?<a>x)|(?<a>y)", "", "x", 0, "match 0-1 0-1 -"),
    // E8 spans in code units with a pair and an unmatched group (the indices of `d`).
    ("(?<a>.)(b)?", "du", "\u{1F600}c", 0, "match 0-2 0-2 -"),
];

#[test]
fn edge_items() {
    let mut problems = Vec::new();
    let (mut s0, mut s1) = (Rx0Scratch::default(), Rx1Scratch::default());
    for &(p, f, s, start, want) in EDGE {
        let (p16, s16) = (units(p), units(s));
        let flags = flags_of(f).expect("flags");
        let p0 = Rx0::compile(&p16, flags).expect("rx0 compiles");
        let p1 = Rx1::compile(&p16, flags).expect("rx1 compiles");
        for latin1 in [false, true] {
            if latin1 && !is_latin1(&s16) {
                continue;
            }
            let a = run_one::<Rx0>(&p0, &s16, start, latin1, &mut s0);
            let b = run_one::<Rx1>(&p1, &s16, start, latin1, &mut s1);
            if a != want || b != want {
                problems.push(format!(
                    "/{p}/{f} on {} from {start} (latin1 {latin1}): node {want}, rx0 {a}, rx1 {b}",
                    escape(&s16)
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

// ---- the VM errors ----------------------------------------------------------------------------

/// Runs `f` with a builtin-ABI context of a fresh isolate on this thread, then collects and
/// verifies the heap.
fn with_cx<R>(f: impl FnOnce(&mut Cx<'_>, &Runtime) -> R) -> R {
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let out = {
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        f(&mut cx, &iso.rt)
    };
    iso.collect_garbage();
    iso.verify_heap().unwrap();
    out
}

/// Takes the pending exception: "Name: message".
fn take_error(cx: &mut Cx<'_>, rt: &Runtime) -> String {
    let e: Local<'_> = Local::from_bits(rt.take_pending());
    let e = e.as_object().expect("an Error object");
    let name = cx.get(e, "name").unwrap();
    let msg = cx.get(e, "message").unwrap();
    format!(
        "{}: {}",
        cx.to_rust_string(name).unwrap(),
        cx.to_rust_string(msg).unwrap()
    )
}

/// `new RegExp(p, f)` (prototype: a new ordinary object), or the error text.
pub(super) fn create<'s>(
    cx: &mut Cx<'s>,
    rt: &Runtime,
    p: &str,
    f: &str,
) -> Result<Local<'s, JsObject>, String> {
    let proto = cx.new_object();
    let (p, f) = (cx.new_string(p).unwrap(), cx.new_string(f).unwrap());
    cx.regexp_create(proto, p, f)
        .map_err(|_| take_error(cx, rt))
}

/// One exec of `r` on `s` from 0: the whole match, "null", or the error text.
pub(super) fn exec_text<'s>(
    cx: &mut Cx<'s>,
    rt: &Runtime,
    r: Local<'s, JsObject>,
    s: &[u16],
) -> String {
    let s = cx.new_string_utf16(s).unwrap();
    match cx.regexp_exec(r, s, 0) {
        Ok(Some(m)) => whole(&m),
        Ok(None) => "null".into(),
        Err(_) => take_error(cx, rt),
    }
}

fn whole(m: &MatchRecord) -> String {
    let (s, e) = m.get(0).expect("the whole match");
    format!("{s}-{e}")
}

#[test]
fn stack_overflow_is_a_range_error() {
    // `/(a)*b/` pushes 4 backtrack entries per loop turn (the ep9_rx1 test
    // `pushes_per_loop_turn`), so 6,000,000 turns ask for 24,000,000 entries: past the cap of
    // 16,777,216. node v24.22.2 prints the same line for this exec.
    assert_eq!(ep9_rx1::interpreter::MAX_ENTRIES, 16_777_216);
    let out = super::on_big_stack(|| {
        with_cx(|cx, rt| {
            let r = create(cx, rt, "(a)*b", "").unwrap();
            let s = vec![u16::from(b'a'); 6_000_000];
            let first = exec_text(cx, rt, r, &s);
            // The scratch drops the large stack; the next exec runs as usual.
            let next = exec_text(cx, rt, r, &units("aab"));
            (first, next)
        })
    });
    assert_eq!(
        out,
        (
            "RangeError: Maximum call stack size exceeded".to_owned(),
            "0-3".to_owned()
        )
    );
}

#[test]
fn uv_flags_text() {
    let e = Rx1::compile(&units("a"), flags_of("uv").unwrap()).unwrap_err();
    assert_eq!(
        e.message,
        "Invalid flags supplied to RegExp constructor 'uv'"
    );
    let e = with_cx(|cx, rt| create(cx, rt, "a", "uv").map(|_| ()));
    assert_eq!(
        e,
        Err("SyntaxError: Invalid flags supplied to RegExp constructor 'uv'".to_owned())
    );
}

#[test]
fn compile_error_text() {
    let e = Rx1::compile(&units("("), flags_of("g").unwrap()).unwrap_err();
    assert_eq!(
        e.message,
        "Invalid regular expression: /(/g: Unterminated group"
    );
    let e = with_cx(|cx, rt| create(cx, rt, "a**", "u").map(|_| ()));
    assert_eq!(
        e,
        Err("SyntaxError: Invalid regular expression: /a**/u: Nothing to repeat".to_owned())
    );
}

#[test]
fn too_large_text() {
    // 40,000 characters in one text: the pattern compiles (`new RegExp` takes it), but the
    // code of each subject form needs a position offset past the bytecode's 32,767 (V8
    // `RegExpTooBig`): node v24.22.2 throws this SyntaxError at each exec.
    let p = "a".repeat(40_000);
    let want =
        format!("SyntaxError: Invalid regular expression: /{p}/: Regular expression too large");
    let out = with_cx(|cx, rt| {
        let r = create(cx, rt, &p, "").expect("compiles");
        [
            exec_text(cx, rt, r, &units("b")),
            exec_text(cx, rt, r, &units("b")),
            exec_text(cx, rt, r, &units("\u{4e2d}")),
        ]
    });
    assert_eq!(out, [want.clone(), want.clone(), want]);
    // A long text of more than a few different characters needs no code, as V8's atoms.
    let p = "abc".repeat(40_000);
    let out = with_cx(|cx, rt| {
        let r = create(cx, rt, &p, "").expect("compiles");
        let s = units(&format!("x{p}"));
        let sticky = create(cx, rt, &p, "y").expect("compiles");
        let y = exec_text(cx, rt, sticky, &units("b"));
        [
            exec_text(cx, rt, r, &units("b")),
            exec_text(cx, rt, r, &s),
            y,
        ]
    });
    let y =
        format!("SyntaxError: Invalid regular expression: /{p}/y: Regular expression too large");
    assert_eq!(out, ["null".to_owned(), "1-120001".to_owned(), y]);
    // 30,000 fit.
    let out = with_cx(|cx, rt| {
        let r = create(cx, rt, &"a".repeat(30_000), "").expect("compiles");
        exec_text(cx, rt, r, &units("b"))
    });
    assert_eq!(out, "null");
}

// ---- the native stack -------------------------------------------------------------------------

/// Calls `f` from a frame whose stack pointer is at most `below` (frames of about 4 KiB each
/// until then).
#[inline(never)]
fn at_stack_below<R>(below: usize, f: &mut dyn FnMut() -> R) -> R {
    let mut pad = [0u8; 4096];
    black_box(&mut pad);
    let r = if ep9_platform::stack_pointer() > below {
        at_stack_below(below, f)
    } else {
        f()
    };
    black_box(&mut pad);
    r
}

/// One exec of `r` on the string `s` from 0: the whole match, `None`, or the error text.
fn exec_on<'s>(
    cx: &mut Cx<'s>,
    rt: &Runtime,
    r: Local<'s, JsObject>,
    s: Local<'s, JsString>,
) -> Result<Option<String>, String> {
    cx.regexp_exec(r, s, 0)
        .map(|m| m.map(|m| whole(&m)))
        .map_err(|_| take_error(cx, rt))
}

#[test]
fn native_stack_check() {
    let out = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(|| {
            let mut iso = isolate(config(Dispatch::DEFAULT, false));
            let limit = iso.rt.native_limit;
            let out = {
                let iso: &mut Isolate = &mut iso;
                let rt: &Runtime = &iso.rt;
                let mut cx = Cx::new(&mut iso.cx);
                let cx = &mut cx;
                let r = create(cx, rt, "b+", "").unwrap();
                // Compiled, never run: it has no code yet.
                let fresh = create(cx, rt, "c+", "").unwrap();
                let s = cx.new_string("abbc").unwrap();
                let wide = cx.new_string("abb\u{4e2d}").unwrap();
                // Makes the Latin-1 code of `r`.
                let top = exec_on(cx, rt, r, s);
                // Below the line of the check, but far above the limit itself (the error
                // needs some stack).
                let deep = at_stack_below(limit + RX1_NATIVE_NEED - (8 << 10), &mut || {
                    let sp = ep9_platform::stack_pointer();
                    assert!(sp > limit + (64 << 10), "room for the error");
                    (
                        // A compile.
                        create(cx, rt, "d+", "").map(|_| ()),
                        // The code of this form is made: a flat loop, it runs (RX0 and V8 too).
                        exec_on(cx, rt, r, s),
                        // The UTF-16 code of `r` is not made yet.
                        exec_on(cx, rt, r, wide),
                        // No code of `fresh` is made yet.
                        exec_on(cx, rt, fresh, s),
                    )
                });
                let again = (exec_on(cx, rt, r, wide), exec_on(cx, rt, fresh, s));
                (top, deep, again)
            };
            iso.collect_garbage();
            iso.verify_heap().unwrap();
            out
        })
        .unwrap()
        .join()
        .unwrap();
    let range = "RangeError: Maximum call stack size exceeded".to_owned();
    let at = |m: &str| Ok(Some(m.to_owned()));
    assert_eq!(
        out,
        (
            at("1-3"),
            (
                Err(range.clone()),
                at("1-3"),
                Err(range.clone()),
                Err(range)
            ),
            (at("1-3"), at("3-4"))
        )
    );
}

/// Paints `bytes` of stack below the caller, runs `f`, and gives the deepest stack use of `f`
/// in bytes (the method of `ep9_frontend` `probe.rs` `measure_or_full`: the stack is touched
/// from the top down, 8 bytes at a time, for the guard page of Windows). Panics if `f` used
/// the whole painted region.
#[inline(never)]
fn stack_use(bytes: usize, f: &mut dyn FnMut()) -> usize {
    const PATTERN: u64 = 0x5A5A_C3C3_A5A5_3C3C;
    const GAP: usize = 16 << 10;
    let anchor = 0u8;
    let sp = black_box(&raw const anchor) as usize;
    let low = (sp - bytes) & !7;
    let high = (sp - GAP) & !7;
    let mut addr = sp & !7;
    while addr > low {
        addr -= 8;
        if addr >= high {
            // SAFETY: `[high, sp)` (the gap) lies in this thread's stack just below the anchor;
            // a volatile read changes nothing.
            unsafe { core::ptr::read_volatile(addr as *const u64) };
        } else {
            // SAFETY: `[low, high)` lies in this thread's stack (the probe thread's stack is
            // larger than `bytes`), below the stack pointer minus the 16 KiB gap, so no live
            // frame and no red zone uses it.
            unsafe { core::ptr::write_volatile(addr as *mut u64, PATTERN) };
        }
    }
    f();
    let mut addr = low;
    // SAFETY: as above: reads of this thread's own stack below every live frame.
    while addr < high && unsafe { core::ptr::read_volatile(addr as *const u64) } == PATTERN {
        addr += 8;
    }
    assert!(addr != low, "the painted region ({bytes} B) is too small");
    sp - addr
}

/// The deep patterns of the probe: groups, lookarounds, quantifiers and `v` classes nested to
/// the parser's cap (`ep9_rx1::MAX_NESTING` - 1 levels parse; the ep9_rx1 test
/// `nesting_cap_body`), and long sequences and alternations for the code generator's
/// recursion (at most 100 levels) and its successors. The cap counts groups only, so
/// `alt-stars` and `alt-captures` put 4 tree nodes on each counted level (quantifier, group,
/// disjunction, alternative), as does `alt3-captures`: the deepest tree the cap allows.
fn deep_patterns() -> Vec<(&'static str, String)> {
    let n = ep9_rx1::MAX_NESTING - 1;
    let nest = |open: &str, mid: &str, close: &str, k: usize| {
        format!("{}{mid}{}", open.repeat(k), close.repeat(k))
    };
    vec![
        ("groups", nest("(", "a", ")", n)),
        ("non-capturing", nest("(?:", "a", ")", n)),
        ("alternation", nest("(?:a|", "b", ")", n)),
        ("stars", nest("(?:", "a", ")*", n)),
        ("lazy", nest("(?:a", "b", ")+?", n)),
        ("alt-stars", nest("(?:a|b", "c", ")*", n)),
        ("alt-captures", nest("(a|b", "c", ")*", n)),
        // More than 2 alternatives: the compiler rewrites the list first.
        ("alt3-captures", nest("(a|xy|xz|b", "c", ")*", n)),
        ("lookahead", nest("(?=", "a", ")", n)),
        ("lookbehind", nest("(?<=", "a", ")", n)),
        ("negative", nest("(?!", "a", ")", n)),
        ("modifiers", nest("(?i:a", "b", ")", n)),
        ("named", {
            let mut p = String::new();
            for i in 0..n {
                let _ = write!(p, "(?<n{i}>a");
            }
            p.push_str(&")".repeat(n));
            for i in 0..n {
                let _ = write!(p, "\\k<n{i}>");
            }
            p
        }),
        ("classes", nest("[", "a", "]", n)),
        ("groups-classes", nest("(?:", "[[a]--[b]]", ")", n - 2)),
        (
            "class-ops",
            format!("[[\\p{{L}}]{}]", "--[aeiou]".repeat(200)),
        ),
        ("choices", "(?:a|b)".repeat(2000)),
        ("captures", "(a|b|c|d)*".repeat(500)),
        // Not `a?` x n then `a` x n: the code build of that shape takes a time exponential in
        // n (RX1 and V8 alike), before any poll; see `rx1_build_time_of_optional_chains`.
        ("optional", "a?".repeat(2000)),
        ("assertions", "\\b(?:x|y)\\B".repeat(500)),
        ("lazy-seq", "(?:a+?b*)".repeat(1000)),
        ("backrefs", "(a)\\1".repeat(1000)),
        ("big-alt", {
            let alts: Vec<String> = (0..5000).map(|i| format!("x{i}")).collect();
            alts.join("|")
        }),
        ("loops", nest("(?:(?:a|b)*c", "d", ")*", 128)),
        // 50 copies, not 200, so a debug case stays far below the time limit: a property class
        // with `u` or `v` makes large code for the UTF-16 form. `choices` and `captures` have
        // the long sequences.
        ("properties", "[\\p{L}\\p{N}](?:\\p{Lu}|\\P{Ll})".repeat(50)),
        ("counted", "(?:ab){2,1000}(?:c{0,5}d){3}".repeat(50)),
    ]
}

/// The time limit of one probe case (a pattern with a flag set). A case that runs longer
/// fails the probe: neither a compile nor a code build polls, so only this limit ends one.
const PROBE_CASE_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// One message of the probe's worker thread.
enum ProbeEvent {
    /// A case starts (its name).
    Start(String),
    /// A case ended: its name, the stack it used in bytes, its `RX1-NEED` line.
    Done(String, usize, String),
}

/// The bytes that `RX1_NATIVE_NEED` must hold for the probe: the value itself in release. In
/// debug, also the 512 KiB that `isolate::margin_for` keeps below `native_limit` on a debug
/// thread of 1 MiB or more (a debug-only limit: see the doc of `RX1_NATIVE_NEED`), less 64 KiB
/// to spare: the frames of one host are up to 3% larger than those of another, so a larger
/// frame in the recursion of the compiler fails here before it fails on one host only.
fn probe_budget() -> usize {
    if cfg!(debug_assertions) {
        RX1_NATIVE_NEED + crate::isolate::margin_for(1 << 20, true) - (64 << 10)
    } else {
        RX1_NATIVE_NEED
    }
}

/// The probe of `RX1_NATIVE_NEED`: the native stack of [`Rx1::compile`], the first exec of
/// each subject form (it makes the code), and the drop of the program, for each deep pattern
/// and flag set. Prints one line per pattern and flag set as it ends (`RX1-NEED`: the bytes,
/// the time, ok or the compile error), then checks the deepest against [`probe_budget`]. The
/// cases run on a worker thread; this thread fails the test when one case runs longer than
/// [`PROBE_CASE_LIMIT`], so a case that does not end fails the test and does not hang it.
#[test]
fn rx1_native_need_covers_the_deepest_patterns() {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let (tx, rx) = channel();
    let worker = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let mut scratch = Rx1Scratch::default();
            for (name, p) in deep_patterns() {
                let p16 = units(&p);
                for f in ["", "i", "u", "iu", "v", "iv", "gy"] {
                    let case = format!("{name} /{f}");
                    if tx.send(ProbeEvent::Start(case.clone())).is_err() {
                        return;
                    }
                    let flags = flags_of(f).unwrap();
                    let t = std::time::Instant::now();
                    let mut result = String::new();
                    let used = stack_use(32 << 20, &mut || match Rx1::compile(&p16, flags) {
                        Ok(program) => {
                            let mut caps = Vec::new();
                            for input in [Input::Latin1(b"ab"), Input::Utf16(&[0x61, 0x4e2d])] {
                                // The search is not measured (it has no native recursion): it
                                // stops at the 64th poll (64 x 1,024 backtracks).
                                let mut polls = 0u32;
                                let r = Rx1::exec(
                                    &program,
                                    input,
                                    0,
                                    &mut caps,
                                    &mut scratch,
                                    &mut || {
                                        polls += 1;
                                        polls > 64
                                    },
                                );
                                let _ = write!(result, "{r:?} ");
                            }
                            drop(black_box(program));
                        }
                        Err(e) => {
                            result =
                                format!("error {}", e.message.rsplit(": ").next().unwrap_or(""));
                        }
                    });
                    let line = format!(
                        "RX1-NEED {profile} {case}: {used} B, {} ms, {} units: {}",
                        t.elapsed().as_millis(),
                        p16.len(),
                        result.trim_end()
                    );
                    if tx.send(ProbeEvent::Done(case, used, line)).is_err() {
                        return;
                    }
                }
            }
        })
        .unwrap();
    let mut deepest = (0usize, String::new());
    let mut running = String::new();
    loop {
        match rx.recv_timeout(PROBE_CASE_LIMIT) {
            Ok(ProbeEvent::Start(case)) => running = case,
            Ok(ProbeEvent::Done(case, used, line)) => {
                println!("{line}");
                if used > deepest.0 {
                    deepest = (used, case);
                }
            }
            Err(RecvTimeoutError::Timeout) => panic!(
                "the probe case {running} ran for more than {} s",
                PROBE_CASE_LIMIT.as_secs()
            ),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    worker.join().unwrap();
    let budget = probe_budget();
    println!(
        "RX1-NEED {profile} deepest {} B ({}), RX1_NATIVE_NEED {RX1_NATIVE_NEED} B, budget {budget} B",
        deepest.0, deepest.1
    );
    assert!(
        deepest.0 < budget,
        "the deepest RX1 compile ({} B, {}) needs more than the budget ({budget} B; RX1_NATIVE_NEED {RX1_NATIVE_NEED} B)",
        deepest.0,
        deepest.1
    );
}

/// Not a check: the times that show where `a?` x k then `a` x k spends its time. For each k,
/// [`Rx1::compile`], the first exec on "ab" (it makes the one-byte code, then searches) and a
/// second exec (the search alone), in ms. The first exec grows about 4x for each k + 5 and the
/// second stays near 0 (node v26.15.0, whose first exec also makes the code: 4, 20 and 80 ms
/// at k = 20, 25 and 30). The code build polls nowhere, so a poll cannot end it. Stops when one
/// step takes more than 2 s. Run with `--ignored --nocapture`.
#[test]
#[ignore = "a timing print, not a check; run with --ignored --nocapture"]
fn rx1_build_time_of_optional_chains() {
    let mut scratch = Rx1Scratch::default();
    for k in (8..=30).step_by(2) {
        let p = units(&format!("{}{}", "a?".repeat(k), "a".repeat(k)));
        let t = std::time::Instant::now();
        let program = Rx1::compile(&p, Flags::empty()).unwrap();
        let compile = t.elapsed().as_millis();
        let mut caps = Vec::new();
        let mut polls = 0u32;
        let mut exec = |polls: &mut u32| {
            let t = std::time::Instant::now();
            let r = Rx1::exec(
                &program,
                Input::Latin1(b"ab"),
                0,
                &mut caps,
                &mut scratch,
                &mut || {
                    *polls += 1;
                    false
                },
            );
            (r, t.elapsed().as_millis())
        };
        let (first, first_ms) = exec(&mut polls);
        let polls_first = polls;
        let (second, second_ms) = exec(&mut polls);
        println!(
            "RX1-OPTIONAL k {k}: compile {compile} ms, first exec {first_ms} ms ({first:?}, {polls_first} polls), second exec {second_ms} ms ({second:?}, {} polls)",
            polls - polls_first
        );
        if compile + first_ms > 2000 {
            break;
        }
    }
}

#[test]
fn scratch_has_the_rx0_layout() {
    use core::mem::{align_of, size_of};
    println!(
        "Rx0Scratch {} B (align {}), Rx1Scratch {} B (align {})",
        size_of::<Rx0Scratch>(),
        align_of::<Rx0Scratch>(),
        size_of::<Rx1Scratch>(),
        align_of::<Rx1Scratch>()
    );
    assert_eq!(size_of::<Rx1Scratch>(), size_of::<Rx0Scratch>());
    assert_eq!(align_of::<Rx1Scratch>(), align_of::<Rx0Scratch>());
}

// ---- the guarded corpus run of `differential_test262` (RX1 step 5 PR 3) ----------------------

/// The classes of `rx1-known.txt` (its header says what each means). RX1 step 5 PR 3 added
/// `v8-pin` (a V8 change newer than node's V8, which the mjsunit pairs show) and moved the list
/// here from `known_rows`.
const KNOWN_CLASSES: [&str; 6] = [
    "prepass",
    "regress",
    "rx1-gap",
    "rx1-stack",
    "case",
    "v8-pin",
];

/// A case as (flags text, pattern), the key of [`CorpusCases::test262`].
type CaseKey = (String, Vec<u16>);

/// The cases of `differential_test262`, and the keys of those that are test262 pairs (the
/// others are pairs of the mjsunit files only).
struct CorpusCases {
    cases: Vec<Case>,
    test262: std::collections::BTreeSet<CaseKey>,
}

impl CorpusCases {
    fn len(&self) -> usize {
        self.cases.len()
    }
}

/// The test262 pairs and the mjsunit pairs as cases (no subjects of their own: the oracle
/// subjects only; a pair of both lists is one case), and the count of each list.
fn corpus_cases() -> (CorpusCases, usize, usize) {
    let (test262, _) = corpus::test262_pairs();
    let (mjsunit, _) = corpus::mjsunit_pairs();
    let counts = (test262.len(), mjsunit.len());
    let keys = test262
        .iter()
        .map(|p| (String::from_utf16_lossy(&p.flags), p.pattern.clone()))
        .collect();
    let all: std::collections::BTreeSet<corpus::Pair> =
        test262.into_iter().chain(mjsunit).collect();
    let cases = all
        .into_iter()
        .map(|p| Case {
            flags: String::from_utf16_lossy(&p.flags),
            pattern: p.pattern,
            subjects: Vec::new(),
        })
        .collect();
    let out = CorpusCases {
        cases,
        test262: keys,
    };
    (out, counts.0, counts.1)
}

/// The time limit of one case of `differential_test262`: its two compiles, the RX1 code builds
/// and every exec of the differential, then the names. Each exec stops at its poll cap
/// ([`poll_cap`]), but a code build polls nowhere, so only this limit ends one that does not
/// end. A case past it fails the test: the VM queue and a CI step have no limit per test.
///
/// On the VM (linux arm64, release) the longest case took about 23 s, so 120 s in release
/// (about 5x); debug is 20-30x slower, so 900 s there.
const CASE_LIMIT: std::time::Duration =
    std::time::Duration::from_secs(if cfg!(debug_assertions) { 900 } else { 120 });

/// The case that the guarded run is on: how many cases started, and the text of the last. And
/// the execs not compared ([`not_compared`]) by the corpus of their case.
#[derive(Default)]
struct CaseProgress {
    started: std::sync::atomic::AtomicUsize,
    label: std::sync::Mutex<String>,
    /// The keys of the test262 pairs ([`CorpusCases::test262`]).
    test262: std::collections::BTreeSet<CaseKey>,
    /// True while the case that runs is a test262 pair.
    on_test262: std::sync::atomic::AtomicBool,
    /// The execs not compared: of test262 pairs, of mjsunit-only pairs.
    not_compared: [std::sync::atomic::AtomicUsize; 2],
}

/// The execs of a guarded run that [`differ`] did not compare, because RX0 or RX1 stopped at
/// the poll cap: of test262 pairs, of mjsunit-only pairs.
struct NotCompared([usize; 2]);

impl std::fmt::Display for NotCompared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [t, m] = self.0;
        write!(
            f,
            "{} not compared (at the poll cap: {t} of test262 pairs, {m} of mjsunit-only pairs)",
            t + m
        )
    }
}

/// Counts an exec that [`differ`] does not compare (`yes`: RX0 or RX1 stopped at the poll cap)
/// for the corpus of the case that runs, on the worker thread of [`guarded_differential`] only.
/// Returns `yes`.
fn not_compared(yes: bool) -> bool {
    use std::sync::atomic::Ordering::SeqCst;
    if yes {
        PROGRESS.with_borrow(|p| {
            if let Some(p) = p {
                let corpus = usize::from(!p.on_test262.load(SeqCst));
                p.not_compared[corpus].fetch_add(1, SeqCst);
            }
        });
    }
    yes
}

thread_local! {
    /// The progress of [`guarded_differential`] on its worker thread (none on other threads).
    static PROGRESS: std::cell::RefCell<Option<std::sync::Arc<CaseProgress>>> =
        const { std::cell::RefCell::new(None) };
}

/// The polls one exec of a mjsunit-only pair may take on the worker thread of
/// [`guarded_differential`]: 200 (about 200,000 steps). The corpus subjects are short, so an
/// exec that needs more is a catastrophic backtrack: the mjsunit files have many on purpose
/// (regexp-capture-3.js "NoHang"), and at [`POLL_CAP`] one such case,
/// `/(((.*)*)*x)[^\x00-\xff]/`, took more than 30 s in release. The test262 pairs keep
/// [`POLL_CAP`]: at 200, 2 of their execs stopped at the cap (1,577 of the mjsunit-only pairs;
/// VM, linux arm64, release), so the higher cap costs them almost nothing. An `Interrupted`
/// exec is not compared either way; [`not_compared`] counts it.
const CORPUS_POLL_CAP: u32 = 200;

/// The poll cap of an exec of [`run_one`] on this thread: on the worker of
/// [`guarded_differential`], [`POLL_CAP`] while a test262 pair runs and [`CORPUS_POLL_CAP`]
/// otherwise; on any other thread, [`POLL_CAP`].
fn poll_cap() -> u32 {
    PROGRESS.with_borrow(|p| match p {
        Some(p) if !p.on_test262.load(std::sync::atomic::Ordering::SeqCst) => CORPUS_POLL_CAP,
        _ => POLL_CAP,
    })
}

/// Notes that `case` starts, on the worker thread of [`guarded_differential`] only (the loops
/// of [`check_differential`] and [`check_names`] call it for each case).
fn case_starts(case: &Case) {
    PROGRESS.with_borrow(|p| {
        if let Some(p) = p {
            *p.label.lock().expect("the label") =
                format!("/{}/{}", escape(&case.pattern), case.flags);
            let key = (case.flags.clone(), case.pattern.clone());
            p.on_test262.store(
                p.test262.contains(&key),
                std::sync::atomic::Ordering::SeqCst,
            );
            p.started.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });
}

/// [`check_differential`] then [`check_names`] on `cases`, on a worker thread with a big stack.
/// This thread fails the test when one case runs longer than [`CASE_LIMIT`] (the worker is left
/// behind). Returns (execs compared, known rows used, name lists compared, execs not compared),
/// and about the longest case time and that case (read every 200 ms).
fn guarded_differential(
    cases: CorpusCases,
) -> (
    (usize, usize, usize, NotCompared),
    std::time::Duration,
    String,
) {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::{Duration, Instant};
    let CorpusCases { cases, test262 } = cases;
    let progress = Arc::new(CaseProgress {
        test262,
        ..CaseProgress::default()
    });
    let total = 2 * cases.len();
    let (tx, rx) = channel();
    let p = Arc::clone(&progress);
    let worker = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || {
            PROGRESS.set(Some(Arc::clone(&p)));
            let (_, compared, used) = check_differential(&cases);
            let names = check_names(&cases);
            let skipped = p.not_compared.each_ref().map(|n| n.load(Ordering::SeqCst));
            let _ = tx.send((compared, used, names, NotCompared(skipped)));
        })
        .expect("spawn");
    let label = || progress.label.lock().map(|l| l.clone()).unwrap_or_default();
    let (mut seen, mut since, mut longest) = (0usize, Instant::now(), Duration::ZERO);
    let (start, mut shown) = (Instant::now(), 0u64);
    // The case that ran at the last read, and the longest case so far.
    let (mut running, mut slowest) = (String::new(), String::new());
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(counts) => {
                worker.join().expect("the worker");
                if since.elapsed() > longest {
                    (longest, slowest) = (since.elapsed(), label());
                }
                return (counts, longest, slowest);
            }
            Err(RecvTimeoutError::Disconnected) => match worker.join() {
                // A check failed: its panic, with the list of problems.
                Err(panic) => std::panic::resume_unwind(panic),
                Ok(()) => unreachable!("the worker ended without its counts"),
            },
            Err(RecvTimeoutError::Timeout) => {}
        }
        let now = progress.started.load(Ordering::SeqCst);
        // A progress line each minute (a CI log shows where a slow run is).
        if start.elapsed().as_secs() / 60 > shown {
            shown = start.elapsed().as_secs() / 60;
            println!("RX0 vs RX1: case {now} of {total} after {shown} min");
        }
        if now != seen {
            if since.elapsed() > longest {
                (longest, slowest) = (since.elapsed(), running.clone());
            }
            (seen, since) = (now, Instant::now());
        } else if since.elapsed() > CASE_LIMIT {
            panic!(
                "case {seen} ({}) ran for more than {} s (the differential and the names count \
                 the cases twice)",
                label(),
                CASE_LIMIT.as_secs()
            );
        }
        running = label();
    }
}

/// The bookkeeping of the guarded corpus run, with no checkout: off its worker thread the poll
/// cap is [`POLL_CAP`] and [`not_compared`] counts nothing; on it the cap is [`POLL_CAP`] while
/// a test262 pair runs and [`CORPUS_POLL_CAP`] while a mjsunit-only pair runs, and each exec not
/// compared counts for the corpus of the case that runs. `differential_test262` prints both
/// counts and fails when the execs compared fall under its floor.
#[test]
fn guarded_run_counts_the_execs_not_compared() {
    use std::sync::Arc;
    use std::sync::atomic::Ordering::SeqCst;
    assert_eq!(poll_cap(), POLL_CAP);
    assert!(not_compared(true));
    let test262 = Case {
        flags: "g".into(),
        pattern: units("a+"),
        subjects: Vec::new(),
    };
    let mjsunit = Case {
        flags: String::new(),
        pattern: units("(((.*)*)*x)"),
        subjects: Vec::new(),
    };
    let progress = Arc::new(CaseProgress {
        test262: [(test262.flags.clone(), test262.pattern.clone())].into(),
        ..CaseProgress::default()
    });
    let p = Arc::clone(&progress);
    std::thread::spawn(move || {
        PROGRESS.set(Some(p));
        assert_eq!(poll_cap(), CORPUS_POLL_CAP);
        case_starts(&test262);
        assert_eq!(poll_cap(), POLL_CAP);
        assert!(!not_compared(false));
        assert!(not_compared(true));
        case_starts(&mjsunit);
        assert_eq!(poll_cap(), CORPUS_POLL_CAP);
        assert!(not_compared(true));
        assert!(not_compared(true));
        case_starts(&test262);
        assert_eq!(poll_cap(), POLL_CAP);
        assert!(!not_compared(false));
    })
    .join()
    .expect("the worker");
    let counts = progress.not_compared.each_ref().map(|n| n.load(SeqCst));
    assert_eq!(counts, [1, 2]);
    assert_eq!(progress.started.load(SeqCst), 3);
    assert_eq!(
        NotCompared(counts).to_string(),
        "3 not compared (at the poll cap: 1 of test262 pairs, 2 of mjsunit-only pairs)"
    );
}

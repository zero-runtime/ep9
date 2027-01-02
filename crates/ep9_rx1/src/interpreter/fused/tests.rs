//! The fused form against the interpreter on the steps that it is made of.
//!
//! The larger comparisons are in `tests_interpreter.rs`: each run there that asks for the groups runs
//! both forms. The tail calls exist only in release builds: `ep9_rx2` tests them.

use super::run::{Kind, List, Step, Way};
use super::*;
use crate::compiler::FrequencyCollator;
use crate::interpreter::decode::{self, decode};
use crate::interpreter::{BacktrackStack, KEEP_BYTES, POLL_INTERVAL, SCAN_POLL_UNITS, run_ops};
use crate::interpreter::{native, skip};
use crate::memory::kept;
use crate::tests_compiler::flags;
use crate::{AssembleOptions, CompileOptions, Regex, Scratch, compile, parse};
use std::collections::BTreeSet;

fn ops_of(pattern: &str, f: &str, one_byte: bool) -> Ops {
    let units: Vec<u16> = pattern.encode_utf16().collect();
    let parsed = parse(&units, flags(f), kept()).expect("parses");
    let options = CompileOptions::for_source(one_byte, units.len());
    let program = compile(&parsed, flags(f), options, kept()).expect("compiles");
    let options = AssembleOptions {
        peephole: true,
        position_from_end: program.position_from_end(),
    };
    let code = program.assemble(&FrequencyCollator::default(), options);
    decode(&code.expect("assembles"), kept())
}

type End = (Outcome, Vec<i32>);

fn old(ops: &Ops, subject: Subject<'_>, start: usize, limits: Limits) -> End {
    let (mut registers, mut stack) = (Vec::new(), BacktrackStack::new());
    let (r, never) = (&mut registers, &mut || false);
    let end = match subject {
        Subject::Latin1(s) => run_ops(ops, s, start, r, &mut stack, limits, never),
        Subject::Utf16(s) => run_ops(ops, s, start, r, &mut stack, limits, never),
    };
    (end, registers)
}

fn new(hot: &Hot, ops: &Ops, subject: Subject<'_>, start: usize, limits: Limits) -> End {
    let (mut registers, mut stack) = (Vec::new(), Vec::new());
    let (r, never) = (&mut registers, &mut || false);
    let end = hot.run(ops, subject, start, r, &mut stack, limits, never);
    (end, registers)
}

/// The registers count only after a match.
fn same(a: &End, b: &End) -> bool {
    a.0 == b.0 && (a.0 != Outcome::Match || a.1 == b.1)
}

/// The polls of a run of the fused form that is stopped at the poll `stop`.
fn polls(ops: &Ops, subject: Subject<'_>, stop: usize) -> (Outcome, usize) {
    let hot = Hot::of(ops).expect("a fused form");
    let mut calls = 0;
    let end = hot.run(
        ops,
        subject,
        0,
        &mut Vec::new(),
        &mut Vec::new(),
        Limits::default(),
        &mut || {
            calls += 1;
            calls == stop
        },
    );
    (end, calls)
}

/// Each test of a unit, with operands at the edges of the ranges that the code looks at.
fn tests() -> Vec<Op> {
    use StandardCharacterSet as S;
    let mut out = Vec::new();
    for c in [0, 0x30, 0x61, 0x7f, 0x80, 0xff, 0x100, 0x2028, 0xffff] {
        out.extend([Op::Is(c), Op::IsNot(c)]);
        out.extend([Op::Greater(c as u16), Op::Less(c as u16)]);
        for mask in [0xffff_ffff, 0xffff, 0xffdf, 0xdf, 0xff, 0xff00, 0xfff0, 1] {
            let chars = c & mask;
            out.push(Op::IsAfterAnd { chars, mask });
            out.push(Op::IsNotAfterAnd { chars, mask });
            out.push(Op::IsNotAfterMinusAnd {
                c: chars as u16,
                minus: 0x20,
                mask: mask as u16,
            });
        }
        for last in [c, c + 1, 0xfe, 0xff, 0x100, 0x3000, 0xffff] {
            let (from, last) = (c as u16, last.min(0xffff) as u16);
            if from <= last {
                out.push(Op::InRange { from, last });
                out.push(Op::NotInRange { from, last });
            }
        }
    }
    out.extend(
        [
            S::Whitespace,
            S::Word,
            S::NotWord,
            S::Digit,
            S::NotDigit,
            S::LineTerminator,
            S::NotLineTerminator,
            S::Everything,
        ]
        .map(Op::NotInClass),
    );
    out.push(Op::InTable(0));
    out
}

fn step(op: Op, to: u32) -> decode::Step {
    decode::Step { op, to }
}

/// A program that matches if `test` jumps for the unit at the start.
fn one_test(test: Op, one_byte: bool) -> Ops {
    Ops {
        steps: vec![
            step(Op::Load1(0), 2),
            step(test, 3),
            step(Op::Fail, 0),
            step(Op::Succeed, 0),
        ],
        tables: vec![(0x0123_4567_89ab_cdef, 0xfedc_ba98_0f1e_2d3c)],
        one_byte,
        ..Ops::default()
    }
}

fn units_to_try() -> Vec<u16> {
    let special = [
        0x17f, 0x1680, 0x212a, 0x2027, 0x2028, 0x2029, 0x202f, 0x3000, 0xd800, 0xdc00, 0xfeff,
        0xfffe, 0xffff,
    ];
    (0..0x320).chain(special).collect()
}

/// What the sets and the ranges say is what the interpreter does, for each test and unit.
#[test]
fn the_tests_say_the_same() {
    for op in tests() {
        for one_byte in [true, false] {
            // Two-byte code has no step for it.
            if !one_byte && op == Op::NotInClass(StandardCharacterSet::Whitespace) {
                continue;
            }
            let ops = one_test(op, one_byte);
            let hot = Hot::of(&ops);
            for c in units_to_try() {
                let subject = [c];
                let latin1 = [c as u8];
                if one_byte && c > 0xff {
                    continue;
                }
                let subject = if one_byte {
                    Subject::Latin1(&latin1)
                } else {
                    Subject::Utf16(&subject)
                };
                let expected = old(&ops, subject, 0, Limits::default());
                let jumped = expected.0 == Outcome::Match;
                let at = usize::from(c);
                if at < 256 {
                    let set = jumps(&ops, op).expect("a test");
                    assert_eq!(set[at / 64] >> (at % 64) & 1 != 0, jumped, "{op:?} {c:#x}");
                } else if let Some(above) = jumps_above(op) {
                    assert_eq!(above, jumped, "{op:?} {c:#x}");
                }
                if let Some(test) = test_of(op) {
                    assert_eq!(test.passes(c.into()), jumped, "{op:?} {c:#x}");
                }
                if let Some(hot) = &hot {
                    let got = new(hot, &ops, subject, 0, Limits::default());
                    assert_eq!(got.0, expected.0, "{op:?} {c:#x} one-byte {one_byte}");
                }
            }
        }
    }
}

/// The same for the units that end a scan.
#[test]
fn the_scans_say_the_same() {
    let mut table = [0; 16];
    table[4] = 0x82;
    table[13] = 0x11;
    let mut wide = Box::new([0; crate::bytecode::BIT_TABLE_BYTES]);
    wide[..16].copy_from_slice(&table);
    for until in [
        Until::Char(0x61),
        Until::Char(0x161),
        Until::CharAnd(0x41, 0xffdf),
        Until::CharAnd(0x41, 0xdf),
        Until::Chars(0x22, 0x5c),
        Until::Chars(0x22, 0x15c),
        Until::InTable(*wide),
        Until::GreaterOrNotInTable(0x7f, *wide),
        Until::GreaterOrNotInTable(0x17f, *wide),
    ] {
        let set = until_set(&until);
        for c in units_to_try() {
            let at = usize::from(c);
            let hit = crate::interpreter::passes(&until, c.into());
            if at < 256 {
                assert_eq!(set[at / 64] >> (at % 64) & 1 != 0, hit, "{until:?} {c:#x}");
            }
        }
    }
}

const PATTERNS: [(&str, &str); 55] = [
    ("[a-z]+", ""),
    ("^[$_a-zA-Z][$_a-zA-Z0-9]*", "y"),
    ("\\s+", "y"),
    (
        "(['\"])(?:(?!\\1)[^\\\\\\n\\r]|\\\\(?:\\r\\n|[^]))*(\\1)?",
        "y",
    ),
    ("a|b|c|dd", ""),
    ("foo|bar|foobar|quux", "i"),
    ("(a*)*b", ""),
    ("(a|a)*c", ""),
    ("(?:a+?)+?b", ""),
    ("(a+)+$", ""),
    ("^\\d{4}$", ""),
    ("^(\\d{1,3}\\.){3}\\d{1,3}$", ""),
    ("(?:ab|cd){2,5}x", ""),
    ("[^x]*x", ""),
    (".*", ""),
    (".*y", "s"),
    ("\\\\\"\\\\/Date", ""),
    ("Qngr\\((-?[0-9]+)\\)", ""),
    ("TAXI|RUNUP|TAKEOFF|CLIMB", "i"),
    ("[\\s<>]", ""),
    ("\\s?;\\s?", ""),
    ("(?<=a)b|(?<!c)d", ""),
    ("(?<=(\\w)\\1)x", ""),
    ("(?=(a+))a*b\\1", ""),
    ("(?!ab)a.", ""),
    ("\\bfoo\\b|\\Boo", ""),
    ("(z)((a+)?(b+)?(c))*", ""),
    ("(?:(a)|(b)|(c))+", ""),
    ("(a)(b)?(c)?(d)?\\2", ""),
    ("[\\u0100-\\u0200a-f]+|\\u2028", ""),
    ("[^\\u0000-\\u007f]+", ""),
    ("\\u{1f600}|[\\u{1f601}-\\u{1f64f}]{2,}", "u"),
    ("(\\w)\\1", "iu"),
    ("x*$", "m"),
    ("(?:\\u0101|\\u0203|\\u0305)x", ""),
    // Only units above ff stay in the search loop.
    ("([a-z]+)|[\\x00-\\xff]", ""),
    ("\\n|[\\x00-\\xff]{3}", ""),
    ("([\\x00-\\x7f])|([\\x80-\\xff])", ""),
    // Loops and scans that some units above ff end, and scans with hits that the tests refuse.
    (".+", ""),
    ("(.*?): (.*)$", "m"),
    ("\\S+", ""),
    ("[\"&'<>]", ""),
    ("[A-Z]", ""),
    ("[\"A\\u4e41]", ""),
    ("\\d+", ""),
    ("\\b\\w+\\b", ""),
    ("\\bword\\b", ""),
    ("([a-z])([A-Z])", ""),
    // Greedy loops that give back turns, with each kind of look at what follows.
    ("[^\\n]*\\n", ""),
    (".*wo", ""),
    (".*word", "i"),
    ("(\\w*)[12]", ""),
    (".*[\\u4e2d:]", ""),
    ("(?:or|wo|ab)[^x]*[^a-z ]", ""),
    ("(?:[^\"][^\"])*A", ""),
];

/// A small stream of numbers that is the same in each run.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

fn subject_for(r: &mut Numbers, one_byte: bool, longest: usize) -> Vec<u16> {
    const PIECES: [&str; 30] = [
        "a",
        "a",
        "aa",
        "ab",
        "b",
        "c",
        "dd",
        "foo",
        "Bar",
        "x",
        " ",
        "\n",
        "\"",
        "'",
        "\\",
        "\\\"",
        "1234",
        "12.",
        "192.168.0.1",
        "Qngr(-12)",
        "\\\"\\/Date",
        "TAXI",
        "climb",
        ";",
        "<",
        "_$",
        "\u{e9}",
        "\u{161}\u{2028}",
        "\u{1f600}\u{1f601}\u{1f602}",
        "\r\n",
    ];
    let n = r.below(longest);
    // Few kinds of pieces, so that there are long runs too.
    let few = 1 + r.below(PIECES.len());
    let first = r.below(PIECES.len());
    let mut out: Vec<u16> = Vec::new();
    while out.len() < n {
        let piece = PIECES[(first + r.below(few)) % PIECES.len()];
        out.extend(piece.encode_utf16());
    }
    if one_byte {
        out.retain(|&c| c <= 0xff);
    }
    out
}

/// The same outcome, the same registers, and the stack overflows at the same number of entries.
#[test]
fn runs_are_the_same() {
    let mut r = Numbers(0x5eed_f05e);
    let (mut matches, mut overflows) = (0, 0);
    for (pattern, flags) in PATTERNS {
        for one_byte in [true, false] {
            let ops = ops_of(pattern, flags, one_byte);
            let hot = Hot::of(&ops).expect("a fused form");
            for turn in 0..120 {
                let subject = subject_for(&mut r, one_byte, [6, 20, 90][turn % 3]);
                let latin1: Vec<u8> = subject.iter().map(|&c| c as u8).collect();
                let text = if one_byte {
                    Subject::Latin1(&latin1)
                } else {
                    Subject::Utf16(&subject)
                };
                // A small stack ends some of the runs, and the patterns that take very long.
                for stack_entries in [r.below(40), 200, 5_000] {
                    let start = r.below(subject.len() + 1);
                    let limits = Limits { stack_entries };
                    if subject.len() > 24
                        && ["(a*)*b", "(a|a)*c", "(a+)+$", "(?:a+?)+?b"].contains(&pattern)
                    {
                        continue;
                    }
                    let expected = old(&ops, text, start, limits);
                    let got = new(&hot, &ops, text, start, limits);
                    assert!(
                        same(&got, &expected),
                        "/{pattern}/{flags} from {start} on {:?} (one-byte {one_byte}, \
                         {stack_entries} entries): {got:?}, not {expected:?}",
                        String::from_utf16_lossy(&subject)
                    );
                    matches += usize::from(got.0 == Outcome::Match);
                    overflows += usize::from(got.0 == Outcome::StackOverflow);
                }
            }
        }
    }
    println!("{matches} matches, {overflows} overflows");
    assert!(matches > 4_000 && overflows > 300, "{matches} {overflows}");
}

/// Runs of units of one kind, which are as long as the parts that a scan and a skip look at one by one,
/// or a little longer or shorter: each start, and the unit that stays loaded after the run counts too (a
/// `\b` looks at it).
#[test]
fn long_and_short_runs_are_the_same() {
    // The last three kinds are the units above ff that a table does not know: most of them, the two that
    // end a line, and one in the page of these two.
    let kinds: [&[u16]; 10] = [
        &[0x61],
        &[0x41],
        // The low 7 bits are those of `"`, `<` and `A`.
        &[0xa2, 0xbc, 0xc1],
        &[0x77, 0x6f, 0x72, 0x64],
        &[0x20, 0x3a, 0x20],
        &[0x31, 0x32],
        &[0x22],
        &[0x4e41, 0x4e2d, 0x6587, 0x4ec1, 0x4ea2],
        &[0x2028, 0x2029],
        &[0x2014, 0x201c],
    ];
    let mut r = Numbers(0x0f1e_2d3c_4b5a_6978);
    let mut matches = 0;
    // Not those that take a time that is exponential in the length.
    let quick = |(pattern, _): &(&str, &str)| !pattern.contains(")*") && !pattern.contains(")+");
    for (pattern, flags) in PATTERNS.into_iter().filter(quick) {
        for one_byte in [true, false] {
            let ops = ops_of(pattern, flags, one_byte);
            let hot = Hot::of(&ops).expect("a fused form");
            let count = if one_byte { 7 } else { kinds.len() };
            for turn in 0..60 {
                let mut text: Vec<u16> = Vec::new();
                for _ in 0..1 + r.below(4) {
                    let kind = kinds[r.below(count)];
                    let length = [1, 3, 8, 12, 13, 16, 17, 20, 33][r.below(9)];
                    text.extend(kind.iter().cycle().take(length));
                }
                let bytes: Vec<u8> = text.iter().map(|&c| c as u8).collect();
                let subject = if one_byte {
                    Subject::Latin1(&bytes)
                } else {
                    Subject::Utf16(&text)
                };
                let limits = Limits {
                    stack_entries: 2_000,
                };
                let step = if turn < 10 { 1 } else { 7 };
                for start in (0..=text.len()).step_by(step) {
                    let expected = old(&ops, subject, start, limits);
                    let got = new(&hot, &ops, subject, start, limits);
                    assert!(
                        same(&got, &expected),
                        "/{pattern}/{flags} from {start} on {text:x?} (one-byte {one_byte}): \
                         {got:?}, not {expected:?}"
                    );
                    matches += usize::from(got.0 == Outcome::Match);
                }
            }
        }
    }
    assert!(matches > 10_000, "{matches} matches");
}

/// A class loop looks at a unit above ff as at the others: `.` stays at most of them, and only
/// the line separators (`U+2028`, `U+2029`) leave it.
#[test]
fn a_dot_loop_stays_in_wide_text() {
    let loop_of = |pattern: &str| {
        let ops = ops_of(pattern, "", false);
        let Some(Hot(Form::Two(code))) = Hot::of(&ops) else {
            panic!("no fused form for two-byte text");
        };
        let steps = code.steps.iter();
        let of_loop = |step: &&Step<u16>| step.kind == Kind::ClassLoop;
        let step = steps.clone().find(of_loop).expect("a class loop");
        let leaves = |c: u16| c & step.a as u16 == step.b as u16;
        [0x100, 0x4e2d, 0x2028, 0x2029, 0x2014, 0xffff].map(leaves)
    };
    assert_eq!(loop_of("^.+"), [false, false, true, true, false, false]);
    assert_eq!(loop_of("^[^a-f]+"), [false; 6]);
    assert_eq!(loop_of("^\\w+"), [true; 6]);
    assert_eq!(loop_of("^\\S+"), [true; 6]);
}

/// The ways out of a step that have no tick.
fn free_ways<C: Char>(code: &Fused<C>, at: usize) -> Vec<usize> {
    let step: &Step<C> = &code.steps[at];
    let near = at + 1;
    let (x, y, mut z) = (step.x as usize, step.y as usize, step.z as usize);
    if step.kind.has_table() {
        // Only a loop and a scan can stay at a unit.
        let turns = matches!(
            step.kind,
            Kind::ClassLoop | Kind::ScanLoop | Kind::StrideLoop
        );
        assert!(
            turns || C::ONE_BYTE || step.next != NO_NAME,
            "{:?}",
            step.kind
        );
        // `z` has the first two ways here: the classes in the table are as many as there are ways.
        let classes = code.tables[x].iter().filter(|&&class| class != STAY);
        z = classes.max().map_or(0, |&class| usize::from(class) + 1);
        let names = [0, 1].map(|i| code.ways[y..y + z].get(i).map_or(0, |&way| u32::from(way)));
        assert_eq!(step.z, names[0] | names[1] << 16);
    }
    let (to, next, other) = step.kind.ways();
    let ticks = step.way == Way::Tick;
    let mut out = Vec::new();
    match step.kind {
        Kind::CountLess | Kind::CountNotLess => {
            if !ticks {
                out.push(step.to.into());
            }
            out.push(near);
            return out;
        }
        kind if kind.has_way() => {
            return match step.way {
                Way::Near => vec![near],
                Way::Far => vec![step.next.into()],
                Way::Tick => out,
            };
        }
        _ => {}
    }
    if to {
        out.push(step.to.into());
    }
    if step.kind.has_table() {
        let ways = code.ways[y..y + z].iter().chain([&step.next]);
        out.extend(
            ways.filter(|&&way| way != NO_NAME)
                .map(|&way| usize::from(way)),
        );
        return out;
    }
    if next {
        out.push(near);
    }
    if other && !step.kind.backs_off() {
        out.push(step.other.into());
    }
    match step.kind.list() {
        List::Tests => out.extend(code.tests[x..x + z].iter().map(|test| usize::from(test.to))),
        List::Ways => out.extend(code.ways[y..y + z].iter().map(|&way| usize::from(way))),
        List::None => {}
    }
    out
}

/// Takes away the steps that all ways without a tick leave: what stays is a ring.
fn assert_no_ring<C: Char>(code: &Fused<C>, name: &str) -> BTreeSet<String> {
    let ways: Vec<Vec<usize>> = (0..code.steps.len())
        .map(|at| free_ways(code, at))
        .collect();
    let mut done = vec![false; ways.len()];
    loop {
        let mut more = false;
        for (at, ways) in ways.iter().enumerate() {
            if !done[at] && ways.iter().all(|&to| done[to]) {
                done[at] = true;
                more = true;
            }
        }
        if !more {
            break;
        }
    }
    let ring: Vec<usize> = (0..done.len()).filter(|&at| !done[at]).collect();
    assert!(ring.is_empty(), "{name}: a ring with no tick: {ring:?}");
    code.steps.iter().map(|s| format!("{:?}", s.kind)).collect()
}

/// Each ring of steps has a tick, so no loop runs without polls, and the patterns above have all
/// kinds of steps in them.
#[test]
fn each_ring_ticks() {
    let mut kinds = BTreeSet::new();
    for (pattern, flags) in PATTERNS {
        for one_byte in [true, false] {
            let ops = ops_of(pattern, flags, one_byte);
            let name = format!("/{pattern}/{flags} one-byte {one_byte}");
            kinds.extend(match Hot::of(&ops).expect("a fused form").0 {
                Form::One(code) => assert_no_ring(&code, &name),
                Form::Two(code) => assert_no_ring(&code, &name),
            });
        }
    }
    println!("{kinds:?}");
    for kind in [
        "Advance",
        "AtStart",
        "BackOff",
        "BackOff1",
        "BackOff2",
        "BackOff4",
        "Backtrack",
        "Block",
        "BlockAny",
        "ClassLoop",
        "Fail",
        "LoadTest1",
        "LoadTest2",
        "LoadTest4",
        "LoadTests1",
        "NotAtStart",
        "NotBackRef",
        "Outside",
        "PopPosition",
        "PopRegister",
        "Push",
        "ScanLoop",
        "Skip",
        "Switch",
        "Tests",
        "WriteAndSucceed",
        "Write",
    ] {
        assert!(kinds.contains(kind), "no pattern has a {kind}");
    }
    assert!(
        kinds.iter().any(|k| k.starts_with("Seek")),
        "no search with a check"
    );
    assert!(
        kinds.iter().any(|k| k.starts_with("Count")),
        "no counted loop"
    );
}

/// A poll that says stop ends each kind of loop, and a long run has polls.
#[test]
fn a_poll_ends_a_run() {
    let n = 3 * SCAN_POLL_UNITS as usize + 100;
    let a = vec![b'a'; n];
    let (blanks, marks) = (vec![b' '; n], vec![b'_'; n]);
    // A scan reads as many units between two polls, but here only each seventh.
    let long = vec![b'a'; 15 * SCAN_POLL_UNITS as usize];
    for (pattern, flags, text, least) in [
        // A class loop and a scan go by units.
        ("^a+", "", &a, 3),
        ("[^a]", "", &a, 3),
        ("x", "", &a, 3),
        // A scan with a stride, and one with a check.
        ("Qngr\\(1", "", &long, 2),
        ("(?:Qngr|Qnga)[0-9]", "", &long, 2),
        ("^(?:a|b)*$", "", &a, 3),
        ("^(?:a{2}|b)*$", "", &a, 3),
        // A class loop, and then its turns back: with a test, and with a table.
        ("^a*b", "", &a, 6),
        ("^a*[0-9b]", "", &a, 6),
        // The look says yes, and a step after it goes back to the loop.
        ("^a*[a-z][b-z]", "", &a, 100),
        // Units where the scan stops and the test after it says no.
        ("[A-Z]", "", &marks, 30),
        ("(?:\\s\\s)*x", "y", &blanks, 3),
    ] {
        let ops = ops_of(pattern, flags, true);
        let subject = Subject::Latin1(text);
        let (end, calls) = polls(&ops, subject, usize::MAX);
        assert_ne!(end, Outcome::Interrupted);
        assert!(calls >= least, "/{pattern}/: {calls} polls");
        for stop in [1, least] {
            assert_eq!(
                polls(&ops, subject, stop),
                (Outcome::Interrupted, stop),
                "/{pattern}/"
            );
        }
    }
    // One tick for each backtrack.
    let ops = ops_of("(a+)+b", "", true);
    let subject = Subject::Latin1(&a[..40]);
    assert_eq!(polls(&ops, subject, 5), (Outcome::Interrupted, 5));
}

/// The unit that is loaded after a scan with false hits up to the end, and after a loop that gave back
/// all its turns, is the one that the steps have there: the programs of the compiler load it again.
#[test]
fn the_loaded_unit_is_the_same() {
    let loaded = |steps: Vec<(Op, u32)>, scans: Vec<Scan>, last: u32| {
        let mut steps: Vec<_> = steps.into_iter().map(|(op, to)| step(op, to)).collect();
        // The test of the loaded unit.
        let end = steps.len() as u32;
        steps.extend([
            step(Op::Is(last), end + 2),
            step(Op::Fail, 0),
            step(Op::Succeed, 0),
        ]);
        Ops {
            steps,
            scans,
            one_byte: true,
            ..Ops::default()
        }
    };
    let scan = Scan {
        until: Until::CharAnd(0x60, 0xe0),
        cp: 0,
        by: 1,
        bounds: 0,
        hit: 1,
        miss: 4,
    };
    let steps = vec![
        (Op::Scan(0), 0),
        (Op::IsNot(0x62), 3),
        (Op::Succeed, 0),
        (Op::AdvanceGoTo(1), 0),
    ];
    let ops = loaded(steps, vec![scan], 0x63);
    let hot = Hot::of(&ops).expect("a fused form");
    // So many that a poll comes at the end of one of them.
    let turns = POLL_INTERVAL as usize * 5;
    for length in turns - 20..turns + 20 {
        let mut text = vec![b'a'; length];
        text[length - 1] = b'c';
        let subject = Subject::Latin1(&text);
        let got = new(&hot, &ops, subject, 0, Limits::default());
        assert_eq!(got, old(&ops, subject, 0, Limits::default()));
        assert_eq!(got.0, Outcome::Match, "{length} units");
    }
    let steps = vec![
        (Op::PushPosition, 0),
        (Op::Advance(4), 0),
        (Op::Load1(0), 5),
        (Op::IsNot(0x7a), 5),
        (Op::Succeed, 0),
        (Op::FixedLengthLoop, 7),
        (Op::AdvanceGoTo(-1), 2),
    ];
    let ops = loaded(steps, Vec::new(), 0x62);
    let hot = Hot::of(&ops).expect("a fused form");
    let subject = Subject::Latin1(b"bcdef");
    let got = new(&hot, &ops, subject, 0, Limits::default());
    assert_eq!(got, old(&ops, subject, 0, Limits::default()));
    assert_eq!(got.0, Outcome::Match);
}

/// A scan with a stride that no second look follows: it has polls of its own.
#[test]
fn a_poll_ends_a_scan_with_a_stride() {
    let table = std::array::from_fn(|i| u8::from(i == 12) << 2);
    let ops = Ops {
        steps: vec![
            step(Op::Scan(0), 0),
            step(Op::Succeed, 0),
            step(Op::Fail, 0),
        ],
        scans: vec![Scan {
            until: Until::InTable(table),
            cp: 2,
            by: 3,
            bounds: 2,
            hit: 1,
            miss: 2,
        }],
        one_byte: true,
        ..Ops::default()
    };
    let Some(Hot(Form::One(code))) = Hot::of(&ops) else {
        panic!("no fused form for one-byte text");
    };
    assert_eq!(code.steps[0].kind, Kind::StrideLoop);
    let text = vec![b'a'; 10 * SCAN_POLL_UNITS as usize];
    let subject = Subject::Latin1(&text);
    assert_eq!(polls(&ops, subject, usize::MAX), (Outcome::NoMatch, 3));
    for stop in [1, 3] {
        assert_eq!(polls(&ops, subject, stop), (Outcome::Interrupted, stop));
    }
}

/// A step back over plain turns runs the last one of them: here it writes a register that no other
/// turn writes.
#[test]
fn the_last_plain_turn_runs() {
    let mut ops = Ops {
        steps: vec![
            step(Op::PositionToRegister { r: 1, cp: 0 }, 0),
            step(Op::Load1(0), 5),
            step(Op::Is(0x62), 5),
            step(Op::PositionToRegister { r: 0, cp: 0 }, 0),
            step(Op::AdvanceGoTo(1), 0),
            step(Op::Succeed, 0),
        ],
        registers: 2,
        one_byte: true,
        ..Ops::default()
    };
    skip::mark(&mut ops, &[4]);
    assert!(matches!(ops.steps[4].op, Op::SkipBack(0)));
    let hot = Hot::of(&ops).expect("a fused form");
    for plain in 1..80 {
        let mut text = vec![b'a'; plain];
        text.extend(b"baa");
        let subject = Subject::Latin1(&text);
        let end = new(&hot, &ops, subject, 0, Limits::default());
        assert_eq!(end, old(&ops, subject, 0, Limits::default()));
        assert_eq!(end, (Outcome::Match, vec![plain as i32 - 1, plain as i32]));
    }
}

/// A loop with a step back has one tick for each turn, also if no turn is plain (here a turn reads what
/// the turn before wrote).
#[test]
fn a_turn_with_a_step_back_is_a_tick() {
    let mut ops = Ops {
        steps: vec![
            step(Op::AdvanceRegister { r: 0, by: 1 }, 0),
            step(Op::Load1(0), 3),
            step(Op::AdvanceGoTo(1), 0),
            step(Op::Succeed, 0),
        ],
        registers: 2,
        one_byte: true,
        ..Ops::default()
    };
    skip::mark(&mut ops, &[2]);
    assert!(matches!(ops.steps[2].op, Op::SkipBack(0)));
    let text = vec![b'a'; 10 * POLL_INTERVAL as usize + 1];
    let subject = Subject::Latin1(&text);
    assert_eq!(polls(&ops, subject, usize::MAX), (Outcome::Match, 10));
    assert_eq!(polls(&ops, subject, 4), (Outcome::Interrupted, 4));
}

/// A program of random steps in parts. A part is a load or none, then tests, effects and a way out;
/// each jump goes to a part. No step leaves the subject, and in a part the stack gets back what the
/// part took. So the interpreter runs each such program, also with steps in an order that no pattern
/// is known to give.
fn random_program(r: &mut Numbers, one_byte: bool) -> Ops {
    const UNITS: [u16; 7] = [0x61, 0x61, 0x62, 0x63, 0x20, 0xe9, 0x161];
    let mut ops = Ops {
        registers: 4,
        one_byte,
        tables: vec![(1 << 0x20, 1 << (0x62 - 64) | 1 << (0x63 - 64))],
        ..Ops::default()
    };
    let last = 3 + r.below(6);
    let shift = if one_byte { 8 } else { 16 };
    let test = |r: &mut Numbers, units: u8| {
        let c = UNITS[r.below(if one_byte { 6 } else { 7 })];
        if units > 1 {
            let word = (0..u32::from(units).min(32 / shift))
                .map(|i| (r.below(2) as u32 + 0x61) << (i * shift));
            let (chars, mask) = (word.sum::<u32>(), [u32::MAX, u32::MAX >> shift][r.below(2)]);
            let chars = chars & mask;
            return [
                Op::IsAfterAnd { chars, mask },
                Op::IsNotAfterAnd { chars, mask },
            ][r.below(2)];
        }
        let class = [StandardCharacterSet::Word, StandardCharacterSet::Digit][r.below(2)];
        let all = [
            Op::Is(c.into()),
            Op::IsNot(c.into()),
            Op::IsAfterAnd {
                chars: u32::from(c) & 0xdf,
                mask: 0xdf,
            },
            Op::InRange {
                from: 0x61,
                last: c.max(0x61),
            },
            Op::NotInRange {
                from: 0x61,
                last: c.max(0x61),
            },
            Op::InTable(0),
            Op::Less(c),
            Op::Greater(c),
            Op::NotInClass(class),
        ];
        all[r.below(all.len())]
    };
    // A jump names a part until each part has its place.
    let (mut heads, mut to_part) = (Vec::new(), Vec::new());
    let mut steps = vec![step(Op::PushBacktrack, last as u32)];
    to_part.push(true);
    for part in 0..last {
        let after_scan = steps
            .last()
            .is_some_and(|step| matches!(step.op, Op::Scan(_)));
        heads.push(steps.len() as u32);
        let mut put = |op, to: Option<usize>| {
            steps.push(step(op, to.unwrap_or(0) as u32));
            to_part.push(to.is_some());
        };
        let any = |r: &mut Numbers| Some(r.below(last + 1));
        // The last place from the position on that is known to be in the subject.
        let mut known = -1;
        let mut units = 1;
        if after_scan && r.below(2) == 0 {
            // The second look at a hit: tests of its unit, then one of two units, and back.
            for _ in 0..r.below(3) {
                put(Op::Load1(r.below(3) as i16), any(r));
                put(test(r, 1), any(r));
            }
            put(Op::Load2(0), any(r));
            put(test(r, 2), any(r));
            put(Op::AdvanceGoTo(1 + r.below(2) as i16), Some(part - 1));
            continue;
        }
        match r.below(8) {
            0 => {
                let table = Until::InTable(std::array::from_fn(|i| u8::from(i == 12) << 2));
                let until = [Until::Char(0x62), Until::Chars(0x62, 0x20), table][r.below(3)];
                let cp = r.below(3) as i32;
                let bounds = cp + r.below(3) as i32;
                // Not past the place that the check is for.
                let by = 1 + r.below(bounds.min(3) as usize + 1) as i32;
                let miss = r.below(last + 1) as u32;
                // Often to the next part, which can be the second look at a hit.
                let hit = [part + 1, r.below(last + 1)][r.below(2)] as u32;
                ops.scans.push(Scan {
                    until,
                    cp,
                    by,
                    bounds,
                    hit,
                    miss,
                });
                put(Op::Scan(ops.scans.len() as u32 - 1), None);
                continue;
            }
            1 => {}
            2 => {
                put(Op::ToEnd(r.below(2) as i16), any(r));
                continue;
            }
            _ => {
                units = [1, 1, 1, 2, if one_byte { 4 } else { 2 }][r.below(5)];
                let cp = [0, 0, 1][r.below(3)];
                known = i32::from(cp) + i32::from(units) - 1 + [0, 0, 1, 2][r.below(4)];
                let op = match (r.below(2), units) {
                    (0, 1) => Op::Load1(cp),
                    (0, 2) => Op::Load2(cp),
                    (0, _) => Op::Load4(cp),
                    _ => Op::LoadChecked {
                        units,
                        cp,
                        bounds: known,
                    },
                };
                if !matches!(op, Op::LoadChecked { .. }) {
                    known = i32::from(cp) + i32::from(units) - 1;
                }
                put(op, any(r));
            }
        }
        for _ in 0..r.below(4) {
            match r.below(8) {
                0 if known >= 0 => {
                    units = 1;
                    let cp = r.below((known + 1) as usize) as i16;
                    put(Op::LoadUnchecked { units, cp }, None);
                }
                1 => {
                    let cp = r.below(4) as i16;
                    put(Op::Outside(cp), any(r));
                    known = known.max(cp.into());
                }
                _ => put(test(r, units), any(r)),
            }
        }
        for _ in 0..r.below(4) {
            let (a, b) = (r.below(3) as u16, r.below(3) as u16);
            let on = r.below((known + 2) as usize) as i16;
            match r.below(10) {
                0 => put(
                    Op::SetRegister {
                        r: a,
                        v: r.below(3) as i32,
                    },
                    None,
                ),
                1 => put(Op::PositionToRegister { r: a, cp: on }, None),
                2 => put(Op::AdvanceRegister { r: a, by: 1 }, None),
                3 => put(
                    Op::ClearRegisters {
                        from: a.min(b),
                        to: a.max(b),
                    },
                    None,
                ),
                4 => {
                    put(Op::PushRegister(a), None);
                    put(Op::PositionToRegister { r: b, cp: 0 }, None);
                    put(Op::PopRegister([a, b][r.below(2)]), None);
                }
                5 => {
                    put(Op::PushPosition, None);
                    put(Op::Advance(on), None);
                    put(Op::PositionToRegister { r: a, cp: 0 }, None);
                    put(Op::PopPosition, None);
                }
                6 => {
                    put(Op::PushPosition, None);
                    put(Op::StackToRegister(3), None);
                    put(Op::PushRegister(a), None);
                    put(Op::PushPosition, None);
                    put(Op::RegisterToStack(3), None);
                    put(Op::PopPosition, None);
                }
                7 => put(Op::PushBacktrack, any(r)),
                8 => {
                    put(Op::PushPosition, None);
                    put(Op::Advance(on), None);
                    put(Op::FixedLengthLoop, any(r));
                    put(Op::PopPosition, None);
                }
                _ => {
                    // The end of a counted loop, or nearly.
                    put(Op::AdvanceRegister { r: a, by: 1 }, None);
                    put(Op::Advance(on), None);
                    known -= i32::from(on);
                    let (r_, v) = ([a, a, b][r.below(3)], r.below(4) as i32);
                    let less = Op::RegisterLess { r: r_, v };
                    put([less, Op::RegisterNotLess { r: r_, v }][r.below(2)], any(r));
                }
            }
        }
        if r.below(5) == 0 {
            let op = [Op::RegisterIsPosition(0), Op::AtStart(0), Op::NotAtStart(0)][r.below(3)];
            put(op, any(r));
        }
        let on = (known + 1).min(1 + r.below(2) as i32) as i16;
        match r.below(12) {
            0 => put(Op::Backtrack, None),
            1 => put(Op::Succeed, None),
            2 => put(Op::GoTo, any(r)),
            3 => put(Op::Advance(on), None),
            4..=7 => put(Op::AdvanceGoTo(on), Some(part)),
            _ => put(Op::AdvanceGoTo(on), any(r)),
        }
    }
    heads.push(steps.len() as u32);
    steps.push(step(Op::Fail, 0));
    to_part.push(false);
    // No step jumps to itself: the interpreter has no tick for that, and no pattern gives one.
    let place = |at: usize, part: u32| match heads[part as usize] {
        to if to as usize == at => heads[last],
        to => to,
    };
    for (at, (step, to_part)) in steps.iter_mut().zip(to_part).enumerate() {
        if to_part {
            step.to = place(at, step.to);
        }
        if let Op::Scan(k) = step.op {
            let scan = &mut ops.scans[k as usize];
            (scan.hit, scan.miss) = (place(at, scan.hit), place(at, scan.miss));
        }
    }
    // The skips, as `decode` puts them.
    let is_loop = |i: usize| {
        let step = steps[i];
        let head = steps[step.to as usize].op;
        step.op == Op::AdvanceGoTo(1) && step.to as usize <= i && load_of(head).is_some()
    };
    let backs: Vec<u32> = (0..steps.len())
        .filter(|&i| is_loop(i))
        .map(|i| i as u32)
        .collect();
    ops.steps = steps;
    crate::interpreter::skip::mark(&mut ops, &backs);
    ops
}

#[test]
fn random_programs_run_the_same() {
    let mut r = Numbers(0x5851_f42d_4c95_7f2d);
    let (mut ended, mut matched, mut full) = (0, 0, 0);
    let programs = if cfg!(debug_assertions) {
        6_000
    } else {
        60_000
    };
    for turn in 0..programs {
        let one_byte = turn % 2 == 0;
        let ops = random_program(&mut r, one_byte);
        let Some(hot) = Hot::of(&ops) else {
            continue;
        };
        for _ in 0..4 {
            let few = 1 + r.below(7);
            let longest = [50, 50, 50, 700][r.below(4)];
            let text: Vec<u16> = (0..r.below(longest))
                .map(|_| [0x61, 0x61, 0x62, 0x20, 0x63, 0xe9, 0x161, 0x162][r.below(10).min(few)])
                .filter(|&c| !one_byte || c <= 0xff)
                .collect();
            let bytes: Vec<u8> = text.iter().map(|&c| c as u8).collect();
            let subject = if one_byte {
                Subject::Latin1(&bytes)
            } else {
                Subject::Utf16(&text)
            };
            let start = r.below(text.len().min(3) + 1);
            // Many of these programs have no end: the third poll ends them.
            let (mut a, mut b, limits) = (0, 0, Limits { stack_entries: 60 });
            let (mut x, mut y) = (Vec::new(), Vec::new());
            let (stack, poll) = (&mut BacktrackStack::new(), &mut || {
                a += 1;
                a == 3
            });
            let old = match subject {
                Subject::Latin1(s) => run_ops(&ops, s, start, &mut x, stack, limits, poll),
                Subject::Utf16(s) => run_ops(&ops, s, start, &mut x, stack, limits, poll),
            };
            let stack = &mut Vec::new();
            let new = hot.run(&ops, subject, start, &mut y, stack, limits, &mut || {
                b += 1;
                b == 3
            });
            if old == Outcome::Interrupted || new == Outcome::Interrupted {
                // No end for one of them is no end for the other, but for the number of ticks.
                assert!(old == new || a + b > 3, "{old:?} {new:?}: {ops:#?}");
                continue;
            }
            ended += 1;
            matched += u32::from(old == Outcome::Match);
            full += u32::from(old == Outcome::StackOverflow);
            assert!(
                same(&(old, x.clone()), &(new, y.clone())),
                "from {start} on {text:x?}: {old:?} {x:?}, fused {new:?} {y:?}\n{:#?}\n{:#?}",
                ops.steps.iter().enumerate().collect::<Vec<_>>(),
                ops.scans
            );
        }
    }
    assert!(ended > programs * 2, "{ended} runs had an end");
    assert!(matched > programs / 8, "{matched} matches");
    assert!(full > programs / 100, "{full} full stacks");
}

/// A program gets the fused form after some execs, the other form of it does not, and a large stack
/// goes after the exec.
#[test]
fn a_hot_program_gets_its_form() {
    let source: Vec<u16> = "^(?:a|b)*c".encode_utf16().collect();
    let regex = Regex::new(&source, flags("")).expect("a pattern");
    let (mut registers, mut scratch) = (Vec::new(), Scratch::default());
    let mut run = |text: &[u8]| {
        let subject = Subject::Latin1(text);
        let end = regex.exec_registers(subject, 0, &mut registers, &mut scratch, &mut || false);
        (
            end,
            registers.clone(),
            regex.is_hot(true),
            scratch.native_bytes(),
        )
    };
    let short = b"abac";
    for exec in 1..5 {
        let (end, registers, is_hot, _) = run(short);
        assert_eq!((end, &registers[..]), (Outcome::Match, &[0, 4][..]));
        // The exec after so many finds the program hot.
        assert_eq!(is_hot, exec > hot_after(0), "exec {exec}");
    }
    let small = run(short).3;
    assert!(small > 0);
    assert_eq!(run(&[b'a'; 400_000]).0, Outcome::NoMatch);
    assert!(run(short).3 <= small.max(KEEP_BYTES));
    assert!(!regex.is_hot(false));
}

/// A search counts for the units that it read, not for those that are left: so one that finds its match
/// soon in a long text does not ask for the fused form, and one that reads the text does.
#[test]
fn heat_is_what_an_exec_read() {
    let source: Vec<u16> = "(ab+|cd+)e".encode_utf16().collect();
    let mut text = vec![b'x'; 200 * UNITS_PER_EXEC];
    let end = text.len();
    text[10..13].copy_from_slice(b"abe");
    text[end - 3..].copy_from_slice(b"cde");
    let subject = Subject::Latin1(&text);
    for (start, at, soon) in [
        (0, 10, false),
        (20, end - 3, true),
        (end - 5, end - 3, false),
    ] {
        let regex = Regex::new(&source, flags("")).expect("a pattern");
        let (mut registers, mut scratch) = (Vec::new(), Scratch::default());
        let mut execs = 0;
        while !regex.is_hot(true) {
            let end =
                regex.exec_registers(subject, start, &mut registers, &mut scratch, &mut || false);
            assert_eq!((end, registers[0]), (Outcome::Match, at as i32));
            execs += 1;
        }
        assert_eq!(execs == 2, soon, "from {start}: {execs} execs");
        assert!(
            soon || execs == hot_after(0) + 1,
            "from {start}: {execs} execs"
        );
    }
    // With no match it read all.
    let regex = Regex::new(&source, flags("")).expect("a pattern");
    let (mut registers, mut scratch) = (Vec::new(), Scratch::default());
    for _ in 0..2 {
        assert!(!regex.is_hot(true));
        let subject = Subject::Latin1(&text[20..end - 3]);
        let end = regex.exec_registers(subject, 0, &mut registers, &mut scratch, &mut || false);
        assert_eq!(end, Outcome::NoMatch);
    }
    assert!(regex.is_hot(true));
}

/// An exec with many steps back counts for more than one, also if it reads few units.
#[test]
fn heat_is_the_steps_back_too() {
    let source: Vec<u16> = "(?:a|b)*c".encode_utf16().collect();
    let text = vec![b'a'; 2 * POLL_INTERVAL as usize];
    for (length, execs) in [(4, hot_after(0) + 1), (text.len(), 2)] {
        let regex = Regex::new(&source, flags("y")).expect("a pattern");
        for exec in 1..=execs {
            assert!(!regex.is_hot(true), "{length} units, before exec {exec}");
            let (subject, registers) = (Subject::Latin1(&text[..length]), &mut Vec::new());
            let scratch = &mut Scratch::default();
            let end = regex.exec_registers(subject, 0, registers, scratch, &mut || false);
            assert_eq!(end, Outcome::NoMatch);
        }
        assert!(regex.is_hot(true), "{length} units");
    }
}

/// At once: the first exec has the fused form, also of a program that is too small to gain by it.
#[test]
fn a_scratch_can_ask_for_the_form_at_once() {
    for (pattern, pays) in [("[ab]", false), ("(?:a|b)*c", true)] {
        let source: Vec<u16> = pattern.encode_utf16().collect();
        let run = |scratch: &mut Scratch, execs| {
            let regex = Regex::new(&source, flags("y")).expect("a pattern");
            for _ in 0..execs {
                let (mut registers, subject) = (Vec::new(), Subject::Latin1(b"ac"));
                let end = regex.exec_registers(subject, 0, &mut registers, scratch, &mut || false);
                assert_eq!(end, Outcome::Match);
            }
            regex.is_hot(true)
        };
        let mut scratch = Scratch::default();
        assert!(!run(&mut scratch, 1));
        assert_eq!(run(&mut scratch, 100), pays, "/{pattern}/");
        scratch.fuse_at_once();
        assert!(run(&mut scratch, 1), "/{pattern}/");
    }
}

/// The scan that machine code asks for: the same end as unit by unit, for each place of the unit and
/// of the bounds check.
#[test]
fn a_scan_for_machine_code_ends_the_same() {
    let mut r = Numbers(0x1234_5678_9abc_def1);
    for turn in 0..4_000 {
        let (cp, one_byte) = (r.below(4) as i32, turn % 2 == 0);
        let scan = Scan {
            until: [Until::Char(0x62), Until::Chars(0x62, 0x20)][r.below(2)],
            cp,
            by: 1,
            bounds: cp + r.below(3) as i32,
            hit: 0,
            miss: 0,
        };
        let ops = Ops {
            scans: vec![scan],
            one_byte,
            ..Ops::default()
        };
        let one_hit = r.below(60);
        let text: Vec<u16> = (0..r.below(60))
            .map(|i| {
                if i == one_hit {
                    0x62
                } else {
                    0x61 + 2 * (i as u16 % 2)
                }
            })
            .collect();
        let bytes: Vec<u8> = text.iter().map(|&c| c as u8).collect();
        let subject = if one_byte {
            Subject::Latin1(&bytes)
        } else {
            Subject::Utf16(&text)
        };
        // The code asks after a turn that fits.
        let Some(turns) = text
            .len()
            .checked_sub(scan.bounds as usize)
            .filter(|&n| n > 0)
        else {
            continue;
        };
        let start = 1 + r.below(turns) as i32;
        let (mut hit, mut at) = (false, start);
        let mut unit = u32::from(text[(at - 1 + cp) as usize]);
        while ((at + scan.bounds) as usize) < text.len() {
            unit = text[(at + cp) as usize].into();
            hit = unit == 0x62;
            if hit {
                break;
            }
            at += 1;
        }
        let end = native::scan(&ops, 0, subject, start, &mut || false).expect("no poll");
        assert_eq!(
            (end.hit, end.position, end.unit),
            (hit, at, unit),
            "{scan:?} from {start} on {text:x?}"
        );
    }
}

/// The same in texts that are as long as the part that a call looks at with no poll, or a little
/// longer: a stop there, before it, after it, or none.
#[test]
fn a_scan_in_a_long_text_ends_the_same() {
    const NEAR: usize = SCAN_POLL_UNITS as usize - 1;
    let ops = Ops {
        scans: vec![Scan {
            until: Until::Char(0x3b),
            cp: 1,
            by: 1,
            bounds: 1,
            hit: 0,
            miss: 0,
        }],
        one_byte: true,
        ..Ops::default()
    };
    let loops = ops_of("[a-z]*;", "y", true);
    let skip = loops.steps.iter().find_map(|step| match step.op {
        Op::SkipLoad(k) => Some(k),
        _ => None,
    });
    let skip = skip.expect("a loop with a skip");
    for length in NEAR..NEAR + 9 {
        for stop in NEAR..NEAR + 9 {
            let mut text = vec![b'a'; length];
            if let Some(unit) = text.get_mut(stop) {
                *unit = b';';
            }
            let (subject, name) = (
                Subject::Latin1(&text),
                format!("{length} units, stop {stop}"),
            );
            let (mut calls, start) = (0, 3);
            let mut poll = || {
                calls += 1;
                false
            };
            let end = native::scan(&ops, 0, subject, start, &mut poll).expect("no stop");
            let hit = stop < length;
            let at = if hit { stop } else { length } as i32 - 1;
            let unit = if hit { b';' } else { b'a' }.into();
            assert_eq!((end.hit, end.position, end.unit), (hit, at, unit), "{name}");
            // The last turn before the end stays.
            let end = native::skip(&loops, skip, subject, start, &mut poll).expect("no stop");
            assert_eq!(end, stop.min(length - 1) as i32, "{name}");
            assert_eq!(calls, 0, "{name}");
        }
    }
}

/// The memory of the stack stays for the next run, and a run with a lower limit keeps to it.
#[test]
fn the_stack_is_kept() {
    let ops = ops_of("(a|b)*c", "", true);
    let hot = Hot::of(&ops).expect("a fused form");
    let text = [b'a'; 500];
    let (mut registers, mut stack) = (Vec::new(), Vec::new());
    let mut run = |stack_entries| {
        let limits = Limits { stack_entries };
        let subject = Subject::Latin1(&text);
        let end = hot.run(
            &ops,
            subject,
            0,
            &mut registers,
            &mut stack,
            limits,
            &mut || false,
        );
        (end, stack.len())
    };
    let (end, len) = run(100_000);
    assert_eq!(end, Outcome::NoMatch);
    assert!(len >= 1_000);
    assert_eq!(run(100_000), (Outcome::NoMatch, len));
    assert_eq!(run(300), (Outcome::StackOverflow, len));
}

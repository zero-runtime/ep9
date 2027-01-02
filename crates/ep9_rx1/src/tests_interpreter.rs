//! Unit tests of port step 5 (the interpreter, the check of the code, the [`Regex`] API).
//!
//! ```text
//! the fixture patterns (tests/compiler_exec.txt, tests/bytecode_start.txt)
//!   x the oracle subjects (and the fixture subjects) x every start 0..=length
//!   x one-byte code on Latin-1 subjects, two-byte code on every subject
//!   x peephole on and off x position_from_end off and on
//!   -> the interpreter == the test runner (bytecode/runner.rs, the step-4 oracle)
//! the fixture rows through Regex::exec (its own position_from_end, the quick check)
//!   == node
//! verify: every generated code passes; hand-made bad code is refused
//! the stack cap, the poll rule, the end anchoring, the quick check
//! the test262 pairs (ignored test): the interpreter == the runner
//! ```

use super::*;
use crate::bytecode::{Bytecode, BytecodeGenerator, Code, operand, runner};
use crate::compiler::{AssembleOptions, FrequencyCollator};
use crate::interpreter::native::{Hot, Ops};
use crate::interpreter::{self, BacktrackStack, Limits, Outcome, verify};
use crate::macro_assembler::MacroAssembler;
use crate::memory::{kept, with_arena};
use crate::regex::quick_check_rejects;
use crate::tests_bytecode::{
    RUN_STEPS, corpus, has_scan, on_big_stack, oracle_subjects, start_rows,
};
use crate::tests_compiler::{flags, rows};

type Groups = runner::Groups;

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn is_latin1(s: &[u16]) -> bool {
    s.iter().all(|&c| c <= 0xff)
}

fn latin1(s: &[u16]) -> Vec<u8> {
    s.iter()
        .map(|&c| u8::try_from(c).expect("a Latin-1 unit"))
        .collect()
}

fn never() -> bool {
    false
}

/// The spans in the capture registers (the rule of `Regex::exec`).
fn spans(registers: &[i32], capture_count: u32) -> Vec<Option<(usize, usize)>> {
    registers[..2 * (capture_count as usize + 1)]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[s, e]| (s >= 0 && e >= 0).then_some((s as usize, e as usize)))
        .collect()
}

/// Runs `code` with the interpreter (one-byte code reads the subject as Latin-1).
fn interpret(
    code: &Code,
    subject: &[u16],
    start: usize,
    limits: Limits,
    poll: &mut dyn FnMut() -> bool,
) -> (Outcome, Vec<i32>) {
    let mut registers = Vec::new();
    let mut stack = BacktrackStack::new();
    let outcome = if code.one_byte() {
        let s = latin1(subject);
        interpreter::run(code, &s, start, &mut registers, &mut stack, limits, poll)
    } else {
        interpreter::run(
            code,
            subject,
            start,
            &mut registers,
            &mut stack,
            limits,
            poll,
        )
    };
    (outcome, registers)
}

/// Runs the fused form of `code`: the same outcome, and after a match the same registers.
fn assert_hot_is_the_same(
    code: &Code,
    subject: &[u16],
    start: usize,
    limits: Limits,
    expected: (Outcome, &[i32]),
) {
    let ops = with_arena(|arena| interpreter::decode::decode(code, arena));
    if let Some(hot) = Hot::of(&ops) {
        assert_same(code, (&ops, &hot), subject, start, limits, expected);
    }
}

fn assert_same(
    code: &Code,
    (ops, hot): (&Ops, &Hot),
    subject: &[u16],
    start: usize,
    limits: Limits,
    expected: (Outcome, &[i32]),
) {
    let (mut registers, mut stack) = (Vec::new(), Vec::new());
    let bytes;
    let text = if code.one_byte() {
        bytes = latin1(subject);
        Subject::Latin1(&bytes)
    } else {
        Subject::Utf16(subject)
    };
    let (r, k) = (&mut registers, &mut stack);
    let outcome = hot.run(ops, text, start, r, k, limits, &mut never);
    let same = outcome == expected.0 && (outcome != Outcome::Match || registers == expected.1);
    assert!(
        same,
        "fused: {outcome:?} {registers:?}, not {expected:?}, on \"{}\" from {start}\n{}",
        corpus::escape(subject),
        code.disassemble()
    );
}

/// The interpreter's groups (a panic on an outcome other than a match or no match).
fn interpret_groups(code: &Code, subject: &[u16], start: usize) -> Groups {
    let limits = Limits::default();
    let (outcome, registers) = interpret(code, subject, start, limits, &mut never);
    assert_hot_is_the_same(code, subject, start, limits, (outcome, &registers));
    match outcome {
        Outcome::Match => Some(spans(&registers, code.capture_count())),
        Outcome::NoMatch => None,
        other => panic!("outcome {other:?}"),
    }
}

fn program_of(pattern: &str, f: &str, one_byte: bool) -> Program<'static> {
    let u = units(pattern);
    let parsed = parse(&u, flags(f), kept()).expect("parses");
    compile(
        &parsed,
        flags(f),
        CompileOptions::for_source(one_byte, u.len()),
        kept(),
    )
    .expect("compiles")
}

fn code_of(pattern: &str, f: &str, one_byte: bool) -> Code<'static> {
    let program = program_of(pattern, f, one_byte);
    let options = AssembleOptions {
        peephole: true,
        position_from_end: program.position_from_end(),
    };
    program
        .assemble(&FrequencyCollator::default(), options)
        .expect("assembles")
}

/// The (flags, pattern) pairs of both fixtures, with the subjects each fixture gives them.
fn fixture_pairs() -> Vec<(String, Vec<u16>, Vec<Vec<u16>>)> {
    let mut out: Vec<(String, Vec<u16>, Vec<Vec<u16>>)> = Vec::new();
    let mut add =
        |f: &str, p: &[u16], s: &[u16]| match out.iter_mut().find(|(g, q, _)| g == f && q == p) {
            Some((_, _, subjects)) => {
                if !subjects.iter().any(|t| t == s) {
                    subjects.push(s.to_vec());
                }
            }
            None => out.push((f.to_owned(), p.to_vec(), vec![s.to_vec()])),
        };
    for row in rows(include_str!("../tests/compiler_exec.txt")) {
        add(&row.flags, &row.pattern, &row.subject);
    }
    for row in start_rows(include_str!("../tests/bytecode_start.txt")) {
        add(&row.flags, &row.pattern, &row.subject);
    }
    out
}

/// Every code a pattern can get: each form its subjects allow, peephole off and on,
/// `position_from_end` off and as the tree gives it.
fn codes(pattern: &[u16], f: Flags, one_byte: bool) -> Vec<Code<'static>> {
    let arena = &Arena::new();
    let parsed = parse(pattern, f, arena).expect("the fixture parses");
    let options = CompileOptions::for_source(one_byte, pattern.len());
    let program = compile(&parsed, f, options, arena).expect("the fixture compiles");
    let mut from_ends = vec![None];
    if program.position_from_end().is_some() {
        from_ends.push(program.position_from_end());
    }
    let mut out = Vec::new();
    for peephole in [false, true] {
        for &position_from_end in &from_ends {
            let options = AssembleOptions {
                peephole,
                position_from_end,
            };
            out.push(
                program
                    .assemble(&FrequencyCollator::default(), options)
                    .expect("assembles")
                    .into_owned(),
            );
        }
    }
    out
}

#[test]
fn interpreter_matches_the_runner() {
    let (runs, skipped, report) = on_big_stack(|| {
        let (mut runs, mut skipped) = (0usize, 0usize);
        let mut report = Vec::new();
        for (f, pattern, fixture_subjects) in fixture_pairs() {
            let fl = flags(&f);
            let mut subjects = oracle_subjects(&pattern);
            for s in fixture_subjects {
                if !subjects.contains(&s) {
                    subjects.push(s);
                }
            }
            for one_byte in [false, true] {
                for code in codes(&pattern, fl, one_byte) {
                    for subject in &subjects {
                        if one_byte && !is_latin1(subject) {
                            continue;
                        }
                        for start in 0..=subject.len() {
                            let Ok(expected) = runner::exec_at(&code, subject, start, RUN_STEPS)
                            else {
                                skipped += 1;
                                continue;
                            };
                            runs += 1;
                            let got = interpret_groups(&code, subject, start);
                            if got != expected {
                                report.push(format!(
                                    "/{}/{f} on \"{}\" from {start} (one-byte {one_byte}): \
                                     got {got:?}, runner {expected:?}\n{}",
                                    corpus::escape(&pattern),
                                    corpus::escape(subject),
                                    code.disassemble()
                                ));
                            }
                        }
                    }
                }
            }
        }
        (runs, skipped, report)
    });
    println!("runs {runs}, skipped (runner out of steps) {skipped}");
    assert!(
        report.is_empty(),
        "{} differences:\n{}",
        report.len(),
        report.join("\n")
    );
    assert!(runs > 50_000, "{runs} runs");
}

#[test]
fn every_generated_code_verifies() {
    let (count, report) = on_big_stack(|| {
        let mut count = 0;
        let mut report = Vec::new();
        for (f, pattern, _) in fixture_pairs() {
            for one_byte in [false, true] {
                for code in codes(&pattern, flags(&f), one_byte) {
                    count += 1;
                    if let Err(bad) = verify(&code) {
                        report.push(format!(
                            "/{}/{f} (one-byte {one_byte}): {bad}\n{}",
                            corpus::escape(&pattern),
                            code.disassemble()
                        ));
                    }
                }
            }
        }
        (count, report)
    });
    assert!(count > 1000, "{count} codes");
    assert!(report.is_empty(), "{}", report.join("\n"));
}

/// A small valid code: `Load; CheckCharacter 'x'; Succeed`, with the fail target pushed.
fn small_code(one_byte: bool) -> Code<'static> {
    let mut g = BytecodeGenerator::new(one_byte, kept());
    let fail = g.new_label();
    let found = g.new_label();
    g.push_backtrack(fail);
    g.load_current_character(0, Some(fail), true, 1, None);
    g.check_character(u32::from(b'x'), Some(found));
    g.go_to(Some(fail));
    g.bind(found);
    g.write_current_position_to_register(0, 0);
    g.write_current_position_to_register(1, 1);
    g.succeed();
    g.bind(fail);
    g.fail();
    g.finish(2, 0, false)
}

/// The offset of the first `bc` in `code`.
fn find(code: &Code, bc: Bytecode) -> usize {
    code.bytecodes()
        .into_iter()
        .find(|&(_, b)| b == bc)
        .map(|(pc, _)| pc)
        .unwrap_or_else(|| panic!("no {}:\n{}", bc.name(), code.disassemble()))
}

fn with_bytes(code: &Code<'_>, bytes: Vec<u8>) -> Code<'static> {
    Code {
        bytes: bytes.into(),
        ..code.clone()
    }
}

#[test]
fn bad_code_is_refused() {
    let good = small_code(true);
    verify(&good).expect("the small code is valid");
    // No search loop: the code tests the unit at the start only.
    let ax = units("ax");
    assert_eq!(interpret_groups(&good, &ax, 1), Some(vec![Some((1, 2))]));
    assert_eq!(interpret_groups(&good, &ax, 0), None);

    let refused = |code: &Code, what: &str| {
        let bad = verify(code).expect_err(what);
        assert_eq!(bad.what, what, "{bad}");
    };
    // An opcode past the list, and Break.
    let mut bytes = good.bytes().to_vec();
    bytes[0] = 0xff;
    refused(&with_bytes(&good, bytes), "not a bytecode");
    let mut bytes = good.bytes().to_vec();
    bytes[0] = Bytecode::Break as u8;
    refused(&with_bytes(&good, bytes), "not a bytecode");
    // A jump into the middle of a bytecode.
    let pc = find(&good, Bytecode::CheckCharacter);
    let at = pc + Bytecode::CheckCharacter.operand_offset(1);
    let mut bytes = good.bytes().to_vec();
    let target = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) + 1;
    bytes[at..at + 4].copy_from_slice(&target.to_le_bytes());
    refused(
        &with_bytes(&good, bytes),
        "a jump into the middle of a bytecode",
    );
    // A jump out of the array.
    let mut bytes = good.bytes().to_vec();
    bytes[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    refused(&with_bytes(&good, bytes), "a jump out of the array");
    // A register at the count.
    let pc = find(&good, Bytecode::WriteCurrentPositionToRegister);
    let at = pc + Bytecode::WriteCurrentPositionToRegister.operand_offset(0);
    let mut bytes = good.bytes().to_vec();
    bytes[at..at + 2].copy_from_slice(&2u16.to_le_bytes());
    refused(&with_bytes(&good, bytes), "a register out of range");
    // Fewer registers than the captures need.
    refused(
        &Code {
            register_count: 1,
            ..good.clone()
        },
        "fewer registers than capture registers",
    );
    // A short table: the code ends inside a CheckBitInTable.
    let mut g = BytecodeGenerator::new(true, kept());
    let fail = g.new_label();
    g.push_backtrack(fail);
    g.load_current_character(0, Some(fail), true, 1, None);
    g.check_bit_in_table(&[1; 128], Some(fail));
    g.bind(fail);
    g.fail();
    let table = g.finish(2, 0, false);
    verify(&table).expect("the table code is valid");
    let pc = find(&table, Bytecode::CheckBitInTable);
    // The bytecode alone, cut 10 bytes in (no jump points past the cut).
    refused(
        &with_bytes(&table, table.bytes()[pc..pc + 10].to_vec()),
        "the bytecode does not fit in the array",
    );
    // The last bytecode falls through the end (the Backtrack the generator adds is cut).
    let mut g = BytecodeGenerator::new(true, kept());
    g.advance_current_position(1);
    let open_end = g.finish(2, 0, false);
    let pc = find(&open_end, Bytecode::Backtrack);
    refused(
        &with_bytes(&open_end, open_end.bytes()[..pc].to_vec()),
        "the last bytecode falls through the end",
    );
    // A 4-character load in two-byte code.
    let mut bytes = good.bytes().to_vec();
    let pc = find(&good, Bytecode::LoadCurrentCharacter);
    bytes[pc] = Bytecode::Load4CurrentChars as u8;
    let four = with_bytes(&good, bytes);
    verify(&four).expect("one-byte code may load 4");
    refused(
        &Code {
            one_byte: false,
            ..four
        },
        "a 4-character load in two-byte code",
    );
    // An empty clear, and no code at all.
    let mut g = BytecodeGenerator::new(true, kept());
    g.clear_registers(0, 1);
    g.succeed();
    let clear = g.finish(2, 0, false);
    verify(&clear).expect("a clear of 0..=1");
    let mut bytes = clear.bytes().to_vec();
    let from = Bytecode::ClearRegisters.operand_offset(0);
    let to = Bytecode::ClearRegisters.operand_offset(1);
    bytes[from..from + 2].copy_from_slice(&1u16.to_le_bytes());
    bytes[to..to + 2].copy_from_slice(&0u16.to_le_bytes());
    refused(
        &with_bytes(&clear, bytes),
        "a clear of an empty register range",
    );
    refused(&with_bytes(&good, Vec::new()), "no bytecode");
    // \s is a special class only in one-byte code; \S never.
    for (one_byte, set, ok) in [
        (
            true,
            crate::bytecode::StandardCharacterSet::Whitespace,
            true,
        ),
        (
            false,
            crate::bytecode::StandardCharacterSet::Whitespace,
            false,
        ),
        (
            true,
            crate::bytecode::StandardCharacterSet::NotWhitespace,
            false,
        ),
    ] {
        let mut g = BytecodeGenerator::new(one_byte, kept());
        let fail = g.new_label();
        g.push_backtrack(fail);
        g.load_current_character(0, Some(fail), true, 1, None);
        // Written by hand: the generator asserts the set is one it may use.
        let pc = g.bytes().len();
        g.check_character(0, Some(fail));
        g.succeed();
        g.bind(fail);
        g.fail();
        let code = g.finish(2, 0, false);
        let mut bytes = code.bytes().to_vec();
        bytes[pc] = Bytecode::CheckSpecialClassRanges as u8;
        bytes[pc + Bytecode::CheckSpecialClassRanges.operand_offset(0)] = set as u8;
        let code = with_bytes(&code, bytes);
        if ok {
            verify(&code).expect("a set the interpreter tests");
        } else {
            refused(&code, "a standard set the interpreter does not test");
        }
    }
}

#[test]
fn stack_cap() {
    assert_eq!(interpreter::MAX_ENTRIES, 16_777_216);
    for one_byte in [false, true] {
        let code = code_of("(a)*b", "", one_byte);
        let subject = units(&"a".repeat(100));
        let small = Limits { stack_entries: 64 };
        let (outcome, _) = interpret(&code, &subject, 0, small, &mut never);
        assert_eq!(outcome, Outcome::StackOverflow);
        let (outcome, _) = interpret(&code, &subject, 0, Limits::default(), &mut never);
        assert_eq!(outcome, Outcome::NoMatch);
        // With a b the same cap still overflows: the stack grows before the b is seen.
        let mut with_b = subject.clone();
        with_b.push(u16::from(b'b'));
        let (outcome, _) = interpret(&code, &with_b, 0, small, &mut never);
        assert_eq!(outcome, Outcome::StackOverflow);
        let (outcome, registers) = interpret(&code, &with_b, 0, Limits::default(), &mut never);
        assert_eq!(outcome, Outcome::Match);
        assert_eq!(spans(&registers, 1), vec![Some((0, 101)), Some((99, 100))]);
    }
}

/// The smallest stack cap with which `/(a)*b/` runs on `n` units `a` without an overflow.
fn least_cap(code: &Code, n: usize) -> usize {
    let subject = units(&"a".repeat(n));
    let fits = |cap: usize| {
        let limits = Limits { stack_entries: cap };
        let (end, registers) = interpret(code, &subject, 0, limits, &mut never);
        assert_hot_is_the_same(code, &subject, 0, limits, (end, &registers));
        end != Outcome::StackOverflow
    };
    let (mut lo, mut hi) = (0usize, 64 * n + 64);
    assert!(fits(hi));
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if fits(mid) { hi = mid } else { lo = mid }
    }
    hi
}

/// The stack entries one turn of the `(a)*` loop pushes (the VM test of the RangeError picks
/// its subject length from this count).
#[test]
fn pushes_per_loop_turn() {
    for one_byte in [false, true] {
        let code = code_of("(a)*b", "", one_byte);
        let caps: Vec<usize> = [50, 100, 150]
            .iter()
            .map(|&n| least_cap(&code, n))
            .collect();
        let per_turn = (caps[1] - caps[0]) / 50;
        assert_eq!(caps[1] - caps[0], caps[2] - caps[1], "{caps:?}");
        assert!((caps[1] - caps[0]).is_multiple_of(50), "{caps:?}");
        println!(
            "/(a)*b/ one-byte {one_byte}: {per_turn} entries per loop turn, {} at 50 units",
            caps[0]
        );
        assert!((1..=8).contains(&per_turn), "{per_turn}");
    }
}

#[test]
fn poll_rules() {
    // One poll before the search: a true at the first call stops the run before a step.
    let code = code_of("a", "", true);
    let mut calls = 0;
    let (outcome, _) = interpret(&code, &units("a"), 0, Limits::default(), &mut || {
        calls += 1;
        true
    });
    assert_eq!((outcome, calls), (Outcome::Interrupted, 1));
    let mut calls = 0;
    let (outcome, _) = interpret(&code, &units("a"), 0, Limits::default(), &mut || {
        calls += 1;
        false
    });
    assert_eq!((outcome, calls), (Outcome::Match, 1));

    // A backtracking blow-up polls, and a true at call N ends it at call N.
    for one_byte in [false, true] {
        let code = code_of("(a+)+b", "", one_byte);
        let subject = units(&"a".repeat(40));
        for n in [2, 5] {
            let mut calls = 0;
            let (outcome, _) = interpret(&code, &subject, 0, Limits::default(), &mut || {
                calls += 1;
                calls == n
            });
            assert_eq!((outcome, calls), (Outcome::Interrupted, n));
        }
    }

    // A loop with no backtrack polls through its jump back: one tick per turn. (The
    // register that counts the turns keeps the loop from the fused forms of `skip`, which do not
    // go round.)
    let mut g = BytecodeGenerator::new(true, kept());
    let top = g.new_label();
    let done = g.new_label();
    let fail = g.new_label();
    g.push_backtrack(fail);
    g.bind(top);
    g.check_position(0, Some(done));
    g.advance_register(0, 1);
    g.advance_current_position(1);
    g.go_to(Some(top));
    g.bind(done);
    g.write_current_position_to_register(1, 0);
    g.set_register(0, 0);
    g.succeed();
    g.bind(fail);
    g.fail();
    let walk = g.finish(2, 0, false);
    verify(&walk).expect("valid");
    let n = 5 * interpreter::POLL_INTERVAL as usize + 10;
    let subject = vec![u16::from(b'a'); n];
    let mut calls = 0;
    let (outcome, registers) = interpret(&walk, &subject, 0, Limits::default(), &mut || {
        calls += 1;
        false
    });
    assert_eq!(outcome, Outcome::Match);
    assert_eq!(spans(&registers, 0), vec![Some((0, n))]);
    assert_eq!(calls, 1 + 5, "the entry poll and one per interval");

    // A SkipUntil* scan polls once per SCAN_POLL_UNITS units.
    let code = code_of("x", "", true);
    assert!(has_scan(&code), "{}", code.disassemble());
    let n = 3 * interpreter::SCAN_POLL_UNITS as usize + 100;
    let subject = vec![u16::from(b'a'); n];
    let mut calls = 0;
    let (outcome, _) = interpret(&code, &subject, 0, Limits::default(), &mut || {
        calls += 1;
        false
    });
    assert_eq!(outcome, Outcome::NoMatch);
    assert!(calls >= 2, "{calls} polls");
    let mut calls = 0;
    let (outcome, _) = interpret(&code, &subject, 0, Limits::default(), &mut || {
        calls += 1;
        calls == 2
    });
    assert_eq!((outcome, calls), (Outcome::Interrupted, 2));

    // So does the skip of a fused loop, with one set and with two.
    let code = code_of("^a+", "", true);
    let subject = vec![u16::from(b'a'); n];
    let mut calls = 0;
    let (got, _) = interpret(&code, &subject, 0, Limits::default(), &mut || {
        calls += 1;
        false
    });
    assert_eq!((got, calls), (Outcome::Match, 1 + 3), "the entry, and 3");
    let mut calls = 0;
    let (got, _) = interpret(&code, &subject, 0, Limits::default(), &mut || {
        calls += 1;
        calls == 2
    });
    assert_eq!((got, calls), (Outcome::Interrupted, 2));
    // A set with no unit in it: no stop.
    let set = crate::simd::scan::UnitSet {
        low: [0; 32],
        above_mask: 0,
        above: 1,
    };
    for second in [None, Some((&subject[..], &set))] {
        for stop_at in [1, 3, 4] {
            let mut calls = 0;
            let got = interpreter::skip_far(&subject[..], &set, second, &mut || {
                calls += 1;
                calls == stop_at
            });
            assert_eq!(got, (stop_at == 4).then_some(n));
            assert_eq!(calls, stop_at.min(3));
        }
    }
}

#[test]
fn anchored_at_end() {
    for (pattern, f, expected) in [
        ("a$", "", Some(1)),
        ("(?:a|bc)$", "", Some(2)),
        ("(?:a$|bc$)", "", Some(2)),
        ("(a)$", "g", Some(1)),
        ("^a$", "", None),
        ("a$", "y", None),
        ("a{2000}$", "", None),
        ("a{1023}$", "", Some(1023)),
        ("a{1024}$", "", None),
        ("a*$", "", None),
        ("a$", "m", None),
        ("a(?=$)", "", None),
        ("a$b?", "", None),
        ("a$(?:)", "", Some(1)),
    ] {
        for one_byte in [false, true] {
            let program = program_of(pattern, f, one_byte);
            assert_eq!(program.position_from_end(), expected, "/{pattern}/{f}");
        }
    }
    // Where the start fixture names an end-anchored start (a test input; any value up to the
    // longest match gives node's result), the tree finds the pattern end-anchored, with a
    // longest match at least that value. The tree's value is V8's: `/\udc00$/u` gives 2 (V8
    // makes a lone surrogate of Unicode mode a class with no one-code-point flag), where the
    // fixture runs 1.
    let mut named = 0;
    for row in start_rows(include_str!("../tests/bytecode_start.txt")) {
        let Some(from_end) = row.from_end else {
            continue;
        };
        named += 1;
        let parsed = parse(&row.pattern, flags(&row.flags), kept()).expect("parses");
        let options = CompileOptions::for_source(false, row.pattern.len());
        let program = compile(&parsed, flags(&row.flags), options, kept()).expect("compiles");
        assert!(
            program.position_from_end().is_some_and(|v| v >= from_end),
            "/{}/{}: {:?}, fixture {from_end}",
            corpus::escape(&row.pattern),
            row.flags,
            program.position_from_end()
        );
    }
    assert!(named > 5, "{named} fixture rows with an end-anchored start");
}

/// One exec through the API, with no interrupt.
fn regex_exec(re: &Regex, subject: &[u16], one_byte: bool, start: usize, quick: bool) -> Groups {
    let mut out = Vec::new();
    let mut scratch = Scratch::default();
    let s = latin1_or_not(subject, one_byte);
    let subject = match &s {
        Some(bytes) => Subject::Latin1(bytes),
        None => Subject::Utf16(subject),
    };
    match re.exec_with(subject, start, &mut out, &mut scratch, &mut never, quick) {
        Outcome::Match => Some(out),
        Outcome::NoMatch => {
            assert!(out.is_empty());
            None
        }
        other => panic!("outcome {other:?}"),
    }
}

fn latin1_or_not(subject: &[u16], one_byte: bool) -> Option<Vec<u8>> {
    one_byte.then(|| latin1(subject))
}

#[test]
fn regex_matches_node() {
    let (runs, report) = on_big_stack(|| {
        let mut runs = 0;
        let mut report = Vec::new();
        let mut check = |f: &str, pattern: &[u16], subject: &[u16], start: usize, node: &Groups| {
            let re = Regex::new(pattern, flags(f)).expect("the fixture compiles");
            for one_byte in [false, true] {
                if one_byte && !is_latin1(subject) {
                    continue;
                }
                runs += 1;
                let got = regex_exec(&re, subject, one_byte, start, true);
                if got != *node {
                    report.push(format!(
                        "/{}/{f} on \"{}\" from {start} (one-byte {one_byte}): got {got:?}, \
                         node {node:?}",
                        corpus::escape(pattern),
                        corpus::escape(subject)
                    ));
                }
            }
        };
        for row in rows(include_str!("../tests/compiler_exec.txt")) {
            check(&row.flags, &row.pattern, &row.subject, 0, &row.expected);
        }
        for row in start_rows(include_str!("../tests/bytecode_start.txt")) {
            for (start, node) in &row.runs {
                check(&row.flags, &row.pattern, &row.subject, *start, node);
            }
        }
        (runs, report)
    });
    assert!(
        report.is_empty(),
        "{} differences:\n{}",
        report.len(),
        report.join("\n")
    );
    assert!(runs > 2000, "{runs} runs");
}

#[test]
fn quick_reject_keeps_results() {
    let (runs, rejected, report) = on_big_stack(|| {
        let (mut runs, mut rejected) = (0usize, 0usize);
        let mut report = Vec::new();
        for (f, pattern, fixture_subjects) in fixture_pairs() {
            let re = Regex::new(&pattern, flags(&f)).expect("the fixture compiles");
            let filters = compile(
                &parse(&pattern, flags(&f), kept()).expect("parses"),
                flags(&f),
                CompileOptions::for_source(true, pattern.len()),
                kept(),
            )
            .expect("compiles")
            .quick_check_filters();
            let mut subjects = oracle_subjects(&pattern);
            subjects.extend(fixture_subjects);
            for subject in subjects.iter().filter(|s| is_latin1(s)) {
                for start in 0..=subject.len() {
                    runs += 1;
                    let on = regex_exec(&re, subject, true, start, true);
                    let off = regex_exec(&re, subject, true, start, false);
                    if on != off {
                        report.push(format!(
                            "/{}/{f} on \"{}\" from {start}: filters on {on:?}, off {off:?}",
                            corpus::escape(&pattern),
                            corpus::escape(subject)
                        ));
                    }
                    if quick_check_rejects(&filters, &latin1(subject), start) {
                        rejected += 1;
                    }
                }
            }
        }
        (runs, rejected, report)
    });
    assert!(report.is_empty(), "{}", report.join("\n"));
    assert!(runs > 10_000, "{runs} runs");
    // The filters are live: some starts are rejected without a run.
    assert!(rejected > 100, "{rejected} starts rejected");
}

#[test]
fn regex_api() {
    let re = Regex::new(&units("$"), Flags::empty()).expect("compiles");
    assert!(!re.has_code(true) && !re.has_code(false));
    let ab = units("ab");
    // start > length: no match, and still one poll.
    let mut out = vec![Some((9, 9))];
    let mut scratch = Scratch::default();
    let mut calls = 0;
    let outcome = re.exec(Subject::Utf16(&ab), 3, &mut out, &mut scratch, &mut || {
        calls += 1;
        false
    });
    assert_eq!((outcome, calls), (Outcome::NoMatch, 1));
    assert!(out.is_empty());
    assert!(!re.has_code(false), "no code for an exec past the end");
    // start == length runs.
    let outcome = re.exec(Subject::Utf16(&ab), 2, &mut out, &mut scratch, &mut never);
    assert_eq!(outcome, Outcome::Match);
    assert_eq!(out, vec![Some((2, 2))]);
    // Only the form that ran has code.
    assert!(re.has_code(false) && !re.has_code(true));
    let outcome = re.exec(
        Subject::Latin1(b"ab"),
        0,
        &mut out,
        &mut scratch,
        &mut never,
    );
    assert_eq!(outcome, Outcome::Match);
    assert_eq!(out, vec![Some((2, 2))]);
    assert!(re.has_code(true));
    assert!(re.code(true).expect("code").one_byte());
    assert!(!re.code(false).expect("code").one_byte());

    // Too many registers: refused at creation, as RX0 refuses it.
    let mut p = "(a)".repeat(MAX_CAPTURES as usize);
    p.push_str("(?=a)");
    assert_eq!(
        Regex::new(&units(&p), Flags::empty()).map(|_| ()),
        Err(Error::TooLarge)
    );
    assert_eq!(
        Regex::new(&units("a**"), Flags::empty()).map(|_| ()),
        Err(Error::NothingToRepeat)
    );

    // Groups, names, and an unset group.
    let re = Regex::new(&units("(?<x>a)|(?<y>b)"), Flags::empty()).expect("compiles");
    assert_eq!(re.capture_count(), 2);
    assert_eq!(re.named_captures(), &[(units("x"), 1), (units("y"), 2)][..]);
    let outcome = re.exec(
        Subject::Latin1(b"cb"),
        0,
        &mut out,
        &mut scratch,
        &mut never,
    );
    assert_eq!(outcome, Outcome::Match);
    assert_eq!(out, vec![Some((1, 2)), None, Some((1, 2))]);

    // A deep backtrack stack is not kept after the exec (sticky: one attempt, no search).
    let re = Regex::new(&units("(a)*b"), Flags::STICKY).expect("compiles");
    let subject = vec![b'a'; 200_000];
    let outcome = re.exec(
        Subject::Latin1(&subject),
        0,
        &mut out,
        &mut scratch,
        &mut never,
    );
    assert_eq!(outcome, Outcome::NoMatch);
    assert!(
        scratch.stack_bytes() <= interpreter::KEEP_BYTES,
        "{} bytes kept",
        scratch.stack_bytes()
    );

    // An interrupt during the run.
    let re = Regex::new(&units("(a+)+b"), Flags::empty()).expect("compiles");
    let subject = vec![b'a'; 40];
    let mut calls = 0;
    let outcome = re.exec(
        Subject::Latin1(&subject),
        0,
        &mut out,
        &mut scratch,
        &mut || {
            calls += 1;
            calls == 3
        },
    );
    assert_eq!((outcome, calls), (Outcome::Interrupted, 3));
    assert!(out.is_empty());
}

/// `new` keeps no node graph: the code each form gets at its first exec is a fresh compile
/// and assemble of that form with the subject as the sample, whichever form runs first.
#[test]
fn regex_code_is_a_fresh_build() {
    let (checks, report) = on_big_stack(|| {
        let mut checks = 0usize;
        let mut report = Vec::new();
        let mut out = Vec::new();
        let mut scratch = Scratch::default();
        for (f, pattern, subjects) in fixture_pairs() {
            let arena = &Arena::new();
            let parsed = parse(&pattern, flags(&f), arena).expect("the fixture parses");
            let subject = &subjects[0];
            let fresh = |one_byte: bool| -> Option<Code<'_>> {
                let options = CompileOptions::for_source(one_byte, pattern.len());
                let program = compile(&parsed, flags(&f), options, arena).ok()?;
                let frequencies = if one_byte {
                    FrequencyCollator::from_latin1(&latin1(subject))
                } else {
                    FrequencyCollator::from_subject(subject)
                };
                let options = AssembleOptions {
                    peephole: true,
                    position_from_end: program.position_from_end(),
                };
                let code = program.assemble(&frequencies, options).ok()?;
                verify(&code).is_ok().then_some(code)
            };
            let orders: &[&[bool]] = if is_latin1(subject) {
                &[&[true, false], &[false, true]]
            } else {
                &[&[false]]
            };
            for order in orders {
                let re = Regex::new(&pattern, flags(&f)).expect("the fixture compiles");
                for &one_byte in *order {
                    let bytes = latin1_or_not(subject, one_byte);
                    let s = match &bytes {
                        Some(b) => Subject::Latin1(b),
                        None => Subject::Utf16(subject),
                    };
                    // With no shortcut: a plain text pattern makes no code of itself.
                    re.exec_with(s, 0, &mut out, &mut scratch, &mut never, false);
                    checks += 1;
                    if re.code(one_byte) != fresh(one_byte).as_ref() {
                        report.push(format!(
                            "/{}/{f} on \"{}\" (one-byte {one_byte}, order {order:?})",
                            corpus::escape(&pattern),
                            corpus::escape(subject)
                        ));
                    }
                }
            }
        }
        (checks, report)
    });
    assert!(report.is_empty(), "{}", report.join("\n"));
    assert!(checks > 800, "{checks} checks");
}

/// The interpreter against the runner on every test262 pair, both forms, peephole off and
/// on, every start. Each pair has a time limit ([`PAIR_LIMIT`], [`guarded`]).
#[test]
#[ignore = "needs third_party/test262 (scripts/sync-test262.sh); run with --ignored"]
fn interpreter_matches_the_runner_on_the_test262_pairs() {
    let ((pairs, runs, skipped, report), longest) = guarded(PAIR_LIMIT, |progress| {
        let (pairs, _) = corpus::test262_pairs();
        let (mut runs, mut skipped) = (0usize, 0usize);
        let mut report = Vec::new();
        for pair in &pairs {
            progress.start(|| {
                format!(
                    "/{}/{}",
                    corpus::escape(&pair.pattern),
                    corpus::escape(&pair.flags)
                )
            });
            let Some(f) = Flags::parse(&pair.flags) else {
                continue;
            };
            let arena = &Arena::new();
            let Ok(pattern) = parse(&pair.pattern, f, arena) else {
                continue;
            };
            let subjects = oracle_subjects(&pair.pattern);
            for one_byte in [false, true] {
                let options = CompileOptions::for_source(one_byte, pair.pattern.len());
                let Ok(program) = compile(&pattern, f, options, arena) else {
                    skipped += 1;
                    continue;
                };
                for peephole in [false, true] {
                    let options = AssembleOptions {
                        peephole,
                        position_from_end: program.position_from_end(),
                    };
                    let Ok(code) = program.assemble(&FrequencyCollator::default(), options) else {
                        skipped += 1;
                        continue;
                    };
                    if let Err(bad) = verify(&code) {
                        report.push(format!(
                            "/{}/{}: {bad}",
                            corpus::escape(&pair.pattern),
                            corpus::escape(&pair.flags)
                        ));
                        continue;
                    }
                    for subject in &subjects {
                        if one_byte && !is_latin1(subject) {
                            continue;
                        }
                        for start in 0..=subject.len() {
                            let Ok(expected) = runner::exec_at(&code, subject, start, RUN_STEPS)
                            else {
                                skipped += 1;
                                continue;
                            };
                            runs += 1;
                            let got = interpret_groups(&code, subject, start);
                            if got != expected {
                                report.push(format!(
                                    "/{}/{} on \"{}\" from {start} (one-byte {one_byte}, \
                                     peephole {peephole}): got {got:?}, runner {expected:?}",
                                    corpus::escape(&pair.pattern),
                                    corpus::escape(&pair.flags),
                                    corpus::escape(subject)
                                ));
                            }
                        }
                    }
                }
            }
        }
        (pairs.len(), runs, skipped, report)
    });
    println!(
        "pairs {pairs}, runs {runs}, skipped (compile error or out of steps) {skipped}, \
         differences {}, longest pair about {} ms (limit {} s)",
        report.len(),
        longest.as_millis(),
        PAIR_LIMIT.as_secs()
    );
    assert!(runs > 100_000, "{runs} runs");
    assert!(
        report.is_empty(),
        "{} differences:\n{}",
        report.len(),
        report.join("\n")
    );
}

#[test]
fn the_operand_reader_reads_what_the_generator_writes() {
    // A negative offset, a full 32-bit mask and a high register number survive the trip.
    let mut g = BytecodeGenerator::new(true, kept());
    let fail = g.new_label();
    g.push_backtrack(fail);
    g.advance_register(300, -7);
    g.check_not_character_after_and(0x41, 0xffff_ffdf, Some(fail));
    g.bind(fail);
    g.fail();
    let code = g.finish(301, 0, false);
    let pc = find(&code, Bytecode::AdvanceRegister);
    assert_eq!(operand(code.bytes(), pc, Bytecode::AdvanceRegister, 0), 300);
    assert_eq!(operand(code.bytes(), pc, Bytecode::AdvanceRegister, 1), -7);
    let pc = find(&code, Bytecode::CheckNotCharacterAfterAnd);
    assert_eq!(
        operand(code.bytes(), pc, Bytecode::CheckNotCharacterAfterAnd, 1),
        0xffff_ffdf
    );
    verify(&code).expect("valid");
}

/// The wall-clock limit of one test262 pair in
/// `interpreter_matches_the_runner_on_the_test262_pairs` (its code builds, and every subject and
/// start in both forms, peephole off and on). A pair past it fails the test, so a code build
/// (it polls nowhere) or a run that does not end cannot hang the job: the VM queue and a CI step
/// have no limit per test.
const PAIR_LIMIT: std::time::Duration =
    std::time::Duration::from_secs(if cfg!(debug_assertions) { 120 } else { 30 });

/// The case that a [`guarded`] run is on: how many cases started, and the label of the last.
pub(crate) struct Progress {
    started: std::sync::atomic::AtomicUsize,
    label: std::sync::Mutex<String>,
}

impl Progress {
    /// A new case starts (`label` names it in the failure text).
    pub(crate) fn start(&self, label: impl FnOnce() -> String) {
        *self.label.lock().expect("the label") = label();
        self.started
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Runs `f` on a thread with the walk stack, and fails the test when one case (from one
/// [`Progress::start`] to the next, or to the end) runs longer than `limit`: the thread is
/// left behind and the test panics, naming the case. Returns the value of `f` and about the
/// longest case time (read every 200 ms).
pub(crate) fn guarded<T: Send + 'static>(
    limit: std::time::Duration,
    f: impl FnOnce(&Progress) -> T + Send + 'static,
) -> (T, std::time::Duration) {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::{Duration, Instant};
    let progress = Arc::new(Progress {
        started: std::sync::atomic::AtomicUsize::new(0),
        label: std::sync::Mutex::new(String::new()),
    });
    let (tx, rx) = channel();
    let p = Arc::clone(&progress);
    let worker = std::thread::Builder::new()
        .stack_size(crate::tests_compiler::WALK_STACK)
        .spawn(move || {
            let _ = tx.send(f(&p));
        })
        .expect("spawn");
    let (mut seen, mut since, mut longest) = (0usize, Instant::now(), Duration::ZERO);
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(v) => {
                worker.join().expect("the guarded thread");
                return (v, longest.max(since.elapsed()));
            }
            Err(RecvTimeoutError::Disconnected) => panic!(
                "the guarded thread panicked in case {seen} ({})",
                progress.label.lock().map(|l| l.clone()).unwrap_or_default()
            ),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let now = progress.started.load(Ordering::SeqCst);
        if now != seen {
            longest = longest.max(since.elapsed());
            (seen, since) = (now, Instant::now());
        } else if since.elapsed() > limit {
            panic!(
                "case {seen} ({}) ran for more than {} s",
                progress.label.lock().map(|l| l.clone()).unwrap_or_default(),
                limit.as_secs()
            );
        }
    }
}

/// Builds a fused `SkipUntil*` bytecode that checks `current_char` at both `on_match` and
/// `on_no_match` (verifying `FLAG_LOADS_CC`), returning `Match` iff `current_char` equals
/// `expect_match_cc` on match (with capture 0 = `[current, current]`) or `expect_nomatch_cc` on
/// no-match (with capture 0 = `[current, current + 1]`? No, capture 0 = `[0, current]` vs `[1, current]`).
fn make_skip_test_code(
    one_byte: bool,
    cp_offset: i32,
    advance_by: i32,
    bounds_check_offset: Option<i32>,
    expect_match_cc: Option<u32>,
    expect_nomatch_cc: Option<u32>,
    kind: &str,
) -> Code<'static> {
    let mut g = BytecodeGenerator::new(one_byte, kept());
    let top = g.new_label();
    let on_match = g.new_label();
    let on_no_match = g.new_label();
    let fail = g.new_label();

    let mut table = [0u8; 128];
    for b in *b"xyz" {
        table[usize::from(b)] = 1;
    }
    let mut keep_table = [0u8; 128];
    for b in *b"abc" {
        keep_table[usize::from(b)] = 1;
    }

    g.push_backtrack(fail);
    g.bind(top);
    g.load_current_character(cp_offset, Some(on_no_match), true, 1, bounds_check_offset);
    match kind {
        "char" => {
            g.check_character(u32::from(b'x'), Some(on_match));
            g.advance_current_position(advance_by);
            g.go_to(Some(top));
        }
        "char_and" => {
            // Matches 'x' (0x78) or 'X' (0x58) via mask 0xDF -> 0x58
            g.check_character_after_and(0x58, 0xDF, Some(on_match));
            g.advance_current_position(advance_by);
            g.go_to(Some(top));
        }
        "char_or" => {
            g.check_character(u32::from(b'x'), Some(on_match));
            g.check_character(u32::from(b'y'), Some(on_match));
            g.advance_current_position(advance_by);
            g.go_to(Some(top));
        }
        "bit_table" => {
            g.check_bit_in_table(&table, Some(on_match));
            g.advance_current_position(advance_by);
            g.go_to(Some(top));
        }
        "gt_or_not_bit" => {
            // Skip while <= 0x7F and in keep_table {'a','b','c'}.
            let cont = g.new_label();
            let hit = g.new_label();
            g.check_character_gt(0x7F, Some(hit));
            g.check_bit_in_table(&keep_table, Some(cont));
            g.go_to(Some(hit));
            g.bind(cont);
            g.advance_current_position(advance_by);
            g.go_to(Some(top));
            g.bind(hit);
            g.go_to(Some(on_match));
        }
        other => panic!("unknown kind {other}"),
    }

    g.bind(on_match);
    if let Some(cc) = expect_match_cc {
        g.check_not_character(cc, Some(fail));
    }
    g.set_register(0, 1);
    g.write_current_position_to_register(1, 0);
    g.succeed();

    g.bind(on_no_match);
    if let Some(cc) = expect_nomatch_cc {
        g.check_not_character(cc, Some(fail));
    }
    g.set_register(0, 0);
    g.write_current_position_to_register(1, 0);
    g.succeed();

    g.bind(fail);
    g.fail();

    let code = g.finish(2, 0, true);
    verify(&code).expect("valid");
    code
}

#[test]
fn skip_until_cross_64kib_poll_counts_and_loads_cc() {
    let chunk = interpreter::SCAN_POLL_UNITS as usize;
    assert_eq!(chunk, 65_536);

    let cases: [(&str, Bytecode, u16, u16); 5] = [
        (
            "char",
            Bytecode::SkipUntilChar,
            u16::from(b'a'),
            u16::from(b'x'),
        ),
        (
            "char_and",
            Bytecode::SkipUntilCharAnd,
            u16::from(b'a'),
            u16::from(b'x'),
        ),
        (
            "char_or",
            Bytecode::SkipUntilCharOrChar,
            u16::from(b'a'),
            u16::from(b'y'),
        ),
        (
            "bit_table",
            Bytecode::SkipUntilBitInTable,
            u16::from(b'a'),
            u16::from(b'z'),
        ),
        (
            "gt_or_not_bit",
            Bytecode::SkipUntilGtOrNotBitInTable,
            u16::from(b'a'),
            u16::from(b'z'),
        ),
    ];

    for one_byte in [true, false] {
        for (kind, expected_bc, miss_ch, hit_ch) in cases {
            let code = make_skip_test_code(
                one_byte,
                0,
                1,
                None,
                Some(u32::from(hit_ch)),
                Some(u32::from(b'b')),
                kind,
            );
            assert!(
                code.bytecodes().iter().any(|&(_, b)| b == expected_bc),
                "expected {} for {kind} (one_byte={one_byte}):\n{}",
                expected_bc.name(),
                code.disassemble()
            );

            // 1. Exact no-match poll counts at 65_535, 65_536, 65_537, 131_072 (+ FLAG_LOADS_CC last unit = 'b').
            for (len, want_polls) in [
                (chunk - 1, 1usize),
                (chunk, 2),
                (chunk + 1, 2),
                (2 * chunk, 3),
            ] {
                let mut subject = vec![miss_ch; len];
                subject[len - 1] = u16::from(b'b'); // still a miss, proves last unit loaded into current_char!
                let mut calls = 0usize;
                let (outcome, regs) = interpret(&code, &subject, 0, Limits::default(), &mut || {
                    calls += 1;
                    false
                });
                assert_eq!(
                    (outcome, calls, regs[0], regs[1]),
                    (Outcome::Match, want_polls, 0, len as i32),
                    "{kind} one_byte={one_byte} no-match len={len}"
                );
            }

            // 2. Interrupt fires at exact poll #2 on len == 65_536 and poll #3 on len == 131_072.
            for (len, stop_at) in [(chunk, 2usize), (2 * chunk, 3)] {
                let subject = vec![miss_ch; len];
                let mut calls = 0usize;
                let (outcome, _) = interpret(&code, &subject, 0, Limits::default(), &mut || {
                    calls += 1;
                    calls == stop_at
                });
                assert_eq!(
                    (outcome, calls),
                    (Outcome::Interrupted, stop_at),
                    "{kind} one_byte={one_byte} interrupt len={len}"
                );
            }

            // 3. Match at offset 65_535 (65,536th unit): 0 scan polls (total 1), raw `hit_ch` in current_char.
            let mut s1 = vec![miss_ch; chunk];
            s1[chunk - 1] = hit_ch;
            let mut calls = 0usize;
            let (outcome, regs) = interpret(&code, &s1, 0, Limits::default(), &mut || {
                calls += 1;
                false
            });
            assert_eq!(
                (outcome, calls, regs[0], regs[1]),
                (Outcome::Match, 1, 1, (chunk - 1) as i32),
                "{kind} one_byte={one_byte} match at 65535"
            );

            // 4. Match at offset 65_536 (65,537th unit): 1 scan poll (total 2), and interrupt at poll #2
            //    stops BEFORE seeing the match.
            let mut s2 = vec![miss_ch; chunk + 1];
            s2[chunk] = hit_ch;
            let mut calls = 0usize;
            let (outcome, regs) = interpret(&code, &s2, 0, Limits::default(), &mut || {
                calls += 1;
                false
            });
            assert_eq!(
                (outcome, calls, regs[0], regs[1]),
                (Outcome::Match, 2, 1, chunk as i32),
                "{kind} one_byte={one_byte} match at 65536"
            );
            let mut calls = 0usize;
            let (outcome, _) = interpret(&code, &s2, 0, Limits::default(), &mut || {
                calls += 1;
                calls == 2
            });
            assert_eq!(
                (outcome, calls),
                (Outcome::Interrupted, 2),
                "{kind} one_byte={one_byte} interrupt before match at 65536"
            );

            // 5. Zero-step no-match preserves pre-existing current_char ('\n' at start == 0).
            let code0 =
                make_skip_test_code(one_byte, 0, 1, None, None, Some(u32::from(b'\n')), kind);
            let (outcome, regs) = interpret(&code0, &[], 0, Limits::default(), &mut never);
            assert_eq!(
                (outcome, regs[0], regs[1]),
                (Outcome::Match, 0, 0),
                "{kind} one_byte={one_byte} zero-step preserves current_char"
            );
        }

        // 6. Strided SkipUntilBitInTable (advance_by = 3): exact poll counts & FLAG_LOADS_CC.
        let strided = make_skip_test_code(
            one_byte,
            2,
            3,
            Some(2),
            Some(u32::from(b'z')),
            Some(u32::from(b'b')),
            "bit_table",
        );
        assert!(
            strided
                .bytecodes()
                .iter()
                .any(|&(_, b)| b == Bytecode::SkipUntilBitInTable)
        );
        for (steps, want_polls) in [(chunk - 1, 1usize), (chunk, 2), (chunk + 1, 2)] {
            let len = steps * 3;
            let mut subject = vec![u16::from(b'a'); len];
            subject[len - 1] = u16::from(b'b'); // last read index = 2 + (steps - 1) * 3 = len - 1
            let mut calls = 0usize;
            let (outcome, regs) = interpret(&strided, &subject, 0, Limits::default(), &mut || {
                calls += 1;
                false
            });
            assert_eq!(
                (outcome, calls, regs[0], regs[1]),
                (Outcome::Match, want_polls, 0, len as i32),
                "strided one_byte={one_byte} no-match steps={steps}"
            );
        }
        // Strided match at step 65_535 (0 scan polls) vs step 65_536 (1 scan poll).
        let mut s = vec![u16::from(b'a'); (chunk + 1) * 3];
        s[(chunk - 1) * 3 + 2] = u16::from(b'z');
        let mut calls = 0usize;
        let (outcome, regs) = interpret(&strided, &s, 0, Limits::default(), &mut || {
            calls += 1;
            false
        });
        assert_eq!(
            (outcome, calls, regs[0], regs[1]),
            (Outcome::Match, 1, 1, ((chunk - 1) * 3) as i32),
            "strided match at step 65535"
        );
        s[(chunk - 1) * 3 + 2] = u16::from(b'a');
        s[chunk * 3 + 2] = u16::from(b'z');
        let mut calls = 0usize;
        let (outcome, regs) = interpret(&strided, &s, 0, Limits::default(), &mut || {
            calls += 1;
            false
        });
        assert_eq!(
            (outcome, calls, regs[0], regs[1]),
            (Outcome::Match, 2, 1, (chunk * 3) as i32),
            "strided match at step 65536"
        );

        // 7. Fallback for advance_by <= 0 (advance_by = 0 infinite loop interrupts at poll #2;
        //    advance_by = -1 scans backward).
        let loop0 = make_skip_test_code(one_byte, 0, 0, None, None, None, "char");
        let mut calls = 0usize;
        let (outcome, _) = interpret(&loop0, &units("aaaa"), 0, Limits::default(), &mut || {
            calls += 1;
            calls == 2
        });
        assert_eq!((outcome, calls), (Outcome::Interrupted, 2));

        let back = make_skip_test_code(one_byte, 0, -1, None, Some(u32::from(b'x')), None, "char");
        let (outcome, regs) = interpret(&back, &units("axaaa"), 4, Limits::default(), &mut never);
        assert_eq!((outcome, regs[0], regs[1]), (Outcome::Match, 1, 1));
    }

    // 8. SkipUntilOneOfMasked3 (both bc0_adv = 1 SIMD and bc0_adv = 3 strided):
    //    verify exact persistent `scanned` poll count across bc0 + bc3 loop!
    for bc0_adv in [1i32, 3] {
        let mut g = BytecodeGenerator::new(true, kept());
        let bc0 = g.new_label();
        let bc1 = g.new_label();
        let bc3 = g.new_label();
        let bc4 = g.new_label();
        let m1 = g.new_label();
        let m2 = g.new_label();
        let fail = g.new_label();
        let mut tbl = [0u8; 128];
        tbl[usize::from(b'a')] = 1;
        tbl[usize::from(b'b')] = 1;
        tbl[usize::from(b'c')] = 1;

        let c_aaaa = u32::from_le_bytes(*b"aaaa");
        let c_bbbb = u32::from_le_bytes(*b"bbbb");
        let c_cccc = u32::from_le_bytes(*b"cccc");

        g.push_backtrack(fail);
        g.bind(bc0);
        g.skip_until_bit_in_table(0, &tbl, bc0_adv, 0, Some(bc1), Some(bc1));
        g.bind(bc1);
        g.load_current_character(0, Some(fail), true, 4, None);
        g.check_character_after_and(0x6060_6060, 0xFCFC_FCFC, Some(bc4)); // matches aaaa/bbbb/cccc -> AndCheck4Chars
        g.bind(bc3);
        g.advance_current_position(1);
        g.go_to(Some(bc0));
        g.bind(bc4);
        g.load_current_character(0, Some(bc3), true, 4, None);
        g.check_character_after_and(c_aaaa, 0xFFFF_FFFF, Some(m1));
        g.check_character_after_and(c_bbbb, 0xFFFF_FFFF, Some(m2));
        g.check_not_character_after_and(c_cccc, 0xFFFF_FFFF, Some(bc3));
        // fallthrough = m3 ('cccc')
        g.set_register(0, 3);
        g.write_current_position_to_register(1, 0);
        g.succeed();
        g.bind(m1);
        g.set_register(0, 1);
        g.write_current_position_to_register(1, 0);
        g.succeed();
        g.bind(m2);
        g.set_register(0, 2);
        g.write_current_position_to_register(1, 0);
        g.succeed();
        g.bind(fail);
        g.fail();

        let code_m3 = g.finish(2, 0, true);
        verify(&code_m3).expect("valid SkipUntilOneOfMasked3");
        assert!(
            code_m3
                .bytecodes()
                .iter()
                .any(|&(_, b)| b == Bytecode::SkipUntilOneOfMasked3),
            "expected SkipUntilOneOfMasked3 (bc0_adv={bc0_adv}):\n{}",
            code_m3.disassemble()
        );

        // Build a subject where bc0 + bc3 together do EXACTLY `65_535` ticks (1 poll total) vs
        // `65_536` ticks (2 polls total) before matching "bbbb"!
        // With bc0_adv == 1: each non-'a'/'b'/'c' byte is 1 bc0 tick; each false-positive 'a'
        // is 1 bc3 tick (advancing by 1). So total ticks before index `hit_pos` == `hit_pos`!
        // With bc0_adv == 3: put a single false-positive 'a' at index 3*k1 (takes k1 bc0 ticks
        // + 1 bc3 tick advancing to 3*k1 + 1), then another `k2` bc0 ticks advancing by 3 to
        // `3*k1 + 1 + 3*k2` where "bbbb" starts -> total ticks = k1 + 1 + k2!
        if bc0_adv == 1 {
            for (hit_pos, want_polls) in [(chunk - 1, 1usize), (chunk, 2)] {
                let mut s = vec![u16::from(b'z'); hit_pos + 10];
                s[17] = u16::from(b'a'); // false positive -> enters bc3, persists `scanned`
                s[hit_pos - 5] = u16::from(b'a');
                s[hit_pos..hit_pos + 4].fill(u16::from(b'b'));
                let mut calls = 0usize;
                let (outcome, regs) = interpret(&code_m3, &s, 0, Limits::default(), &mut || {
                    calls += 1;
                    false
                });
                assert_eq!(
                    (outcome, calls, regs[0], regs[1]),
                    (Outcome::Match, want_polls, 2, hit_pos as i32),
                    "SkipUntilOneOfMasked3 bc0_adv=1 hit_pos={hit_pos}"
                );
            }
        } else {
            let k1 = 100usize;
            for (total_ticks, want_polls) in [(chunk - 1, 1usize), (chunk, 2)] {
                let k2 = total_ticks - k1 - 1;
                let hit_pos = 3 * k1 + 1 + 3 * k2;
                let mut s = vec![u16::from(b'z'); hit_pos + 10];
                s[3 * k1] = u16::from(b'a'); // false positive at step k1 -> bc3 advances by 1
                s[hit_pos..hit_pos + 4].fill(u16::from(b'b'));
                let mut calls = 0usize;
                let (outcome, regs) = interpret(&code_m3, &s, 0, Limits::default(), &mut || {
                    calls += 1;
                    false
                });
                assert_eq!(
                    (outcome, calls, regs[0], regs[1]),
                    (Outcome::Match, want_polls, 2, hit_pos as i32),
                    "SkipUntilOneOfMasked3 bc0_adv=3 total_ticks={total_ticks}"
                );
            }
        }
    }
}

/// Verifies Cause A's conservative register bound preserves exact `Error::TooLarge` semantics at
/// `Regex::new` while skipping the throwaway two-byte compile on normal patterns.
#[test]
fn register_bound_preserves_exact_too_large_semantics() {
    // Normal patterns stay below MAX_REGISTER without an eager compile.
    for (pat, fl) in [
        (r"^\d{4}$", ""),
        (r"^[0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{12}$", "i"),
        (&"a|".repeat(5_000), ""),
    ] {
        let u = units(pat);
        let parsed = parse(&u, flags(fl), kept()).expect("parses");
        assert!(
            !crate::compiler::may_exceed_max_registers(&parsed, u.len(), kept()),
            "pattern len {} should not need eager compile",
            u.len()
        );
        let re = Regex::new(&u, flags(fl)).expect("new succeeds");
        assert!(!re.has_code(true) && !re.has_code(false));
    }

    // Exact boundary at MAX_CAPTURES (base = 65536):
    // 0 extra allocate_register calls -> Ok; >= 1 extra call -> Err(TooLarge).
    let max_caps = "(a)".repeat(MAX_CAPTURES as usize);
    let u = units(&max_caps);
    let parsed = parse(&u, Flags::empty(), kept()).expect("parses");
    assert!(crate::compiler::may_exceed_max_registers(
        &parsed,
        u.len(),
        kept()
    ));
    assert!(Regex::new(&u, Flags::empty()).is_ok());

    let mut max_caps_la = max_caps;
    max_caps_la.push_str("(?=a)");
    assert_eq!(
        Regex::new(&units(&max_caps_la), Flags::empty()).map(|_| ()),
        Err(Error::TooLarge)
    );

    // MAX_CAPTURES - 1 captures (base = 65534):
    // 1 extra register (65534 -> 65535) succeeds; 2 extra registers hits 65535 -> TooLarge.
    let almost = "(a)".repeat(MAX_CAPTURES as usize - 1);
    let one_extra = format!("{almost}a{{1,2}}");
    assert!(Regex::new(&units(&one_extra), Flags::empty()).is_ok());
    let two_extra = format!("{almost}a{{1,2}}b{{1,2}}");
    assert_eq!(
        Regex::new(&units(&two_extra), Flags::empty()).map(|_| ()),
        Err(Error::TooLarge)
    );
    let la_extra = format!("{almost}(?=a)");
    assert_eq!(
        Regex::new(&units(&la_extra), Flags::empty()).map(|_| ()),
        Err(Error::TooLarge)
    );
    let ui_boundary = format!("{almost}\\b");
    assert_eq!(
        Regex::new(&units(&ui_boundary), flags("ui")).map(|_| ()),
        Err(Error::TooLarge)
    );
}

/// Verifies Cause C exact counted loops `{N}` / `{N}?` (both backtrack-free fixed-length and
/// general mutually-exclusive dispatch) plus Cause B standard escape edge cases against `regress`
/// and the bytecode reference runner.
#[test]
fn exact_counted_loops_and_standard_escapes_match_regress() {
    fn regress_exec(pattern: &str, f: Flags, subject: &[u16]) -> Groups {
        let rf = regress::Flags {
            icase: f.ignore_case(),
            multiline: f.multiline(),
            dot_all: f.dot_all(),
            no_opt: false,
            unicode: f.either_unicode(),
            unicode_sets: f.unicode_sets(),
        };
        let re = regress::Regex::with_flags(pattern, rf).expect("regress compiles");
        let m = if f.either_unicode() {
            re.find_from_utf16(subject, 0).next()
        } else {
            re.find_from_ucs2(subject, 0).next()
        }?;
        let mut out = vec![Some((m.range.start, m.range.end))];
        for g in m.captures {
            out.push(g.map(|r| (r.start, r.end)));
        }
        Some(out)
    }

    let cases: &[(&str, &str, &[&str])] = &[
        (
            r"^\d{4}$",
            "",
            &["", "123", "1234", "12345", "123a", "a234"],
        ),
        (r"^\d{4}?$", "", &["", "123", "1234", "12345", "123a"]),
        (r"^\d{5}$", "", &["1234", "12345", "123456", "1234x"]),
        (
            r"^[a-fA-F0-9]{128}$",
            "",
            &[
                "",
                "0123456789abcdef",
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdeZ",
            ],
        ),
        (
            r"^[0-9A-F]{8}-[0-9A-F]{4}-[1-5][0-9A-F]{3}-[89AB][0-9A-F]{3}-[0-9A-F]{12}$",
            "i",
            &[
                "550e8400-e29b-41d4-a716-446655440000",
                "550E8400-E29B-41D4-A716-446655440000",
                "550e8400-e29b-41d4-a716-44665544000Z",
                "550e8400-e29b-41d4-a716-44665544000",
            ],
        ),
        (
            r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$",
            "",
            &["", "YWJj", "YWJjZA==", "YWJjZGU=", "YWJjZ", "YWJj!"],
        ),
        (
            r"^\d{13}$",
            "",
            &["9783161484100", "978316148410", "978316148410X"],
        ),
        // Nested exact loops
        (
            r"^(?:\d{4}){5}$",
            "",
            &[
                "12345678901234567890",
                "1234567890123456789x",
                "1234567890123456789",
            ],
        ),
        (
            r"(?:\d{4}-){4}\d{4}",
            "",
            &["xx1111-2222-3333-4444-5555yy", "1111-2222-3333-4444-555x"],
        ),
        // Lookbehind exact loops (including `^` right before `\d{4}` inside lookbehind!)
        (
            r"(?<=\d{4})x",
            "",
            &["x", "123x", "1234x", "a1234x", "123ax"],
        ),
        (r"(?<=^\d{4})x", "", &["1234x", "01234x", "123x"]),
        (
            r"(?<=(?:ab){4})x",
            "",
            &["ababababx", "abababax", "zababababx"],
        ),
        (
            r"(?<=(?:a|ab){4})x",
            "",
            &["aaaax", "aaabx", "ababababx", "aaax"],
        ),
        (r"(?<!\d{4})x", "", &["x", "123x", "1234x", "a1234x"]),
        // Captures inside exact loops (must clear/restore properly!)
        (r"^(\d){4}$", "", &["1234", "123", "123a"]),
        (r"^(?:(a)|(b)){4}$", "", &["abba", "aaaa", "baab", "abbc"]),
        (r"(?:(\d){4}x|\d{4}y)", "", &["1234x", "1234y", "1234z"]),
        (r"(?:(\d{4})x|\d{4}y)", "", &["1234x", "1234y", "1234z"]),
        // Alternation & backtracking inside exact loops (Part C1)
        (
            r"^(?:a|ab){4}$",
            "",
            &["aaaa", "aaaab", "abababab", "aaab", "aaa"],
        ),
        (
            r"(?:a|ab){4}c",
            "",
            &["aaaac", "aaaabc", "ababababc", "aaabc"],
        ),
        (
            r"^(?:[0-9a-f]{1,4}:){7}[0-9a-f]{1,4}$",
            "i",
            &[
                "2001:0db8:85a3:0000:0000:8a2e:0370:7334",
                "2001:db8::1",
                "2001:0db8:85a3:0000:0000:8a2e:0370:ZZZZ",
            ],
        ),
        // Backreferences, empty-capable bodies, zero-count, modifier groups, outer choices
        (r"^(a)\1{4}$", "", &["aaaaa", "aaaa", "aaaaaa"]),
        (r"^(a?){4}b$", "", &["b", "ab", "aaaab", "aaaaab"]),
        (r"^(?:){4}x$", "", &["x", "y"]),
        (r"^\d{0}$", "", &["", "1"]),
        (r"a{0}b", "", &["b", "ab", ""]),
        (r"^(?:(?i:a)b){4}$", "", &["abAbABab", "aBababab"]),
        (r"(?:\d{4}a|\d{4}b)", "", &["1234a", "1234b", "1234c"]),
        (r"(?:\d{4}|x)*y", "", &["1234xy", "1234x1234y", "1234z"]),
        (r"\d{4}^", "", &["1234", ""]),
        // Standard escapes + Unicode /s /i /u regression checks
        (r"(?<=.)x", "su", &["ax", "\nx", "😀x", "x"]),
        (r".a", "su", &["xa", "\na", "😀a", "a"]),
        (r"^\w{4}$", "ui", &["abCD", "ab\u{017f}\u{212a}", "ab!!"]),
        (r"^\W{4}$", "ui", &["!!!!", "!!\u{017f}!", "!!\u{212a}!"]),
        (r"^\d+\D+\s+\S+\w+\W+$", "i", &["123abc   xyz___!!!", "123"]),
    ];

    for &(pattern, fl, subjects) in cases {
        let f = flags(fl);
        let pu = units(pattern);
        let re = Regex::new(&pu, f).unwrap_or_else(|e| panic!("/{pattern}/{fl}: {e:?}"));
        for one_byte in [false, true] {
            let codes_list = codes(&pu, f, one_byte);
            for code in &codes_list {
                verify(code)
                    .unwrap_or_else(|b| panic!("/{pattern}/{fl} (one_byte={one_byte}): {b}"));
            }
            for &s in subjects {
                let su = units(s);
                if one_byte && !is_latin1(&su) {
                    continue;
                }
                let expected = regress_exec(pattern, f, &su);
                let got_api = regex_exec(&re, &su, one_byte, 0, true);
                assert_eq!(
                    got_api, expected,
                    "/{pattern}/{fl} on {s:?} (one_byte={one_byte}): api vs regress"
                );
                for code in &codes_list {
                    let got_interp = interpret_groups(code, &su, 0);
                    let got_runner = runner::exec(code, &su, RUN_STEPS).expect("runner finishes");
                    assert_eq!(
                        got_interp,
                        expected,
                        "/{pattern}/{fl} on {s:?} (one_byte={one_byte}): interp vs regress\n{}",
                        code.disassemble()
                    );
                    assert_eq!(
                        got_runner,
                        expected,
                        "/{pattern}/{fl} on {s:?} (one_byte={one_byte}): runner vs regress\n{}",
                        code.disassemble()
                    );
                }
            }
        }
    }

    // Structural verification: tight backtrack-free exact counted loops have zero
    // PushCurrentPosition and zero per-iteration PushBacktrack, plus hoisted CheckPosition.
    for (pat, fl) in [
        (r"^\d{4}$", ""),
        (r"^\d{4}?$", ""),
        (r"^[a-fA-F0-9]{128}$", ""),
        (r"(?<=\d{4})x", "y"),
    ] {
        let code = code_of(pat, fl, true);
        verify(&code).expect("valid");
        let bcs: Vec<Bytecode> = code.bytecodes().into_iter().map(|(_, b)| b).collect();
        assert!(
            !bcs.contains(&Bytecode::PushCurrentPosition),
            "/{pat}/{fl} should not push current position:\n{}",
            code.disassemble()
        );
        assert!(
            bcs.contains(&Bytecode::CheckPosition),
            "/{pat}/{fl} should hoist CheckPosition:\n{}",
            code.disassemble()
        );
        assert!(
            bcs.contains(&Bytecode::IfRegisterLT),
            "/{pat}/{fl} should loop via IfRegisterLT:\n{}",
            code.disassemble()
        );
    }

    // Complex exact loop (Part C1) uses IfRegisterGE directly with no dead IfRegisterLT guard.
    let complex_code = code_of(r"^(?:a|ab){4}$", "", true);
    verify(&complex_code).expect("valid");
    let complex_bcs: Vec<Bytecode> = complex_code
        .bytecodes()
        .into_iter()
        .map(|(_, b)| b)
        .collect();
    assert!(complex_bcs.contains(&Bytecode::IfRegisterGE));
    assert!(!complex_bcs.contains(&Bytecode::IfRegisterLT));

    // Huge exact count (> MAX_CP_OFFSET = 32767): skips hoisted CheckPosition (no i16 overflow),
    // still matches/rejects accurately and polls cleanly on long runs.
    let huge = Regex::new(&units(r"^a{40000}$"), Flags::empty()).expect("compiles");
    let mut out = Vec::new();
    let mut scratch = Scratch::default();
    let ok_s = vec![b'a'; 40_000];
    let short_s = vec![b'a'; 39_999];
    let long_s = vec![b'a'; 40_001];
    assert_eq!(
        huge.exec(
            Subject::Latin1(&ok_s),
            0,
            &mut out,
            &mut scratch,
            &mut never
        ),
        Outcome::Match
    );
    assert_eq!(out, vec![Some((0, 40_000))]);
    assert_eq!(
        huge.exec(
            Subject::Latin1(&short_s),
            0,
            &mut out,
            &mut scratch,
            &mut never
        ),
        Outcome::NoMatch
    );
    assert_eq!(
        huge.exec(
            Subject::Latin1(&long_s),
            0,
            &mut out,
            &mut scratch,
            &mut never
        ),
        Outcome::NoMatch
    );
    // Interruptible mid-loop via backward IfRegisterLT jump ticks.
    let mut calls = 0usize;
    assert_eq!(
        huge.exec(
            Subject::Latin1(&ok_s),
            0,
            &mut out,
            &mut scratch,
            &mut || {
                calls += 1;
                calls == 3
            }
        ),
        Outcome::Interrupted
    );
    assert_eq!(calls, 3);
}

/// A plain text pattern runs as a text search: the same result as its code gives, for each
/// form and start, with no code made.
#[test]
fn atom_path_matches_the_code() {
    let subjects: Vec<Vec<u16>> = [
        "",
        "a",
        "ab",
        "aab",
        "abab",
        "xabcabcabx",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab",
        "abcabcabcabcabcabcabcabcabcabcabcabdabc",
        "\u{e9}t\u{e9} \u{e9}t\u{e9}s",
        "\u{3b1}b\u{3b1}b",
        "a.b a+b",
        "\u{1f600}x\u{1f600}",
    ]
    .iter()
    .map(|s| units(s))
    .chain([vec![0xd83d], vec![0x61, 0xde00, 0xd83d, 0xde00]])
    .collect();
    let patterns = [
        "a",
        "b",
        "ab",
        "aab",
        "abc",
        "abcabd",
        "aaab",
        "\u{e9}",
        "t\u{e9}",
        "\u{3b1}b",
        r"a\.b",
        r"a\+b",
        r"\ude00",
        r"\ud83d\ude00",
        "\u{1f600}",
        "x",
    ];
    let (mut taken, mut runs) = (0, 0);
    for pattern in patterns {
        for f in ["", "g", "m", "s", "d", "u", "v", "i", "y", "iu"] {
            let re = Regex::new(&units(pattern), flags(f)).expect("compiles");
            let atom = re.has_code(true);
            taken += usize::from(atom);
            assert!(
                !atom || !(f.contains('i') || f.contains('y')),
                "/{pattern}/{f}"
            );
            // The text search makes no code.
            regex_exec(&re, &units("cab"), true, 0, true);
            assert_eq!(re.code(true).is_none(), atom, "/{pattern}/{f}");
            for subject in &subjects {
                for one_byte in [true, false] {
                    if one_byte && !is_latin1(subject) {
                        continue;
                    }
                    for start in 0..=subject.len() + 1 {
                        let fast = regex_exec(&re, subject, one_byte, start, true);
                        let slow = regex_exec(&re, subject, one_byte, start, false);
                        assert_eq!(fast, slow, "/{pattern}/{f} {subject:x?} from {start}");
                        runs += 1;
                    }
                }
            }
        }
    }
    // Each pattern of the list is text without i and y; in Unicode mode not the surrogates.
    assert_eq!(taken, 16 * 5 + 13 * 2);
    assert!(runs > 10_000, "{runs}");
}

/// The polls of the atom path: one at the entry, then one per 65,536 units, and near misses
/// count by their length.
#[test]
fn atom_path_polls() {
    let count = |pattern: &str, subject: &[u8], stop: usize| {
        let re = Regex::new(&units(pattern), Flags::empty()).expect("compiles");
        let (mut out, mut scratch, mut calls) = (Vec::new(), Scratch::default(), 0);
        let outcome = re.exec(
            Subject::Latin1(subject),
            0,
            &mut out,
            &mut scratch,
            &mut || {
                calls += 1;
                calls == stop
            },
        );
        (outcome, calls)
    };
    let unit = interpreter::SCAN_POLL_UNITS as usize;
    let mut text = vec![b'x'; 3 * unit + 10];
    assert_eq!(count("ab", &text[..100], 0), (Outcome::NoMatch, 1));
    assert_eq!(count("ab", &text, 0), (Outcome::NoMatch, 4));
    assert_eq!(count("a", &text, 0), (Outcome::NoMatch, 4));
    assert_eq!(count("ab", &text, 1), (Outcome::Interrupted, 1));
    assert_eq!(count("ab", &text, 3), (Outcome::Interrupted, 3));
    // A hit over the edge of a chunk.
    for at in unit - 3..unit + 3 {
        text[at..at + 3].copy_from_slice(b"abc");
        let polls = 1 + usize::from(at >= unit);
        assert_eq!(count("abc", &text, 0), (Outcome::Match, polls), "{at}");
        text[at..at + 3].copy_from_slice(b"xxx");
    }
    // A single distinct rare unit avoids quadratic near misses completely.
    let distinct = format!("{}y{}", "x".repeat(500), "x".repeat(499));
    let (outcome, calls) = count(&distinct, &text[..10_000], 0);
    assert_eq!((outcome, calls), (Outcome::NoMatch, 1));
    // When both probe bytes match at every candidate start (1,001-unit near misses), polls follow
    // the work done, not just the subject length.
    let near = format!("{}ee{}", "#@".repeat(250), "#@".repeat(249));
    let near_hay = b"#@".repeat(8_000);
    let (outcome, calls) = count(&near, &near_hay, 0);
    assert_eq!(outcome, Outcome::NoMatch);
    assert!((80..200).contains(&calls), "{calls}");
}

/// The fused loops ([`crate::interpreter::skip`]) against the runner, which reads the bytecode
/// step by step: class loops, search loops and lead tests, on random texts of up to 130 units
/// with units below and above 256, from many starts, one-byte and two-byte.
#[test]
fn fused_loops_match_the_runner() {
    // splitmix64
    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            ((z ^ (z >> 31)) % n as u64) as usize
        }
    }
    const CLASSES: [&str; 20] = [
        "a",
        "[a-z]",
        r"\w",
        r"\d",
        r"\s",
        ".",
        "[^\"]",
        r"[\w\W]",
        r"\S",
        r"\D",
        r"\W",
        "[^a-y]",
        "[aeiou]",
        "[a-c\u{e9}]",
        "[^\u{e9}]",
        "[\u{2000}-\u{2fff}]",
        "[a-c\u{100}-\u{200}]",
        "[^\u{2028}b]",
        "[^\\\\\\n\\r]",
        "[!-/:-@]",
    ];
    // X is the class.
    const FORMS: [&str; 34] = [
        "^X+",
        "X+b",
        "X+$",
        "(X)(X)x",
        "X*?z",
        "\"X*\"",
        "^(?:X+ )*$",
        "X{2,}y",
        "foo|Xar|baz",
        r"\bX+\b",
        r"(X+)\1",
        "(?<=X)b",
        "ab|cX",
        "(?:aX|bX)+",
        "XX",
        "Tom|SX|HuckX|Finn",
        "[^X]*X",
        "<X*?>",
        "(?!X)[^]",
        "(?:[^][^a])*X",
        "(?:(?:[^][^a])*X)*",
        "(?:[^\"]*X)*",
        // Search loops that go over the stack.
        "X*$",
        "^X*|X*$",
        "(X*)b$",
        "(?:^|X)b",
        "(X)?(b)z",
        "(?:(a)|(X))b$",
        "(?:(X)b|b(a))z",
        "(^|X)+z$",
        "(?=X*$)",
        "(X|bb)*$",
        "X*(a?)z",
        r"X*?\bz",
    ];
    const FLAGS: [&str; 7] = ["", "i", "m", "s", "u", "y", "iu"];
    const TEXTS: [&[u16]; 6] = [
        &[0x61, 0x62, 0x20, 0x7a],
        &[0x61, 0x61, 0x61, 0x61, 0x62, 0x78],
        &[0x61, 0x39, 0x5f, 0x22, 0x0a, 0xe9, 0xff, 0x41, 0x6f, 0x66],
        &[0x20, 0x09, 0xa0, 0x0d, 0x61],
        &[
            0x61, 0x2028, 0x100, 0x2029, 0x2000, 0x3000, 0x4e00, 0x20, 0x62,
        ],
        &[0x4e00, 0x4e01, 0xd83d, 0xde00, 0x161, 0x62],
    ];
    let ((runs, one, two), _) = guarded(std::time::Duration::from_secs(60), |progress| {
        let mut r = Rng(0xF05E);
        let (mut runs, mut one, mut two) = (0usize, 0usize, 0usize);
        let mut scratch = (Vec::new(), BacktrackStack::new());
        for class in CLASSES {
            for form in FORMS {
                let pattern = if form.contains("[^X]") {
                    form.replace("[^X]*X", &format!("(?:(?!{class})[^])*{class}"))
                } else {
                    form.replace('X', class)
                };
                for f in ["", FLAGS[1 + r.below(FLAGS.len() - 1)]] {
                    progress.start(|| format!("/{pattern}/{f}"));
                    let u = units(&pattern);
                    if parse(&u, flags(f), kept()).is_err() {
                        continue;
                    }
                    for one_byte in [true, false] {
                        if one_byte && f.contains('u') && r.below(2) == 0 {
                            continue;
                        }
                        let code = code_of(&pattern, f, one_byte);
                        let ops = interpreter::decode::decode(&code, kept());
                        let hot = Hot::of(&ops).expect("a fused form");
                        for _ in 0..24 {
                            // Few kinds of units, so runs are long; mostly a short text.
                            let text = TEXTS[r.below(if one_byte { 4 } else { TEXTS.len() })];
                            let kinds = 1 + r.below(text.len());
                            let longest = [12, 40, 131][r.below(3)];
                            let n = r.below(longest);
                            let subject: Vec<u16> = (0..n)
                                .map(|_| {
                                    let common = r.below(5) != 0;
                                    text[if common { 0 } else { r.below(kinds) }]
                                })
                                .collect();
                            for turn in 0..6 {
                                let start = if turn == 0 { 0 } else { r.below(n + 1) };
                                let Ok(expected) = runner::exec_at(&code, &subject, start, 200_000)
                                else {
                                    continue;
                                };
                                let (registers, stack) = &mut scratch;
                                let limits = Limits::default();
                                let outcome = if one_byte {
                                    let s = latin1(&subject);
                                    interpreter::run_ops(
                                        &ops, &s, start, registers, stack, limits, &mut never,
                                    )
                                } else {
                                    interpreter::run_ops(
                                        &ops, &subject, start, registers, stack, limits, &mut never,
                                    )
                                };
                                let expected_registers = (outcome, &registers[..]);
                                let forms = (&ops, &hot);
                                // (Half of them: a debug build is slow here.)
                                if turn < 3 {
                                    assert_same(
                                        &code,
                                        forms,
                                        &subject,
                                        start,
                                        limits,
                                        expected_registers,
                                    );
                                }
                                let got = (outcome == Outcome::Match)
                                    .then(|| spans(registers, code.capture_count()));
                                assert_eq!(
                                    got,
                                    expected,
                                    "/{pattern}/{f} on \"{}\" from {start} (one-byte {one_byte})\n{}",
                                    corpus::escape(&subject),
                                    code.disassemble()
                                );
                                runs += 1;
                            }
                        }
                        for sets in ops.skips.iter().filter_map(|s| s.made()) {
                            one += usize::from(sets.second.is_none());
                            two += usize::from(sets.second.is_some());
                        }
                    }
                }
            }
        }
        (runs, one, two)
    });
    println!("runs {runs}; loops with one set {one}, two {two}");
    assert!(runs > 100_000, "{runs} runs");
    assert!(one > 200 && two > 50, "{one} {two}");
}

/// The steps of a long program come in parts: its jumps and its loops go from one to the other.
#[test]
fn a_long_program_runs_in_all_its_parts() {
    let word = |i: u32| format!("k{i}[^x]*x");
    let pattern = (1000..2500).map(word).collect::<Vec<_>>().join("|");
    let pattern: Vec<u16> = pattern.encode_utf16().collect();
    let regex = Regex::new(&pattern, Flags::empty()).expect("the pattern is good");
    let (mut scratch, mut spans) = (Default::default(), Vec::new());
    for i in (1000..2500).step_by(37).chain([2499]) {
        for (tail, wide) in [("-xx", false), ("-------xx", false), ("-漢--x", true)] {
            let text: Vec<u16> = format!(" k{i}{tail}").encode_utf16().collect();
            let end = text
                .iter()
                .position(|&u| u == u16::from(b'x'))
                .map(|at| at + 1);
            let bytes = if wide { Vec::new() } else { latin1(&text) };
            let subject = match wide {
                true => Subject::Utf16(&text),
                false => Subject::Latin1(&bytes),
            };
            let found = regex.exec(subject, 0, &mut spans, &mut scratch, &mut never);
            assert_eq!((found, spans[0]), (Outcome::Match, Some((1, end.unwrap()))));
        }
    }
    for one_byte in [true, false] {
        let code = regex.code(one_byte).expect("both forms have run");
        let ops = with_arena(|arena| interpreter::decode::decode(code, arena));
        assert!(ops.steps.len() > 2 * 4096, "{} steps", ops.steps.len());
        assert_eq!(ops.steps.capacity(), ops.steps.len());
    }
}

/// Tests anchored atoms (`^literal$`, `^literal`), rarest-pair atom scanning across lengths,
/// UTF-16 exact non-ASCII `SkipUntilChar`, and ASCII fast-path equivalence in `special_case`.
#[test]
fn atom_anchored_utf16_skip_and_ascii_fold() {
    // 1. Anchored atoms match identically with shortcuts on vs off across flags & start indices.
    let subjects: Vec<Vec<u16>> = [
        "",
        "end",
        "end\nend",
        "xend",
        "endif",
        "include foo",
        "::bar",
        "a\u{e9}",
        "ΩMEGA_999",
    ]
    .iter()
    .map(|s| units(s))
    .collect();
    for pat in ["^end$", "^end", "^include ", "^::", "^a\u{e9}$", "^ΩMEGA_"] {
        for fl in ["", "g", "m", "i", "y", "u", "v"] {
            let re = Regex::new(&units(pat), flags(fl)).expect("compiles");
            for s in &subjects {
                for one_byte in [true, false] {
                    if one_byte && !is_latin1(s) {
                        continue;
                    }
                    for start in 0..=s.len() + 1 {
                        let fast = regex_exec(&re, s, one_byte, start, true);
                        let slow = regex_exec(&re, s, one_byte, start, false);
                        assert_eq!(fast, slow, "/{pat}/{fl} on {s:x?} from {start}");
                    }
                }
            }
        }
    }

    // 2. Rarest-pair atom scanning across lengths 1..=32 and long haystacks crossing 64B/128B.
    for needle in [
        "Z",
        "ab",
        "eeeXeee",
        "NEEDLE_12345",
        "0123456789abcdef",
        "0123456789abcdefGHIJKLMN",
    ] {
        let re = Regex::new(&units(needle), Flags::empty()).expect("compiles");
        for pad in [0, 7, 15, 16, 31, 32, 63, 64, 65, 127, 128, 129, 255, 256] {
            let hay = format!("{}e{}", "a".repeat(pad), needle);
            let u = units(&hay);
            let fast = regex_exec(&re, &u, true, 0, true);
            let slow = regex_exec(&re, &u, true, 0, false);
            assert_eq!(fast, slow, "needle={needle} pad={pad}");
            assert!(fast.is_some(), "needle={needle} pad={pad}");
            let fast16 = regex_exec(&re, &u, false, 0, true);
            let slow16 = regex_exec(&re, &u, false, 0, false);
            assert_eq!(fast16, slow16, "u16 needle={needle} pad={pad}");
        }
    }

    // 3. UTF-16 Unicode (`/u` / `/v`) search loop SIMD skip, including case folding and surrogate
    //    pair boundary preservation (must never match mid-pair, must skip cleanly over pairs).
    let greek_prefix = "αβγδεζηθικλμνξοπρστυφχψω ".repeat(20);
    let greek = format!("{greek_prefix}ΩMEGA_12345");
    let u_greek = units(&greek);
    let re_uni = Regex::new(&units(r"ΩMEGA_\d+"), flags("u")).expect("compiles");
    let got = regex_exec(&re_uni, &u_greek, false, 0, true);
    assert_eq!(got, Some(vec![Some((500, 511))]));
    // Confirm the compiled UTF-16 program actually emitted a SkipUntilChar/CharAnd scan!
    let uni_code = re_uni.code(false).expect("utf16 code compiled");
    let uni_ops = with_arena(|arena| interpreter::decode::decode(uni_code, arena));
    assert!(
        !uni_ops.scans.is_empty(),
        "expected /ΩMEGA_\\d+/u to emit a SIMD scan"
    );

    // Case-insensitive Unicode (`/iu`) and supplementary plane (`/u`) + lone surrogates.
    let re_iu = Regex::new(&units(r"ωmega_\d+"), flags("iu")).expect("compiles");
    assert_eq!(
        regex_exec(&re_iu, &u_greek, false, 0, true),
        Some(vec![Some((500, 511))])
    );
    let re_ascii_iu = Regex::new(&units(r"needle_\d+"), flags("iu")).expect("compiles");
    let pair_and_needle: Vec<u16> = [
        0xD83D,
        0xDE00,
        b'x' as u16,
        0xD800,
        0xDC00,
        b'N' as u16,
        b'e' as u16,
        b'e' as u16,
        b'd' as u16,
        b'l' as u16,
        b'e' as u16,
        b'_' as u16,
        b'7' as u16,
    ]
    .to_vec();
    for start in 0..=5 {
        assert_eq!(
            regex_exec(&re_ascii_iu, &pair_and_needle, false, start, true),
            Some(vec![Some((5, 13))]),
            "start={start}"
        );
    }
    // Supplementary plane emoji `U+1F600` = [0xD83D, 0xDE00] preceded by a different pair
    // sharing lead `0xD83D`.
    let re_emoji = Regex::new(&units(r"\u{1F600}a"), flags("u")).expect("compiles");
    let emoji_sub: Vec<u16> = vec![0xD83D, 0xDC00, 0xD83D, 0xDE00, b'a' as u16];
    assert_eq!(
        regex_exec(&re_emoji, &emoji_sub, false, 0, true),
        Some(vec![Some((2, 5))])
    );
    // Lone lead surrogate must NOT match inside a surrogate pair, MUST match lone lead later.
    let re_lead = Regex::new(&units(r"\u{D83D}"), flags("u")).expect("compiles");
    let lead_sub: Vec<u16> = vec![0xD83D, 0xDE00, b'x' as u16, 0xD83D, b'y' as u16];
    assert_eq!(
        regex_exec(&re_lead, &lead_sub, false, 0, true),
        Some(vec![Some((3, 4))])
    );
    // Lone trail surrogate must NOT match inside a surrogate pair, MUST match lone trail later.
    let re_trail = Regex::new(&units(r"\u{DE00}a"), flags("u")).expect("compiles");
    let trail_sub: Vec<u16> = vec![0xD83D, 0xDE00, b'a' as u16, 0xDE00, b'a' as u16];
    assert_eq!(
        regex_exec(&re_trail, &trail_sub, false, 0, true),
        Some(vec![Some((3, 5))])
    );

    // 4. ASCII fast-path equivalence in `special_case`.
    for c in 0u32..=0x7f {
        let expected = if (0x41..=0x5a).contains(&c) {
            c + 32
        } else {
            c
        };
        assert_eq!(crate::special_case::simple_fold(c), expected);
        assert_eq!(
            crate::special_case::equivalence_key(c, crate::special_case::Mode::NonUnicode),
            expected
        );
        assert_eq!(
            crate::special_case::equivalence_key(c, crate::special_case::Mode::Unicode),
            expected
        );
    }
}

/// Regression tests for Unicode (`/u` and `/v`) `UnanchoredAdvance` in Boyer-Moore lookahead,
/// lone surrogates, `lastIndex` at a trail surrogate, Unicode `/i` fold targets (Kelvin/long-s),
/// and multiline anchored `^lit$` / `^lit`.
#[test]
fn second_reader_unicode_unanchored_advance_and_surrogates() {
    let flags = |s: &str| Flags::parse(&units(s)).expect("valid flags");

    // 1. Alternation combining a literal with dotAll `.` / `[^]` / `[\s\S]` in UTF-16 `/u` & `/v`:
    //    `UnanchoredAdvance` inside alternative 0 must set_rest in Boyer-Moore lookahead so
    //    the prefix skip never drops non-matching literal units.
    for (pat, fl, sub, want) in [
        (r"(?:a|.)", "su", "xyz", Some((0, 1))),
        (r"(?:a|.)", "sv", "xyz", Some((0, 1))),
        (r"(?:a|[^])", "u", "xyz", Some((0, 1))),
        (r"(?:ab|.c)", "su", "xc", Some((0, 2))),
        (r"(?:ab|.c)", "sv", "xc", Some((0, 2))),
        (r"(?:Ω|[\s\S])b", "u", "zb", Some((0, 2))),
        (r"(?:Ω|.)b", "su", "😀b", Some((0, 3))),
    ] {
        let re = Regex::new(&units(pat), flags(fl)).expect("compiles");
        let u = units(sub);
        let got = regex_exec(&re, &u, false, 0, true);
        assert_eq!(
            got,
            want.map(|span| vec![Some(span)]),
            "/{pat}/{fl} on {sub:?}"
        );
    }

    // 2. Lone surrogates and `lastIndex` pointing at a trail surrogate under both `/u` and `/v`.
    for fl in ["u", "v"] {
        let re_a = Regex::new(&units("a"), flags(fl)).expect("compiles");
        let pair_a: Vec<u16> = vec![0xD83D, 0xDE00, b'a' as u16];
        for start in 0..=2 {
            assert_eq!(
                regex_exec(&re_a, &pair_a, false, start, true),
                Some(vec![Some((2, 3))]),
                "/a/{fl} start={start}"
            );
        }

        let re_lead = Regex::new(&units(r"\u{D83D}"), flags(fl)).expect("compiles");
        let sub_lead: Vec<u16> = vec![0xD83D, 0xDE00, 0xD83D, 0x0078];
        assert_eq!(
            regex_exec(&re_lead, &sub_lead, false, 0, true),
            Some(vec![Some((2, 3))]),
            "lone lead /{fl}"
        );
        assert_eq!(
            regex_exec(&re_lead, &sub_lead, false, 1, true),
            Some(vec![Some((2, 3))]),
            "lone lead from trail /{fl}"
        );

        let re_trail = Regex::new(&units(r"\u{DE00}"), flags(fl)).expect("compiles");
        let sub_trail: Vec<u16> = vec![0xD83D, 0xDE00, 0x0078, 0xDE00];
        assert_eq!(
            regex_exec(&re_trail, &sub_trail, false, 0, true),
            Some(vec![Some((3, 4))]),
            "lone trail /{fl}"
        );
        // Starting directly at the trail surrogate of a pair still must not match the pair's trail.
        assert_eq!(
            regex_exec(&re_trail, &sub_trail, false, 1, true),
            Some(vec![Some((3, 4))]),
            "lone trail from index 1 /{fl}"
        );

        let re_emoji = Regex::new(&units(r"\u{1F600}"), flags(fl)).expect("compiles");
        let two_emoji: Vec<u16> = vec![0xD83D, 0xDE00, 0xD83D, 0xDE00];
        assert_eq!(
            regex_exec(&re_emoji, &two_emoji, false, 1, true),
            Some(vec![Some((2, 4))]),
            "astral from trail /{fl}"
        );
    }

    // 3. Unicode `/iu` and `/iv` fold targets outside ASCII: Kelvin sign (U+212A) and long-s (U+017F).
    for fl in ["iu", "iv"] {
        let re_k = Regex::new(&units(r"k_end"), flags(fl)).expect("compiles");
        let sub_k = units("xxxx\u{212A}_end");
        assert_eq!(
            regex_exec(&re_k, &sub_k, false, 0, true),
            Some(vec![Some((4, 9))]),
            "Kelvin /{fl}"
        );
        let re_s = Regex::new(&units(r"s_end"), flags(fl)).expect("compiles");
        let sub_s = units("xxxx\u{017F}_end");
        assert_eq!(
            regex_exec(&re_s, &sub_s, false, 0, true),
            Some(vec![Some((4, 9))]),
            "long-s /{fl}"
        );
    }

    // 4. Anchored `^lit$` and `^lit` with `/m` multiline must match on subsequent lines.
    for (pat, sub, want) in [
        ("^bar$", "foo\nbar\nbaz", Some((4, 7))),
        ("^bar", "foo\nbarbaz", Some((4, 7))),
    ] {
        let re = Regex::new(&units(pat), flags("m")).expect("compiles");
        let u = units(sub);
        assert_eq!(
            regex_exec(&re, &u, true, 0, true),
            want.map(|span| vec![Some(span)]),
            "/{pat}/m latin1"
        );
        assert_eq!(
            regex_exec(&re, &u, false, 0, true),
            want.map(|span| vec![Some(span)]),
            "/{pat}/m utf16"
        );
    }
}

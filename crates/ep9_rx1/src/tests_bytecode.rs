//! Unit tests of port step 4 (the bytecode, its writer, the peephole pass and the code
//! generator).
//!
//! ```text
//! tests/compiler_exec.txt (node v26 results)
//!   -> parse, compile (two-byte, and one-byte for a Latin-1 subject)
//!   -> Program::assemble, with and without the peephole pass
//!   -> the test runner (bytecode/runner.rs) runs the bytecode   == node's match
//! tests/bytecode_start.txt (node v26 results with lastIndex = start): the same, from a start
//!   above 0 (g and y), and with the end-anchored start (position_from_end)
//! the test262 pairs (ignored test): the runner == the step-3 walker (== node on 27,100 rows,
//!   M8-P3) on the subjects of the node oracle
//! the layout == V8's (the offsets the peephole pass hard-codes); the peephole sequences
//!   by hand, with a jump into a replaced sequence
//! ```

use super::*;
use crate::bytecode::{Bytecode, BytecodeGenerator, Code, runner};
use crate::compiler::walker::Walker;
use crate::compiler::{AssembleOptions, FrequencyCollator};
use crate::macro_assembler::MacroAssembler;
use crate::memory::kept;
use crate::tests_compiler::{STEPS, WALK_STACK, flags, parse_result, rows, unescape};

// The corpus helpers live with the integration tests, outside `src/`. `cfg(test)` on the
// module item marks it test code for `cargo xtask extref-lint`, which reads test status per
// item: a `#[path]` module of production code must be a file the lint scans.
#[cfg(test)]
#[path = "../tests/corpus/mod.rs"]
pub(crate) mod corpus;

/// The bytecode budget of one run.
pub(crate) const RUN_STEPS: u64 = 20_000_000;

fn assemble<'a>(program: &Program<'a>, peephole: bool) -> Code<'a> {
    let options = AssembleOptions {
        peephole,
        ..AssembleOptions::default()
    };
    program
        .assemble(&FrequencyCollator::default(), options)
        .expect("assembles")
}

pub(crate) fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(WALK_STACK)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("the test thread")
}

pub(crate) fn has_scan(code: &Code) -> bool {
    code.bytecodes().iter().any(|&(_, bc)| {
        matches!(
            bc,
            Bytecode::SkipUntilBitInTable
                | Bytecode::SkipUntilCharAnd
                | Bytecode::SkipUntilChar
                | Bytecode::SkipUntilCharOrChar
                | Bytecode::SkipUntilGtOrNotBitInTable
                | Bytecode::SkipUntilOneOfMasked
                | Bytecode::SkipUntilOneOfMasked3
        )
    })
}

#[test]
fn the_layout_is_v8s() {
    // The sizes and offsets V8's peephole pass hard-codes (regexp-bytecode-peephole.cc).
    let size = |bc: Bytecode| bc.size();
    assert_eq!(size(Bytecode::LoadCurrentCharacter), 12);
    assert_eq!(size(Bytecode::CheckBitInTable), 24);
    assert_eq!(size(Bytecode::AdvanceCpAndGoto), 8);
    assert_eq!(size(Bytecode::CheckCharacterGT), 8);
    assert_eq!(size(Bytecode::GoTo), 8);
    assert_eq!(size(Bytecode::Load4CurrentChars), 12);
    assert_eq!(size(Bytecode::AndCheck4Chars), 16);
    assert_eq!(size(Bytecode::SkipUntilBitInTable), 0x24);
    // SkipUntilGtOrNotBitInTable: the target after the sequence (60) and the
    // AdvanceCpAndGoto (52).
    let gt = size(Bytecode::LoadCurrentCharacter)
        + size(Bytecode::CheckCharacterGT)
        + size(Bytecode::CheckBitInTable)
        + size(Bytecode::GoTo);
    assert_eq!(gt, 52);
    assert_eq!(gt + size(Bytecode::AdvanceCpAndGoto), 60);
    // SkipUntilOneOfMasked: AdvanceCpAndGoto at 0x1c, the second AndCheck4Chars at 0x24.
    let masked = size(Bytecode::Load4CurrentChars) + size(Bytecode::AndCheck4Chars);
    assert_eq!(masked, 0x1c);
    assert_eq!(masked + size(Bytecode::AdvanceCpAndGoto), 0x24);
    // SkipUntilOneOfMasked3: bc1 0x24, bc3 0x40, bc4 0x48.
    let bc3 = 0x24 + size(Bytecode::Load4CurrentChars) + size(Bytecode::AndCheck4Chars);
    assert_eq!(bc3, 0x40);
    assert_eq!(bc3 + size(Bytecode::AdvanceCpAndGoto), 0x48);
    // Every size is a multiple of 4, every operand inside its bytecode.
    for &bc in Bytecode::ALL {
        let layout = bc.layout();
        assert_eq!(layout.size % 4, 0, "{}", bc.name());
        for (i, &(_, ty)) in bc.operands().iter().enumerate() {
            let offset = bc.operand_offset(i);
            assert!(
                offset >= 1 && offset + ty.size() <= bc.size(),
                "{}",
                bc.name()
            );
            assert_eq!(offset % ty.alignment(), 0, "{}", bc.name());
        }
    }
}

/// `x*` search by hand: the loop `Load; CheckCharacter; AdvanceCpAndGoto` becomes
/// `SkipUntilChar`. With `into_middle`, a jump from outside goes to the CheckCharacter, so
/// the pass keeps it (and what follows) after the fused bytecode.
fn skip_until_char_program(into_middle: bool, peephole: bool) -> Code<'static> {
    let mut g = BytecodeGenerator::new(true, kept());
    let top = g.new_label();
    let mid = g.new_label();
    let found = g.new_label();
    let fail = g.new_label();
    g.push_backtrack(fail);
    if into_middle {
        g.load_current_character(0, Some(fail), true, 1, None);
        g.go_to(Some(mid));
    }
    g.bind(top);
    g.load_current_character(0, Some(fail), true, 1, None);
    g.bind(mid);
    g.check_character(u32::from(b'x'), Some(found));
    g.advance_current_position(1);
    g.go_to(Some(top));
    g.bind(found);
    g.write_current_position_to_register(0, 0);
    g.write_current_position_to_register(1, 1);
    g.succeed();
    g.bind(fail);
    g.fail();
    g.finish(2, 0, peephole)
}

#[test]
fn the_peephole_pass_fuses_a_scan_loop() {
    for into_middle in [false, true] {
        let plain = skip_until_char_program(into_middle, false);
        let fused = skip_until_char_program(into_middle, true);
        assert!(!has_scan(&plain));
        assert!(has_scan(&fused), "{}", fused.disassemble());
        if into_middle {
            // The CheckCharacter (a jump target) is kept after the fused bytecode.
            assert!(
                fused
                    .bytecodes()
                    .iter()
                    .any(|&(_, bc)| bc == Bytecode::CheckCharacter),
                "{}",
                fused.disassemble()
            );
        }
        for subject in ["", "x", "ax", "aaax", "aaa", "xa"] {
            let s: Vec<u16> = subject.encode_utf16().collect();
            let a = runner::exec(&plain, &s, RUN_STEPS).expect("ends");
            let b = runner::exec(&fused, &s, RUN_STEPS).expect("ends");
            assert_eq!(
                a,
                b,
                "{subject:?}: plain\n{}\nfused\n{}",
                plain.disassemble(),
                fused.disassemble()
            );
            let expected = subject.find('x').map(|i| vec![Some((i, i + 1))]);
            assert_eq!(a, expected, "{subject:?}");
        }
    }
}

#[test]
fn a_program_with_no_sequence_keeps_its_bytes() {
    let mut g = BytecodeGenerator::new(false, kept());
    g.write_current_position_to_register(0, 0);
    g.write_current_position_to_register(1, 0);
    g.succeed();
    let plain = g.clone().finish(2, 0, false);
    let optimized = g.finish(2, 0, true);
    assert_eq!(plain, optimized);
}

#[test]
fn compiled_bytecode_matches_node() {
    let text = include_str!("../tests/compiler_exec.txt");
    let (n, scans, report) = on_big_stack(move || {
        let rows = rows(text);
        let mut scans = 0;
        let mut report = Vec::new();
        for row in &rows {
            let f = flags(&row.flags);
            let arena = &Arena::new();
            let pattern = parse(&row.pattern, f, arena).expect("the fixture parses");
            let latin1 = row.subject.iter().all(|&c| c <= 0xff);
            for one_byte in [false, true] {
                if one_byte && !latin1 {
                    continue;
                }
                let options = CompileOptions::for_source(one_byte, row.pattern.len());
                let program = compile(&pattern, f, options, arena).expect("the fixture compiles");
                for peephole in [false, true] {
                    let code = assemble(&program, peephole);
                    if peephole && has_scan(&code) {
                        scans += 1;
                    }
                    let got = runner::exec(&code, &row.subject, RUN_STEPS);
                    if got.as_ref() != Ok(&row.expected) {
                        report.push(format!(
                            "/{}/{} on \"{}\" (one-byte {one_byte}, peephole {peephole}): got \
                             {got:?}, node {:?}\n{}",
                            String::from_utf16_lossy(&row.pattern),
                            row.flags,
                            String::from_utf16_lossy(&row.subject).escape_debug(),
                            row.expected,
                            code.disassemble()
                        ));
                    }
                }
            }
        }
        (rows.len(), scans, report)
    });
    assert!(n >= 150, "{n} fixture rows");
    assert!(
        report.is_empty(),
        "{} differences:\n{}",
        report.len(),
        report.join("\n")
    );
    // The peephole pass fires on real code generator output.
    assert!(scans > 0, "no fixture program has a scan bytecode");
}

/// One row of tests/bytecode_start.txt: the node result at each start.
pub(crate) struct StartRow {
    pub(crate) flags: String,
    pub(crate) pattern: Vec<u16>,
    pub(crate) subject: Vec<u16>,
    pub(crate) from_end: Option<i32>,
    pub(crate) runs: Vec<(usize, runner::Groups)>,
}

pub(crate) fn start_rows(text: &str) -> Vec<StartRow> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            assert_eq!(f.len(), 5, "5 tab fields: {l}");
            StartRow {
                flags: if f[0] == "-" {
                    String::new()
                } else {
                    f[0].to_owned()
                },
                pattern: unescape(f[1]),
                subject: unescape(f[2]),
                from_end: (f[3] != "-").then(|| f[3].parse().expect("from_end")),
                runs: f[4]
                    .split(' ')
                    .map(|r| {
                        let (start, result) = r.split_once('=').expect("start=result");
                        (start.parse().expect("start"), parse_result(result))
                    })
                    .collect(),
            }
        })
        .collect()
}

/// The runner from a start above 0 (the character before the start, the step back to a lead
/// surrogate with u or v and g or y, `^`, `\b` and lookbehind before the start) and with the
/// end-anchored start (`SetCurrentPositionFromEnd`), against node, both forms, with and
/// without the peephole pass.
#[test]
fn compiled_bytecode_matches_node_from_a_start() {
    let text = include_str!("../tests/bytecode_start.txt");
    let (runs, above_0, step_back, from_end, report) = on_big_stack(move || {
        let rows = start_rows(text);
        let (mut runs, mut above_0, mut step_back, mut from_end) = (0, 0, 0, 0);
        let mut report = Vec::new();
        for row in &rows {
            let f = flags(&row.flags);
            let arena = &Arena::new();
            let pattern = parse(&row.pattern, f, arena).expect("the fixture parses");
            let latin1 = row.subject.iter().all(|&c| c <= 0xff);
            for one_byte in [false, true] {
                if one_byte && !latin1 {
                    continue;
                }
                let options = CompileOptions::for_source(one_byte, row.pattern.len());
                let program = compile(&pattern, f, options, arena).expect("the fixture compiles");
                for peephole in [false, true] {
                    let options = AssembleOptions {
                        peephole,
                        position_from_end: row.from_end,
                    };
                    let code = program
                        .assemble(&FrequencyCollator::default(), options)
                        .expect("assembles");
                    if row.from_end.is_some() {
                        assert!(
                            code.bytecodes()
                                .iter()
                                .any(|&(_, bc)| bc == Bytecode::SetCurrentPositionFromEnd),
                            "no SetCurrentPositionFromEnd:\n{}",
                            code.disassemble()
                        );
                        from_end += 1;
                    }
                    for (start, expected) in &row.runs {
                        runs += 1;
                        if *start > 0 {
                            above_0 += 1;
                            // A start between the two halves of a surrogate pair.
                            if f.either_unicode()
                                && *start < row.subject.len()
                                && (0xdc00..=0xdfff).contains(&row.subject[*start])
                                && (0xd800..=0xdbff).contains(&row.subject[*start - 1])
                            {
                                step_back += 1;
                            }
                        }
                        let got = runner::exec_at(&code, &row.subject, *start, RUN_STEPS);
                        if got.as_ref() != Ok(expected) {
                            report.push(format!(
                                "/{}/{} on \"{}\" from {start} (from_end {:?}, one-byte \
                                 {one_byte}, peephole {peephole}): got {got:?}, node {expected:?}\n{}",
                                String::from_utf16_lossy(&row.pattern),
                                row.flags,
                                String::from_utf16_lossy(&row.subject).escape_debug(),
                                row.from_end,
                                code.disassemble()
                            ));
                        }
                    }
                }
            }
        }
        (runs, above_0, step_back, from_end, report)
    });
    assert!(
        report.is_empty(),
        "{} differences:\n{}",
        report.len(),
        report.join("\n")
    );
    assert!(
        runs >= 5000 && above_0 >= 4000,
        "{runs} runs, {above_0} from a start above 0"
    );
    assert!(step_back > 0, "no start inside a surrogate pair");
    assert!(from_end > 0, "no end-anchored start");
}

#[test]
fn every_flag_form_assembles() {
    // The flag forms that change the code: the step back to a lead surrogate (u with g or
    // y), the global position update, the sticky start, case folding, multiline.
    for (pattern, f) in [
        ("a.b", "gu"),
        ("a.b", "yu"),
        ("(a)\\1", "gi"),
        ("^a$", "gm"),
        ("\\bfoo\\B", "i"),
        ("(?<=ab)c", "v"),
        ("(?!a)b+", "y"),
    ] {
        for one_byte in [false, true] {
            let units: Vec<u16> = pattern.encode_utf16().collect();
            let parsed = parse(&units, flags(f), kept()).expect("parses");
            let program = compile(
                &parsed,
                flags(f),
                CompileOptions::for_source(one_byte, 10),
                kept(),
            )
            .expect("compiles");
            for peephole in [false, true] {
                let code = assemble(&program, peephole);
                assert!(!code.bytes().is_empty());
                assert_eq!(code.register_count(), program.register_count());
                // Every jump target is the start of a bytecode.
                let starts: Vec<usize> = code.bytecodes().iter().map(|&(pc, _)| pc).collect();
                for &(pc, bc) in &code.bytecodes() {
                    for (i, &(_, ty)) in bc.operands().iter().enumerate() {
                        if ty == crate::bytecode::OperandType::JumpTarget {
                            let t = crate::bytecode::operand(code.bytes(), pc, bc, i) as usize;
                            assert!(
                                starts.contains(&t),
                                "/{pattern}/{f}: {}",
                                code.disassemble()
                            );
                        }
                    }
                }
            }
        }
    }
}

/// The subjects of the node oracle of M8-P3 (`corpus.js`): four fixed strings, the pattern,
/// and the pattern without `\^$.*+?()[]{}|`.
pub(crate) fn oracle_subjects(pattern: &[u16]) -> Vec<Vec<u16>> {
    let mut out: Vec<Vec<u16>> = ["", "aAbBzZ09_ -\n\r\t.$^", "éÉſKİı😀𐀀x", "xaaaaaaaaay"]
        .iter()
        .map(|s| s.encode_utf16().collect())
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

/// The runner against the walker (the step-3 reference, equal to node on the 27,100 rows of
/// M8-P3) on every test262 pair, both forms, with and without the peephole pass.
#[test]
#[ignore = "needs third_party/test262 (scripts/sync-test262.sh); run with --ignored"]
fn bytecode_matches_the_walker_on_the_test262_pairs() {
    let (pairs, runs, skipped, report) = on_big_stack(|| {
        let (pairs, _) = corpus::test262_pairs();
        let (mut runs, mut skipped) = (0usize, 0usize);
        let mut report = Vec::new();
        for pair in &pairs {
            let Some(f) = Flags::parse(&pair.flags) else {
                continue;
            };
            let arena = &Arena::new();
            let Ok(pattern) = parse(&pair.pattern, f, arena) else {
                continue;
            };
            for subject in oracle_subjects(&pair.pattern) {
                let latin1 = subject.iter().all(|&c| c <= 0xff);
                for one_byte in [false, true] {
                    if one_byte && !latin1 {
                        continue;
                    }
                    let options = CompileOptions::for_source(one_byte, pair.pattern.len());
                    let Ok(program) = compile(&pattern, f, options, arena) else {
                        skipped += 1;
                        continue;
                    };
                    let Ok(expected) = Walker::new(&program, &subject, STEPS).exec() else {
                        skipped += 1;
                        continue;
                    };
                    for peephole in [false, true] {
                        let options = AssembleOptions {
                            peephole,
                            ..AssembleOptions::default()
                        };
                        let code = match program.assemble(&FrequencyCollator::default(), options) {
                            Ok(code) => code,
                            Err(e) => {
                                report.push(format!(
                                    "/{}/{}: assemble: {e:?}",
                                    corpus::escape(&pair.pattern),
                                    corpus::escape(&pair.flags)
                                ));
                                continue;
                            }
                        };
                        runs += 1;
                        match runner::exec(&code, &subject, RUN_STEPS) {
                            Ok(got) if got == expected => {}
                            Ok(got) => report.push(format!(
                                "/{}/{} on \"{}\" (one-byte {one_byte}, peephole {peephole}): \
                                 got {got:?}, walker {expected:?}",
                                corpus::escape(&pair.pattern),
                                corpus::escape(&pair.flags),
                                corpus::escape(&subject)
                            )),
                            Err(()) => skipped += 1,
                        }
                    }
                }
            }
        }
        (pairs.len(), runs, skipped, report)
    });
    println!(
        "pairs {pairs}, runs {runs}, skipped (compile error or out of steps) {skipped}, \
         differences {}",
        report.len()
    );
    assert!(runs > 10_000, "{runs} runs");
    assert!(
        report.is_empty(),
        "{} differences:\n{}",
        report.len(),
        report.join("\n")
    );
}

#[test]
fn intrusive_label_chain_resolves_multiple_forward_jumps_and_clone() {
    let mut g = BytecodeGenerator::new(true, kept());
    let fail = g.new_label();
    let hit = g.new_label();
    g.push_backtrack(fail);
    g.load_current_character(0, Some(fail), true, 1, None);
    for ch in *b"abcdef" {
        g.check_character(u32::from(ch), Some(hit));
    }
    g.go_to(Some(fail));
    // Clone mid-assembly while both `hit` (6 linked jumps) and `fail` (3 linked jumps) are unbound.
    let mut cloned = g.clone();
    for builder in [&mut g, &mut cloned] {
        builder.bind(hit);
        builder.write_current_position_to_register(0, 0);
        builder.write_current_position_to_register(1, 1);
        builder.succeed();
        builder.bind(fail);
        builder.fail();
    }
    let c1 = g.finish(2, 0, true);
    let c2 = cloned.finish(2, 0, false);
    assert_eq!(c1, c2);
    for (s, want) in [
        ("a", Some(vec![Some((0, 1))])),
        ("d", Some(vec![Some((0, 1))])),
        ("f", Some(vec![Some((0, 1))])),
        ("z", None),
        ("", None),
    ] {
        let u: Vec<u16> = s.encode_utf16().collect();
        assert_eq!(runner::exec(&c1, &u, RUN_STEPS), Ok(want), "{s:?}");
    }
}

#[test]
fn long_loop_chain_assembles_and_peephole_optimizes_cleanly() {
    let source = format!("^{}$", "a*b*".repeat(400));
    let parsed = parse_str(&source, Flags::default(), kept()).expect("parse");
    let prog = compile(
        &parsed,
        Flags::default(),
        CompileOptions::for_source(true, source.len()),
        kept(),
    )
    .expect("compile");
    let code = assemble(&prog, true);
    crate::interpreter::verify(&code).expect("valid bytecode");
    let subject: Vec<u16> = "aaabbb".encode_utf16().collect();
    assert_eq!(
        runner::exec(&code, &subject, RUN_STEPS),
        Ok(Some(vec![Some((0, 6))]))
    );
}

/// What stays of a compile has no spare room, also when most of the graph makes no bytecode.
#[test]
fn the_lists_that_stay_have_their_exact_size() {
    let unreachable = format!("^[]{}", r"\p{L}".repeat(30));
    for (source, f) in [
        (unreachable.as_str(), "u"),
        ("abc|[^x-z]*?[0-9a-f]{2,}\\b(foo|bar)+$", "i"),
        ("(?:[a-z]+@)?[^@]*x|\\w+y", ""),
        // Not each of the loops gets a skip.
        ("(?:foo|bar|quux)\\d+(?:\\.\\d+)?", ""),
    ] {
        for one_byte in [false, true] {
            let options = CompileOptions::for_source(one_byte, source.len());
            let parsed = parse_str(source, flags(f), kept()).expect("parses");
            let program = compile(&parsed, flags(f), options, kept()).expect("compiles");
            let code = assemble(&program, true);
            crate::interpreter::verify(&code).expect("valid bytecode");
            let ops = crate::interpreter::decode::decode(&code, kept());
            assert_eq!(ops.steps.len(), code.bytecodes().len());
            assert_eq!(ops.steps.capacity(), ops.steps.len(), "/{source}/{f}");
            assert_eq!(ops.tables.capacity(), ops.tables.len(), "/{source}/{f}");
            assert_eq!(ops.scans.capacity(), ops.scans.len(), "/{source}/{f}");
            assert_eq!(ops.skips.capacity(), ops.skips.len(), "/{source}/{f}");
            assert_eq!(ops.masked.capacity(), ops.masked.len(), "/{source}/{f}");
            assert_eq!(ops.masked3.capacity(), ops.masked3.len(), "/{source}/{f}");
        }
    }
}

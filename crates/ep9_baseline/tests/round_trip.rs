//! The finalizer round trip of the translator (H38 R17; the T1 S4 design sections 8 and 18
//! row 4) and the R9 site walk, for every function of the corpus on both targets.
//!
//! | Check | Rule |
//! |---|---|
//! | `finalize_unit` takes the text with no finding (`check_text`, `check_register_loads`), and `zero_text_relocations` holds | R17, H34 (unit text, 1-load table form K4) |
//! | the aarch64 entry is `bti c` (checked by hand: the S4b text runs with no `has_pads`, route UNIT-PADS-WIRING, O-11) | MC-w23-15 |
//! | `finalize_jit` at 2 addresses gives the same text, and it is the unit text | R3, R17 (one body for JIT and unit text) |
//! | each relocation is a Local label or a Runtime entry | R3 (no absolute address) |
//! | the site table parses, its pcs are inside the code, each instruction start has its pc, and each table call maps to the bytecode offset it passes | R9 |
//! | the unwind rows are in text order and inside the text | the record of the enter and return seams |
//! | the static share of the corpus (printed with `--nocapture`): each instruction has 1 class | the share report (section 10, static form) |

mod common;

use common::{CORPUS, Jit, Unit, request, unit};
use ep9_baseline::ops::UnwindRow;
use ep9_baseline::{Arch, DataReg, translate};
use ep9_masm::{A64_BTI_C, RelocKind, finalize_jit, finalize_unit, zero_text_relocations};
use ep9_unit::sites::SiteTable;

fn row_at(r: &UnwindRow) -> u32 {
    match *r {
        UnwindRow::Cfa { at, .. }
        | UnwindRow::Saved { at, .. }
        | UnwindRow::Restored { at, .. }
        | UnwindRow::Remember { at }
        | UnwindRow::RestoreState { at }
        | UnwindRow::Push { at, .. }
        | UnwindRow::Alloc { at, .. } => at,
    }
}

#[test]
fn every_function_round_trips_through_both_finalizers() {
    let mut functions = 0;
    for src in CORPUS {
        let u = unit(src);
        for (i, f) in u.functions.iter().enumerate() {
            for arch in [Arch::A64, Arch::X64] {
                let what = format!("{src}: function {i} {arch:?}");
                let t = translate(&request(f, arch, DataReg::UnitRw { slot: 3 }))
                    .unwrap_or_else(|e| panic!("{what}: {e:?}"));
                for r in &t.desc.relocs {
                    let k = r.kind();
                    assert!(
                        matches!(k, Some(RelocKind::Local | RelocKind::Runtime)),
                        "{what}: relocation {r:?}"
                    );
                }
                let code =
                    finalize_unit(&t.desc, &Unit).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                zero_text_relocations(&code).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                let text = code.text();
                if arch == Arch::A64 {
                    assert_eq!(text[..4], A64_BTI_C.to_le_bytes(), "{what}: the entry pad");
                }
                let j1 = finalize_jit(&t.desc, &Jit { at: 0x10_0000 }).expect("jit 1");
                let j2 = finalize_jit(
                    &t.desc,
                    &Jit {
                        at: 0x7f00_1234_5000,
                    },
                )
                .expect("jit 2");
                assert_eq!(j1.text, j2.text, "{what}: R3");
                assert_eq!(j1.text, text, "{what}: the JIT text is the unit text");

                // R9: the site walk.
                let table = SiteTable::parse(&t.sites).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                table
                    .check_code_len(text.len() as u32)
                    .unwrap_or_else(|e| panic!("{what}: {e:?}"));
                let mut last = None;
                for insn in ep9_bytecode::Instructions::new(&f.bytecode) {
                    let off = insn.expect("verified code decodes").offset;
                    let pc = table
                        .pc_of(off)
                        .unwrap_or_else(|| panic!("{what}: no site at offset {off}"));
                    assert!(last < Some(pc), "{what}: the instruction pcs rise");
                    last = Some(pc);
                }
                assert!(!t.calls.is_empty(), "{what}: a function makes table calls");
                for c in &t.calls {
                    assert_eq!(
                        table.offset_of(c.ret - 1),
                        Some(c.off),
                        "{what}: the call to entry {} returning at {}",
                        c.entry,
                        c.ret
                    );
                }

                let ats: Vec<u32> = t.unwind.iter().map(row_at).collect();
                assert!(ats.windows(2).all(|w| w[0] <= w[1]), "{what}: {ats:?}");
                assert!(ats.iter().all(|&a| a as usize <= text.len()), "{what}");
                functions += 1;
            }
        }
    }
    assert!(functions >= 2 * CORPUS.len());
}

/// The JIT form of the data register (2 loads from the frame's FunctionInfo word) and the
/// count flag finalize too; the count adds 1 instruction group per instruction.
#[test]
fn the_vector_form_and_the_count_flag() {
    let u = unit(CORPUS[1]);
    let f = &u.functions[1];
    for arch in [Arch::A64, Arch::X64] {
        let r = request(f, arch, DataReg::Vector);
        let plain = translate(&r).expect("plain");
        let counted = translate(&ep9_baseline::CompileRequest { count: true, ..r }).expect("count");
        assert!(counted.desc.text.len() > plain.desc.text.len());
        finalize_jit(&counted.desc, &Jit { at: 0x4000 }).expect("jit");
        finalize_unit(&counted.desc, &Unit).expect("unit");
        let s = plain.share;
        assert!(s.inline > 0 && s.step + s.family + s.seam > 0, "{s:?}");
    }
}

/// The static share report of the corpus (S4 design section 10, the static form: counts of
/// instructions, not of runs). Each instruction has exactly 1 class, so the 4 counts add up
/// to the instruction count.
#[test]
fn the_static_share_report() {
    let mut total = ep9_baseline::Share::default();
    let mut instructions = 0u32;
    for src in CORPUS {
        let u = unit(src);
        for f in &u.functions {
            let t = translate(&request(f, Arch::A64, DataReg::Vector)).expect("translates");
            let s = t.share;
            let n = ep9_bytecode::Instructions::new(&f.bytecode).count() as u32;
            assert_eq!(s.inline + s.family + s.step + s.seam, n, "{src}");
            instructions += n;
            total.inline += s.inline;
            total.family += s.family;
            total.step += s.step;
            total.seam += s.seam;
        }
    }
    let pct = |x: u32| 100.0 * f64::from(x) / f64::from(instructions);
    println!(
        "T1 S4b static share of {instructions} corpus instructions: I {:.1}% F {:.1}% S {:.1}% seam {:.1}%",
        pct(total.inline),
        pct(total.family),
        pct(total.step),
        pct(total.seam)
    );
    assert!(total.inline > 0 && total.family > 0 && total.step > 0 && total.seam > 0);
}

/// A test leave (rule R1) at each instruction start compiles and finalizes.
#[test]
fn a_leave_at_each_boundary_finalizes() {
    let u = unit(CORPUS[1]);
    let f = &u.functions[1];
    for insn in ep9_bytecode::Instructions::new(&f.bytecode) {
        let off = insn.expect("decodes").offset;
        for arch in [Arch::A64, Arch::X64] {
            let mut r = request(f, arch, DataReg::Vector);
            r.tests.leave_at = Some(off);
            let t = translate(&r).unwrap_or_else(|e| panic!("{arch:?} {off}: {e:?}"));
            finalize_unit(&t.desc, &Unit).unwrap_or_else(|e| panic!("{arch:?} {off}: {e:?}"));
        }
    }
}

/// Every table call passes an instruction start (the H13 offset rule; the `# Safety` lines of
/// RuntimeTable entries 14-21, which decode at the offset): for each function of the corpus
/// and of a source with a `Wide` and an `ExtraWide` instruction, on both targets and in both
/// data forms, the offset of each call is the offset of an instruction of `Instructions` (for
/// a prefixed one, its prefix byte), and some calls are at a prefixed instruction.
#[test]
fn every_table_call_passes_an_instruction_start() {
    use ep9_bytecode::{Instructions, Opcode, OperandScale};
    use std::collections::HashMap;
    const WIDE: &str = "function w(x) { return (x + 1000) * 70000; } w(2);";
    let ops: Vec<(Opcode, OperandScale)> = unit(WIDE)
        .functions
        .iter()
        .flat_map(|f| Instructions::new(&f.bytecode))
        .map(|i| i.expect("verified code decodes"))
        .map(|i| (i.opcode, i.scale))
        .collect();
    assert!(
        ops.contains(&(Opcode::AddSmi, OperandScale::Wide))
            && ops.contains(&(Opcode::MulSmi, OperandScale::ExtraWide)),
        "the prefixed instructions of {WIDE}: {ops:?}"
    );
    let mut prefixed = 0;
    for src in CORPUS.iter().copied().chain([WIDE]) {
        let u = unit(src);
        for (i, f) in u.functions.iter().enumerate() {
            let starts: HashMap<u32, OperandScale> = Instructions::new(&f.bytecode)
                .map(|insn| insn.expect("verified code decodes"))
                .map(|insn| (insn.offset, insn.scale))
                .collect();
            for arch in [Arch::A64, Arch::X64] {
                for data in [DataReg::Vector, DataReg::UnitRw { slot: 3 }] {
                    let what = format!("{src}: function {i} {arch:?} {data:?}");
                    let t = translate(&request(f, arch, data))
                        .unwrap_or_else(|e| panic!("{what}: {e:?}"));
                    for c in &t.calls {
                        let scale = starts.get(&c.off).unwrap_or_else(|| {
                            panic!(
                                "{what}: the call to entry {} passes offset {}, which is not \
                                 an instruction start",
                                c.entry, c.off
                            )
                        });
                        prefixed += usize::from(*scale != OperandScale::Single);
                    }
                }
            }
        }
    }
    assert!(prefixed > 0, "no table call at a prefixed instruction");
}

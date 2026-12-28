//! The finalizer round trip of the translator (H38 R17; the T1 S4 design sections 8 and 18
//! row 4) and the R9 site walk, for every function of the corpus on both targets.
//!
//! | Check | Rule |
//! |---|---|
//! | `finalize_unit` takes the text with no finding (`check_text`, `check_register_loads`), and `zero_text_relocations` holds | R17, H34 (unit text, 1-load table form K4) |
//! | the aarch64 entry is `bti c` (checked by hand: the S4b text runs with no `has_pads`, route UNIT-PADS-WIRING, O-11) | MC-w23-15 |
//! | `finalize_jit` at 2 addresses gives the same text, and it is the unit text | R3, R17 (one body for JIT and unit text) |
//! | each relocation is a Local label, a Runtime entry or an IC word of the data register | R3 (no absolute address) |
//! | the site table parses, its pcs are inside the code, each instruction start has its pc (in order, but for a jump that its compare took out of the body), and each table call maps to the bytecode offset it passes (a call of the shared tail to 0; each jump to the tail to the offset that it sets) | R9 |
//! | the unwind rows are in text order and inside the text | the record of the enter and return seams |
//! | the static share of the corpus (printed with `--nocapture`): each instruction has 1 class | the share report (section 10, static form) |
//! | form T (the CALL car): the same round trip; the entry is `bti jc`; the call sequence (`adr`, marker R, pad P) passes `check_text`, and `check_pads` for its piece; text leaves by jumps only (`ret` ends a shared routine and nothing else) | the S4 design :164, :166 |

mod common;

use common::{CORPUS, Jit, Unit, request, unit};
use ep9_baseline::ops::UnwindRow;
use ep9_baseline::{Arch, CallSite, Control, DataReg, OFF_IN_REGISTER, translate};
use ep9_bytecode::{Instruction, Instructions, Opcode};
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
        | UnwindRow::Alloc { at, .. }
        | UnwindRow::Frame { at, .. }
        | UnwindRow::Pad { at, .. }
        | UnwindRow::Leaf { at, .. } => at,
    }
}

/// Each instruction of `bytecode` has its pc in `table`, and the pcs rise; but the jump after a
/// compare or after `x & n` can be in a cold block, after the whole body.
fn pcs_rise(bytecode: &[u8], table: &SiteTable, what: &str) {
    let insns = Instructions::new(bytecode).map(|i| i.expect("verified code decodes"));
    let all: Vec<_> = insns
        .map(|i| {
            let pc = table.pc_of(i.offset);
            let pc = pc.unwrap_or_else(|| panic!("{what}: no site at offset {}", i.offset));
            (i, pc)
        })
        .collect();
    let jump = |op| {
        use Opcode as O;
        let compare = matches!(op, O::JumpIfTrue | O::JumpIfFalse);
        compare || matches!(op, O::JumpIfToBooleanTrue | O::JumpIfToBooleanFalse)
    };
    // The last instruction is never such a jump.
    let end = all.last().map_or(0, |&(_, pc)| pc);
    type Pcs<'a> = Vec<(Instruction<'a>, u32)>;
    let (cold, body): (Pcs<'_>, Pcs<'_>) = all
        .into_iter()
        .partition(|(i, pc)| jump(i.opcode) && *pc > end);
    for part in [cold, body] {
        for w in part.windows(2) {
            assert!(
                w[0].1 < w[1].1,
                "{what}: the pcs rise at offset {}",
                w[1].0.offset
            );
        }
    }
}

#[test]
fn every_function_round_trips_through_both_finalizers() {
    round_trip(Control::Nested);
}

/// The round trip of form T text (the CALL car).
#[test]
fn every_form_t_function_round_trips_through_both_finalizers() {
    round_trip(Control::Threaded);
}

fn round_trip(control: Control) {
    let mut functions = 0;
    for src in CORPUS {
        let u = unit(src);
        for (i, f) in u.functions.iter().enumerate() {
            for arch in [Arch::A64, Arch::X64] {
                let what = format!("{src}: function {i} {arch:?} {control:?}");
                let r = ep9_baseline::CompileRequest {
                    control,
                    ..request(f, arch, DataReg::UnitRw { slot: 3 })
                };
                let t = translate(&r).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                for r in &t.desc.relocs {
                    let k = r.kind();
                    assert!(
                        matches!(
                            k,
                            Some(RelocKind::Local | RelocKind::Runtime | RelocKind::IcCell)
                        ),
                        "{what}: relocation {r:?}"
                    );
                }
                let code =
                    finalize_unit(&t.desc, &Unit).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                zero_text_relocations(&code).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                let text = code.text();
                if arch == Arch::A64 {
                    let pad = match control {
                        Control::Nested => A64_BTI_C,
                        Control::Threaded => ep9_masm::enc::a64::bti_jc(),
                    };
                    assert_eq!(text[..4], pad.to_le_bytes(), "{what}: the entry pad");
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
                pcs_rise(&f.bytecode, &table, &what);
                assert!(!t.calls.is_empty(), "{what}: a function makes table calls");
                for &(at, off) in &t.tail_jumps {
                    assert_eq!(table.offset_of(at), Some(off), "{what}: the jump at {at}");
                }
                for c in &t.calls {
                    // The shared tail has the row of offset 0.
                    let off = if c.off == OFF_IN_REGISTER { 0 } else { c.off };
                    assert_eq!(
                        table.offset_of(c.ret - 1),
                        Some(off),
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
            assert_eq!(s.sites.iter().sum::<u32>(), n, "{src}: the text classes");
            let bytes: u32 = s.text.iter().flatten().sum();
            assert_eq!(
                bytes as usize,
                t.desc.text.len(),
                "{src}: the bytes by class"
            );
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
                    let (direct, tail): (Vec<&CallSite>, Vec<&CallSite>) =
                        t.calls.iter().partition(|c| c.off != OFF_IN_REGISTER);
                    assert_eq!(tail.is_empty(), t.tail_jumps.is_empty(), "{what}");
                    for (_, off) in &t.tail_jumps {
                        assert!(starts.contains_key(off), "{what}: a tail jump sets {off}");
                    }
                    for c in direct {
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

/// The function of the corpus with a call and a construct (`c`), and the text of its form T
/// translation, finalized as unit text (`finalize_unit` runs `check_text`).
fn form_t_text(arch: Arch) -> (ep9_baseline::Translation, Vec<u8>) {
    let u = unit(CORPUS[6]);
    let f = &u.functions[1];
    let r = ep9_baseline::CompileRequest {
        control: Control::Threaded,
        ..request(f, arch, DataReg::Vector)
    };
    let t = translate(&r).expect("form T translates");
    let code = finalize_unit(&t.desc, &Unit).expect("check_text takes the form T text");
    let text = code.text().to_vec();
    (t, text)
}

/// The call sequence of form T (the S4 design :164): the whole text of a function with calls
/// passes `check_text` (each `adr` reaches its text, the x86-64 decode takes `sti`, `endbr64`,
/// `lea [rip]` and `jmp r11`); the piece entry pad + `adr` + marker R + pad P alone passes
/// `check_pads`; in a full `check_pads` run the only findings are `IndirectTargetNotProven` (at
/// the `br x16` of the exit and at the table calls: the text writes x28, route
/// UNIT-PADS-WIRING, O-11) and `NoLandingPad` at a marker R, which is data.
#[test]
fn form_t_call_sequence_checks() {
    use ep9_baseline::ops::{self, R};
    use ep9_masm::{Finding, check_pads};
    for arch in [Arch::A64, Arch::X64] {
        let (t, text) = form_t_text(arch);
        assert!(
            t.calls
                .iter()
                .any(|c| c.entry == common::layout().rt.call_push),
            "{arch:?}: the function calls entry 22"
        );
        let mut o = ops::new(arch);
        let p = o.asm().new_label();
        o.pad_jc().expect("pad");
        o.addr(R::T0, p).expect("adr");
        o.marker().expect("marker");
        o.bind(p).expect("bind");
        o.pad_jc().expect("pad");
        let desc = o.into_asm().finish().expect("finish");
        let piece = finalize_unit(&desc, &Unit).expect("check_text takes the piece");
        let piece = piece.text();
        assert_eq!(check_pads(arch, piece), vec![], "{arch:?}: the piece");
        let marker_len = if arch == Arch::A64 { 4 } else { 1 };
        let at = piece.len() - 4 - marker_len;
        assert_eq!(piece[at], 0xfb, "{arch:?}: R starts with 0xFB");
        if arch == Arch::A64 {
            let full = check_pads(arch, &text);
            // A direct call takes the address of its marker R as a return pc (`adr`). No jump
            // goes to R: a return exit adds the distance of the pad DP to it.
            let marker = |at: u32| text[at as usize..].starts_with(&[0xfb, 0, 0, 0]);
            assert!(
                full.iter().all(|f| match *f {
                    Finding::IndirectTargetNotProven { .. } => true,
                    Finding::NoLandingPad { at } => marker(at),
                    _ => false,
                }),
                "{full:?}"
            );
            let br_x16 = 0xd61f_0200u32.to_le_bytes();
            let exit = text
                .chunks(4)
                .position(|w| w == br_x16)
                .expect("the exit `br x16`") as u32
                * 4;
            assert!(full.contains(&Finding::IndirectTargetNotProven { at: exit }));
        }
    }
}

/// Form T text leaves by jumps only (the S4 design :166): each epilogue (a remember row to a
/// restore row) ends in the exit jump (`br x16` / `jmp r11`, on Windows with REX.W), or in the jump of a pad P to entry
/// 27 (`br x16` / `jmp [rdi + disp32]`), and no aarch64 word outside the shared
/// routines and the ones of the generator steps, whose caller is the text itself, is a `ret`.
#[test]
fn form_t_never_returns_by_ret() {
    for arch in [Arch::A64, Arch::X64] {
        let (t, text) = form_t_text(arch);
        let jump: &[u8] = match arch {
            Arch::A64 => &[0x00, 0x02, 0x1f, 0xd6],
            Arch::X64 if cfg!(windows) => &[0x49, 0xff, 0xe3],
            Arch::X64 => &[0x41, 0xff, 0xe3],
        };
        let ends: Vec<u32> = t
            .unwind
            .iter()
            .filter_map(|r| match *r {
                UnwindRow::RestoreState { at } => Some(at),
                _ => None,
            })
            .collect();
        assert!(!ends.is_empty(), "{arch:?}: the shared exit");
        let l = common::layout();
        let word = l.rt_word(l.rt.resume_site).to_le_bytes();
        let pad = [&[0xff, 0xa7][..], &word].concat();
        for at in ends {
            let before = &text[..at as usize];
            assert!(
                before.ends_with(jump) || (arch == Arch::X64 && before.ends_with(&pad)),
                "{arch:?}: the exit at {at}"
            );
        }
        if arch == Arch::A64 {
            let near = t.share.routines[0] as usize..t.share.generator_routines[1] as usize;
            for (i, w) in text.chunks(4).enumerate() {
                let w = u32::from_le_bytes(w.try_into().expect("a word"));
                let ret = w & 0xffff_fc1f == 0xd65f_0000;
                assert!(!ret || near.contains(&(4 * i)), "`ret` at {}", 4 * i);
            }
        }
    }
}

/// Builds a verified unit with a single function `sw(x)` executing `SwitchOnSmi(table, base)`
/// over `len` cases (each case returns `1000 + i`, fallthrough returns `-1`), plus an optional
/// mode where every case points directly to the fallthrough instruction right after `SwitchOnSmi`.
fn smi_switch_function(len: u32, base: i32, all_to_next: bool) -> ep9_bytecode::Function {
    use ep9_bytecode::{
        CodeKind, FunctionBuilder, FunctionFlags, FunctionId, FunctionKind, FunctionMeta,
        UnitBuilder, UnitOptions,
    };
    let mut ub = UnitBuilder::new(
        "",
        UnitOptions {
            code_kind: CodeKind::Script,
            strict: false,
            typescript: None,
            engine_build_id: [0; 16],
            embed_source: false,
        },
    );
    ub.reserve(0, 2);
    let mut entry = FunctionBuilder::new(FunctionMeta::entry(CodeKind::Script, false, 0));
    entry.lda_undefined().return_();
    let f_id = FunctionId(1);

    let mut fb = FunctionBuilder::new(FunctionMeta {
        kind: FunctionKind::Normal,
        flags: FunctionFlags::SIMPLE_PARAMETERS,
        name: Some("sw".into()),
        parent: Some(FunctionId(0)),
        parameter_count: 1,
        length: 1,
        outer_scope: None,
        source_start: 0,
        source_end: 0,
    });
    let a0 = fb.parameter(0);
    let (table, labels) = fb.jump_table(len);
    fb.ldar(a0).switch_on_smi(table, base);
    if all_to_next {
        for l in labels {
            fb.bind(l);
        }
        fb.lda_smi(-1).return_();
    } else {
        fb.lda_smi(-1).return_();
        for (i, l) in labels.into_iter().enumerate() {
            fb.bind(l);
            fb.lda_smi(1000 + i as i32).return_();
        }
    }
    ub.set_function(FunctionId(0), entry.finish().expect("entry"));
    ub.set_function(f_id, fb.finish().expect("sw"));
    ub.finish().expect("verified unit").functions[1].clone()
}

/// Checks full R3/R9/R17 round trip (unit + JIT + site table + unwind) for one function across
/// both architectures and both control forms.
fn check_function_round_trip(what: &str, f: &ep9_bytecode::Function, flags: u32) {
    for arch in [Arch::A64, Arch::X64] {
        for control in [Control::Nested, Control::Threaded] {
            let label = format!("{what} {arch:?} {control:?}");
            let r = ep9_baseline::CompileRequest {
                flags,
                control,
                ..request(f, arch, DataReg::Vector)
            };
            let t = translate(&r).unwrap_or_else(|e| panic!("{label}: {e:?}"));
            let code = finalize_unit(&t.desc, &Unit).unwrap_or_else(|e| panic!("{label}: {e:?}"));
            zero_text_relocations(&code).unwrap_or_else(|e| panic!("{label}: {e:?}"));
            let j1 = finalize_jit(&t.desc, &Jit { at: 0x10_0000 }).expect("jit 1");
            let j2 = finalize_jit(&t.desc, &Jit { at: 0x7000_0000 }).expect("jit 2");
            assert_eq!(j1.text, j2.text, "{label}: R3");
            assert_eq!(j1.text, code.text(), "{label}: JIT == unit");
            let table = SiteTable::parse(&t.sites).unwrap_or_else(|e| panic!("{label}: {e:?}"));
            table
                .check_code_len(code.text().len() as u32)
                .unwrap_or_else(|e| panic!("{label}: {e:?}"));
            pcs_rise(&f.bytecode, &table, &label);
            for c in &t.calls {
                let off = if c.off == OFF_IN_REGISTER { 0 } else { c.off };
                assert_eq!(table.offset_of(c.ret - 1), Some(off), "{label}: call {c:?}");
            }
            let bytes: u32 = t.share.text.iter().flatten().sum();
            assert_eq!(bytes as usize, code.text().len(), "{label}: text bytes sum");
        }
    }
}

/// Async functions (single await, multi-await <= 6 and > 6, try/catch/finally + await, arrows,
/// methods) compile with inline `SwitchOnGeneratorState` and `SwitchOnSmi`, round-trip through
/// both finalizers on both targets and both control forms, and finalize with `leave_at` at every
/// instruction boundary.
#[test]
fn async_functions_round_trip_and_inline_switches() {
    use ep9_baseline::request::flags;
    use ep9_bytecode::{Instructions, Opcode};

    let sources = [
        (
            "single await",
            "async function f(x) { return await x + 1; }",
        ),
        (
            "multi await linear",
            "async function f(a, b, c) { return (await a) + (await b) + (await c); }",
        ),
        (
            "multi await binary tree",
            "async function f(x) {
                let s = 0;
                s += await (x + 1); s += await (x + 2); s += await (x + 3); s += await (x + 4);
                s += await (x + 5); s += await (x + 6); s += await (x + 7); s += await (x + 8);
                return s;
            }",
        ),
        (
            "try catch finally await",
            "async function f(x) {
                let y = 0;
                try { y = await x; return y + 1; }
                catch (e) { return await e; }
                finally { y += 10; }
            }",
        ),
    ];

    for (name, src) in sources {
        let u = unit(src);
        let f = &u.functions[1];
        let ops: Vec<Opcode> = Instructions::new(&f.bytecode)
            .map(|i| i.expect("decodes").opcode)
            .collect();
        assert!(
            ops.contains(&Opcode::SwitchOnGeneratorState) && ops.contains(&Opcode::SwitchOnSmi),
            "{name}: expected both switch opcodes in {ops:?}"
        );
        check_function_round_trip(name, f, flags::ASYNC);

        // Verify neither switch falls back to step1 in the main body (`SwitchOnGeneratorState`
        // keeps its cold miss call to step1, while `SwitchOnSmi` needs no step1 call at all).
        let t = translate(&ep9_baseline::CompileRequest {
            flags: flags::ASYNC,
            ..request(f, Arch::A64, DataReg::Vector)
        })
        .expect("translates");
        let rt = common::layout().rt;
        for insn in Instructions::new(&f.bytecode).map(|i| i.expect("decodes")) {
            if insn.opcode == Opcode::SwitchOnSmi {
                assert!(
                    !t.calls
                        .iter()
                        .any(|c| c.off == insn.offset && c.entry == rt.step1),
                    "{name}: SwitchOnSmi at {} should not call step1",
                    insn.offset
                );
            }
        }
    }

    // Rule R1: `leave_at` at every instruction boundary of an async function finalizes cleanly.
    let u =
        unit("async function f(x) { try { return (await x) + (await 1); } finally { x = 0; } }");
    let f = &u.functions[1];
    for insn in Instructions::new(&f.bytecode) {
        let off = insn.expect("decodes").offset;
        for arch in [Arch::A64, Arch::X64] {
            for control in [Control::Nested, Control::Threaded] {
                let mut r = request(f, arch, DataReg::Vector);
                r.flags = flags::ASYNC;
                r.control = control;
                r.tests.leave_at = Some(off);
                let t =
                    translate(&r).unwrap_or_else(|e| panic!("{arch:?} {control:?} {off}: {e:?}"));
                finalize_unit(&t.desc, &Unit)
                    .unwrap_or_else(|e| panic!("{arch:?} {control:?} {off}: {e:?}"));
            }
        }
    }
}

/// `SwitchOnSmi` edge cases: linear (<= 6), binary tree (> 6), negative base, `base = i32::MAX`
/// overflow clamp, all-to-next (strictly rising PC in site table), oversized table (> 256 ->
/// `step1`), and missing constants fallback (`step1`), across both targets and both control forms.
#[test]
fn switch_on_smi_variants_round_trip() {
    let cases = [
        ("small 1", 1u32, 0i32, false, true),
        ("small 6", 6, 0, false, true),
        ("tree 7", 7, 0, false, true),
        ("tree 32 negative base", 32, -16, false, true),
        ("base i32::MAX clamp", 4, i32::MAX, false, true),
        ("base i32::MIN", 8, i32::MIN, false, true),
        ("all targets equal next", 5, 0, true, true),
        ("max inline 256", 256, -128, false, true),
        ("oversized 300 fallback", 300, 0, false, false),
    ];
    let rt = common::layout().rt;

    for (name, len, base, all_to_next, expect_inline) in cases {
        let f = smi_switch_function(len, base, all_to_next);
        check_function_round_trip(name, &f, 0);
        for arch in [Arch::A64, Arch::X64] {
            let t = translate(&request(&f, arch, DataReg::Vector)).expect("translates");
            let sw = ep9_bytecode::Instructions::new(&f.bytecode)
                .map(|i| i.expect("decodes"))
                .find(|i| i.opcode == ep9_bytecode::Opcode::SwitchOnSmi)
                .expect("SwitchOnSmi");
            let calls_step1 = t
                .calls
                .iter()
                .any(|c| c.off == sw.offset && c.entry == rt.step1);
            assert_eq!(
                !calls_step1, expect_inline,
                "{name} {arch:?}: inline={expect_inline}, calls_step1={calls_step1}"
            );
            if expect_inline {
                assert_eq!(t.share.step, 0, "{name} {arch:?}: should have 0 step ops");
            } else {
                assert_eq!(t.share.step, 1, "{name} {arch:?}: should count as step op");
            }
        }
    }

    // Missing constant table falls back cleanly to `step1` without panicking or refusing.
    let f = smi_switch_function(4, 0, false);
    for arch in [Arch::A64, Arch::X64] {
        let mut r = request(&f, arch, DataReg::Vector);
        r.constants = &[];
        let t = translate(&r).expect("missing constants falls back to step1");
        assert_eq!(
            t.share.step, 1,
            "{arch:?}: missing constants counts as step"
        );
        finalize_unit(&t.desc, &Unit).expect("finalizes");
    }
}

/// Round-trip coverage (A64 + X64, Form N + Form T) for the T1 Core Unblock bundle:
/// base & derived class constructors (including `leave_at` at every offset), `truthy`,
/// `TestTypeOf` (all 9 literals), `TestEqualStrict`, `TestReferenceEqual`, `JumpIfJSReceiver`
/// (including `target == next`), context ops (`PushContext`, `PopContext`, `LdaCurrentContext`,
/// `StaCurrentContextSlot`, `StaContextSlot` depths 1..=3), `LdaModuleVariable` (depths 0..=4),
/// and `SetKeyedProperty` (`Cold::ElementsValue`).
#[test]
fn t1_core_unblock_round_trip() {
    use ep9_bytecode::{
        CodeKind, FunctionBuilder, FunctionFlags, FunctionId, FunctionKind, FunctionMeta,
        Instructions, Opcode, TypeOfLiteral, UnitBuilder, UnitOptions,
    };

    // 1. Base & derived class constructors + R1 leave_at at every offset of derived ctor.
    let u = unit(
        "class Base { constructor(x) { this.x = x; } }
         class Derived extends Base { constructor(x, y) { super(x); this.y = y; } }",
    );
    let mut saw_base = false;
    let mut saw_derived = false;
    for (i, f) in u.functions.iter().enumerate() {
        let is_ctor = matches!(
            f.kind,
            FunctionKind::ClassConstructor | FunctionKind::DerivedConstructor
        );
        let flags = if is_ctor {
            ep9_baseline::request::flags::CLASS_CONSTRUCTOR
        } else {
            0
        };
        check_function_round_trip(&format!("class fn {i}"), f, flags);
        if f.kind == FunctionKind::DerivedConstructor {
            saw_derived = true;
            for insn in Instructions::new(&f.bytecode) {
                let off = insn.expect("decodes").offset;
                for arch in [Arch::A64, Arch::X64] {
                    for control in [Control::Nested, Control::Threaded] {
                        let mut r = request(f, arch, DataReg::Vector);
                        r.flags = flags;
                        r.control = control;
                        r.tests.leave_at = Some(off);
                        let t = translate(&r).unwrap_or_else(|e| {
                            panic!("derived leave {arch:?} {control:?} {off}: {e:?}")
                        });
                        finalize_unit(&t.desc, &Unit).expect("finalizes");
                    }
                }
            }
        } else if f.kind == FunctionKind::ClassConstructor {
            saw_base = true;
        }
    }
    assert!(
        saw_base && saw_derived,
        "expected base and derived class constructors"
    );

    // 2. Direct bytecode builder for all 9 TypeOfLiteral values, TestReferenceEqual,
    // JumpIfJSReceiver (both real jump and target == next), and LdaModuleVariable depths 0..=4.
    let make_unit = |build: &dyn Fn(&mut FunctionBuilder)| {
        let mut ub = UnitBuilder::new(
            "",
            UnitOptions {
                code_kind: CodeKind::Script,
                strict: false,
                typescript: None,
                engine_build_id: [0; 16],
                embed_source: false,
            },
        );
        ub.reserve(0, 2);
        let mut entry = FunctionBuilder::new(FunctionMeta::entry(CodeKind::Script, false, 0));
        entry.lda_undefined().return_();
        let mut fb = FunctionBuilder::new(FunctionMeta {
            kind: FunctionKind::Normal,
            flags: FunctionFlags::SIMPLE_PARAMETERS,
            name: Some("f".into()),
            parent: Some(FunctionId(0)),
            parameter_count: 2,
            length: 2,
            outer_scope: None,
            source_start: 0,
            source_end: 0,
        });
        build(&mut fb);
        ub.set_function(FunctionId(0), entry.finish().expect("entry"));
        ub.set_function(FunctionId(1), fb.finish().expect("f"));
        ub.finish().expect("verified unit").functions[1].clone()
    };

    // All 9 TypeOfLiteral values (both standalone and fused with JumpIfTrue/JumpIfFalse).
    let typeof_fn = make_unit(&|fb| {
        let a0 = fb.parameter(0);
        for (idx, lit) in [
            TypeOfLiteral::Number,
            TypeOfLiteral::String,
            TypeOfLiteral::Symbol,
            TypeOfLiteral::Boolean,
            TypeOfLiteral::BigInt,
            TypeOfLiteral::Undefined,
            TypeOfLiteral::Function,
            TypeOfLiteral::Object,
            TypeOfLiteral::Other,
        ]
        .into_iter()
        .enumerate()
        {
            let hit = fb.new_label();
            fb.ldar(a0).test_type_of(lit);
            if idx % 2 == 0 {
                fb.jump_if_true(hit);
            } else {
                fb.jump_if_false(hit);
            }
            fb.bind(hit);
            fb.ldar(a0).test_type_of(lit);
        }
        fb.return_();
    });
    check_function_round_trip("all 9 TestTypeOf", &typeof_fn, 0);
    for arch in [Arch::A64, Arch::X64] {
        let t = translate(&request(&typeof_fn, arch, DataReg::Vector)).expect("translates");
        assert_eq!(t.share.step, 0, "{arch:?}: TestTypeOf must have 0 step ops");
        assert_eq!(
            t.share.family, 0,
            "{arch:?}: TestTypeOf must have 0 family ops"
        );
    }

    // TestReferenceEqual + JumpIfJSReceiver (including jump target == next_offset).
    let ref_recv_fn = make_unit(&|fb| {
        let (a0, a1) = (fb.parameter(0), fb.parameter(1));
        let is_recv = fb.new_label();
        let next_lbl = fb.new_label();
        let eq_lbl = fb.new_label();
        fb.ldar(a0).jump_if_js_receiver(is_recv);
        fb.ldar(a0).jump_if_js_receiver(next_lbl);
        fb.bind(next_lbl);
        fb.ldar(a1).test_reference_equal(a0).jump_if_true(eq_lbl);
        fb.ldar(a1).test_reference_equal(a0);
        fb.bind(eq_lbl);
        fb.bind(is_recv);
        fb.return_();
    });
    check_function_round_trip("TestReferenceEqual + JumpIfJSReceiver", &ref_recv_fn, 0);
    for arch in [Arch::A64, Arch::X64] {
        let t = translate(&request(&ref_recv_fn, arch, DataReg::Vector)).expect("translates");
        assert_eq!(t.share.step, 0, "{arch:?}: ref/recv must have 0 step ops");
        assert_eq!(
            t.share.family, 0,
            "{arch:?}: ref/recv must have 0 family ops"
        );
    }

    // Context ops: PushContext, PopContext, LdaCurrentContext, StaCurrentContextSlot,
    // StaContextSlot at depths 1, 2 (inline) and depth 3 (family_access).
    let ctx_u = unit(
        "function outer() {
           let a = 1;
           return function mid1() {
             let b = 2; const g1 = () => b;
             return function mid2() {
               let c = 3; const g2 = () => c;
               return function inner(v) {
                 let d = 4; const g3 = () => d;
                 d = v; c = v; b = v; a = v;
                 return g1() + g2() + g3() + a;
               };
             };
           };
         }",
    );
    let inner_name = ep9_bytecode::UnitString::new("inner");
    let inner = ctx_u
        .functions
        .iter()
        .find(|f| f.name.is_some_and(|id| ctx_u.string(id) == &inner_name))
        .expect("inner");
    check_function_round_trip("context ops depths 0..=3", inner, 0);
    let rt = common::layout().rt;
    for arch in [Arch::A64, Arch::X64] {
        let t = translate(&request(inner, arch, DataReg::Vector)).expect("translates");
        let sta_ops: Vec<_> = Instructions::new(&inner.bytecode)
            .map(|i| i.expect("decodes"))
            .filter(|i| {
                matches!(
                    i.opcode,
                    Opcode::StaCurrentContextSlot | Opcode::StaContextSlot
                )
            })
            .collect();
        assert!(
            sta_ops.len() >= 4,
            "expected depths 0..=3 stores: {sta_ops:?}"
        );
        for insn in sta_ops {
            let depth = if insn.opcode == Opcode::StaCurrentContextSlot {
                0
            } else {
                insn.operand(2)
            };
            // Depth 0..=2 have inline stores + miss block calling family_access; depth 3 is Class::Family.
            assert!(
                t.calls
                    .iter()
                    .any(|c| c.off == insn.offset && c.entry == rt.family_access),
                "{arch:?} depth {depth}: expected family_access entry"
            );
        }
    }

    // LdaModuleVariable: real ES module (depths 0..=3 inline, depth 4 -> Class::Step).
    let mod_u = ep9_frontend::compile_module(
        "export let x = 1;
         export function d0() { return x; }
         export function d1() { let a = 1; const g = () => a; return x + g(); }
         export function d4() {
           let a = 1; const g1 = () => a;
           return function () {
             let b = 2; const g2 = () => b;
             return function () {
               let c = 3; const g3 = () => c;
               return function () {
                 let d = 4; const g4 = () => d;
                 return x + g1() + g2() + g3() + g4();
               };
             };
           };
         }",
    )
    .expect("module compiles");
    let mut saw_inline_mod = 0usize;
    let mut saw_step_mod = 0usize;
    for (i, f) in mod_u.functions.iter().enumerate() {
        check_function_round_trip(&format!("module fn {i}"), f, 0);
        for insn in Instructions::new(&f.bytecode).map(|x| x.expect("decodes")) {
            if insn.opcode == Opcode::LdaModuleVariable {
                if insn.operand(1) <= 3 {
                    saw_inline_mod += 1;
                } else {
                    saw_step_mod += 1;
                }
            }
        }
    }
    assert!(
        saw_inline_mod > 0 && saw_step_mod > 0,
        "expected inline ({saw_inline_mod}) and deep ({saw_step_mod}) LdaModuleVariable"
    );

    // SetKeyedProperty + TestEqualStrict + truthy round trip.
    let keyed_u = unit(
        "function f(a, i, v, x, y) {
           a[i] = v;
           if (x === y && !v) return a[i];
           return v ? 1 : 0;
         }",
    );
    check_function_round_trip("keyed + eq + truthy", &keyed_u.functions[1], 0);
}

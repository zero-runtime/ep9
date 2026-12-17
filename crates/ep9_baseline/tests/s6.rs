//! T1 S6, static: the inline int32 paths and the inline named load in the text.
//!
//! | Test | It shows |
//! |---|---|
//! | `the_s6_scripts_hold_each_opcode` | the run tests of `ep9_tier` (`tests/t1_ic.rs`) meet each opcode with an int32 path |
//! | `the_run_programs_hold_each_inline_opcode` | each class I opcode is in a program that the run tests compare with T0 |
//! | `a_fused_compare_keeps_the_plain_jump` | a compare with a `JumpIf` after it ends with its own jump (rule CB-1), and the `JumpIf` keeps its site and its plain template (CB-2) |
//! | `no_fusion_under_count` | a counted translation, and one with the test leave at the jump, has the 2 plain templates (CB-3) |
//! | `r15_no_store_through_the_data_register` | H38 R15: no aarch64 load or store of the corpus text but a 64-bit `ldr` has the data register as its base (the op of a store with that base is an error: `ops_golden.rs`) |
//! | `the_site_sizes` | the text bytes of 1 site of each inline form and of the call form: a change of the size shows |
//! | `the_size_of_the_prototype_block` | the same for the cold block of a prototype load; with no `ProtoFacts` there is no block |
//! | `a_far_cell_takes_the_family_entry` | a slot past the reach of the data register keeps the call form, and the last slot in reach finalizes (rule I-4) |
//! | `the_site_cap` | the named loads past `IcFacts::sites_max` keep the call form (rule I-5) |
//! | `a_sub_smi_of_the_least_int32_is_class_f` | `SubSmi` adds the negated value, so a value with no negation keeps the call form |

mod common;

use common::{
    CONTEXT_LOADS, CORPUS, IC_CELL_MAX, IC_SITES_MAX, IC_STATES, INT32, Jit, KEYED_ELEMENTS,
    NUMBER_EDGES, Unit, request, unit,
};
use ep9_baseline::ops::{self, R};
use ep9_baseline::{Arch, Class, Control, DataReg, Family, Miss, class_of, translate};
use ep9_bytecode::{Instructions, Opcode};
use ep9_masm::{finalize_jit, finalize_unit};
use ep9_unit::sites::SiteTable;

#[test]
fn the_s6_scripts_hold_each_opcode() {
    let u = unit(INT32);
    let used: Vec<Opcode> = u
        .functions
        .iter()
        .flat_map(|f| Instructions::new(&f.bytecode))
        .map(|i| i.expect("verified code decodes").opcode)
        .collect();
    for op in (0..=u8::MAX).filter_map(Opcode::from_u8) {
        if class_of(op) == Class::Inline(Miss::Family(Family::Number)) {
            assert!(used.contains(&op), "{op:?} is not in int32-edges.js");
        }
    }
}

/// Each opcode with an inline path is in a program that runs against T0 in `t1_ic.rs` (the
/// head 2 programs, or the 2 of head 1), but 5 of T1 S4 that the front end makes in few
/// places (generators, lookup slots, optional calls).
#[test]
fn the_run_programs_hold_each_inline_opcode() {
    let mut used = std::collections::HashSet::new();
    for src in [
        INT32,
        IC_STATES,
        CONTEXT_LOADS,
        KEYED_ELEMENTS,
        NUMBER_EDGES,
    ] {
        for f in &unit(src).functions {
            used.extend(Instructions::new(&f.bytecode).map(|i| i.expect("decodes").opcode as u8));
        }
    }
    let rare = [
        Opcode::LdaCurrentFunction,
        Opcode::LdaNewTarget,
        Opcode::JumpIfNull,
        Opcode::JumpIfNotNull,
        Opcode::JumpIfNotUndefined,
    ];
    let absent: Vec<Opcode> = (0..=u8::MAX)
        .filter_map(Opcode::from_u8)
        .filter(|&op| matches!(class_of(op), Class::Inline(_)) && !used.contains(&(op as u8)))
        .filter(|op| !rare.contains(op))
        .collect();
    assert!(absent.is_empty(), "no run program has {absent:?}");
}

#[test]
fn a_sub_smi_of_the_least_int32_is_class_f() {
    let u = unit("function f(a) { return a - 1; }");
    let code = |v: i32| {
        let mut b = vec![Opcode::ExtraWide as u8, Opcode::SubSmi as u8];
        b.extend(v.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.push(Opcode::Return as u8);
        b
    };
    for arch in [Arch::A64, Arch::X64] {
        for (v, inline) in [(i32::MIN, 0), (i32::MIN + 1, 1), (i32::MAX, 1), (-1, 1)] {
            let bytecode = code(v);
            let mut r = request(&u.functions[1], arch, DataReg::Vector);
            r.bytecode = &bytecode;
            let s = translate(&r).expect("translates").share;
            assert_eq!((s.inline, s.family), (inline, 1 - inline), "{arch:?} {v}");
        }
    }
}

/// The text of the function `src` (unit form, as the JIT form) and the pcs of its first compare
/// and of the `JumpIf` after it.
fn compare_and_jump(src: &str, arch: Arch, count: bool, leave_at_jump: bool) -> (Vec<u8>, usize) {
    let u = unit(src);
    let f = &u.functions[1];
    let mut insns = Instructions::new(&f.bytecode).map(|i| i.expect("decodes"));
    insns
        .find(|i| i.opcode == Opcode::TestLessThan)
        .expect("a compare");
    let jump = insns.next().expect("an instruction after it");
    assert!(
        matches!(jump.opcode, Opcode::JumpIfFalse | Opcode::JumpIfTrue),
        "{src}: {:?}",
        jump.opcode
    );
    let mut r = request(f, arch, DataReg::Vector);
    r.count = count;
    r.tests.leave_at = leave_at_jump.then_some(jump.offset);
    let t = translate(&r).expect("translates");
    let text = finalize_unit(&t.desc, &Unit).expect("finalizes");
    let sites = SiteTable::parse(&t.sites).expect("sites");
    let at = sites.pc_of(jump.offset).expect("the jump has its site");
    (text.text().to_vec(), at as usize)
}

/// True if the instruction before `at` is the direct jump (`b` / `jmp rel32`).
fn ends_with_a_jump(arch: Arch, text: &[u8], at: usize) -> bool {
    match arch {
        Arch::A64 => {
            let w = u32::from_le_bytes(text[at - 4..at].try_into().expect("a word"));
            w >> 26 == 0b00_0101
        }
        Arch::X64 => text[at - 5] == 0xe9,
    }
}

const JUMPS: [&str; 2] = [
    "function f(a, b) { if (a < b) return 1; return 2; }",
    "function f(a, b) { if (!(a < b)) return 1; return 2; }",
];

#[test]
fn a_fused_compare_keeps_the_plain_jump() {
    for arch in [Arch::A64, Arch::X64] {
        for src in JUMPS {
            let (text, at) = compare_and_jump(src, arch, false, false);
            assert!(ends_with_a_jump(arch, &text, at), "{src} {arch:?}");
            // The plain template starts with the compare of the accumulator with the boolean.
            let l = common::layout().values;
            let starts = [l.true_, l.false_].map(|v| {
                let mut o = ops::new(arch);
                o.cmp_imm(R::Acc, v).expect("cmp");
                o.into_asm().finish().expect("finish").text
            });
            assert!(
                starts.iter().any(|s| text[at..].starts_with(s)),
                "{src} {arch:?}: the JumpIf has its plain template"
            );
        }
    }
}

#[test]
fn no_fusion_under_count() {
    for arch in [Arch::A64, Arch::X64] {
        for src in JUMPS {
            for (count, leave) in [(true, false), (false, true)] {
                let (text, at) = compare_and_jump(src, arch, count, leave);
                assert!(!ends_with_a_jump(arch, &text, at), "{src} {arch:?} {count}");
            }
        }
    }
}

#[test]
fn r15_no_store_through_the_data_register() {
    let mut loads = 0;
    for src in CORPUS {
        let u = unit(src);
        for f in &u.functions {
            for control in [Control::Nested, Control::Threaded] {
                let mut r = request(f, Arch::A64, DataReg::Vector);
                r.control = control;
                let t = translate(&r).expect("translates");
                let text = finalize_unit(&t.desc, &Unit).expect("finalizes");
                for (i, w) in text.text().chunks(4).enumerate() {
                    let w = u32::from_le_bytes(w.try_into().expect("a word"));
                    // The load and store group (bit 27 set, bit 25 clear) with base x27. The
                    // text holds no data words.
                    if w & 0x0a00_0000 == 0x0800_0000 && (w >> 5) & 31 == 27 {
                        assert_eq!(w & 0xffc0_0000, 0xf940_0000, "{src}: {w:#x} at {}", 4 * i);
                        loads += 1;
                    }
                }
            }
        }
    }
    assert!(loads > 0, "the corpus has loads through the data register");
}

/// The text bytes from the first instruction `op` of the one function in `src` to the next
/// instruction (its inline path; the miss block is not in it).
fn site_size(src: &str, op: Opcode, arch: Arch, sites_max: u32) -> u32 {
    let u = unit(src);
    let f = &u.functions[1];
    let insn = Instructions::new(&f.bytecode)
        .map(|i| i.expect("decodes"))
        .find(|i| i.opcode == op)
        .unwrap_or_else(|| panic!("{src}: no {op:?}"));
    let mut r = request(f, arch, DataReg::Vector);
    r.layout.ic.sites_max = sites_max;
    let t = translate(&r).expect("translates");
    let sites = SiteTable::parse(&t.sites).expect("sites");
    let pc = |off| sites.pc_of(off).expect("a site");
    pc(insn.next_offset()) - pc(insn.offset)
}

#[test]
fn the_site_sizes() {
    use Opcode as O;
    let load = "function f(o) { return o.a; }";
    // The name, the source, the op, the sites limit, the bytes on aarch64 and on x86-64.
    let row = |name, src, op, max, a64, x64| (name, src, op, max, a64, x64);
    let rows = [
        row("named load", load, O::GetNamedProperty, 1, 116, 173),
        row(
            "named load, Star form",
            "function f(o) { const x = o.a; return x; }",
            O::GetNamedPropertyStar,
            1,
            120,
            177,
        ),
        row("the call form", load, O::GetNamedProperty, 0, 32, 34),
        row(
            "a - b",
            "function f(a, b) { return a - b; }",
            O::Sub,
            1,
            52,
            88,
        ),
        row(
            "a ^ b",
            "function f(a, b) { return a ^ b; }",
            O::BitwiseXor,
            1,
            40,
            61,
        ),
        row(
            "a >>> 1",
            "function f(a) { return a >>> 1; }",
            O::ShiftRightLogicalSmi,
            1,
            32,
            51,
        ),
        row(
            "a | 0",
            "function f(a) { return a | 0; }",
            O::BitwiseOrSmi,
            1,
            12,
            20,
        ),
        row(
            "a > b",
            "function f(a, b) { return a > b; }",
            O::TestGreaterThan,
            1,
            48,
            81,
        ),
        row(
            "a > b with the jump",
            "function f(a, b) { if (a > b) return 1; return 2; }",
            O::TestGreaterThan,
            1,
            52,
            86,
        ),
    ];
    let got: Vec<_> = rows
        .iter()
        .map(
            |&(name, src, op, max, _, _): &(&str, &str, Opcode, u32, u32, u32)| {
                let size = |arch| site_size(src, op, arch, max);
                (name, size(Arch::A64), size(Arch::X64))
            },
        )
        .collect();
    let want: Vec<_> = rows
        .iter()
        .map(|&(name, _, _, _, a, x)| (name, a, x))
        .collect();
    assert_eq!(got, want, "(name, aarch64, x86-64)");
}

#[test]
fn the_size_of_the_prototype_block() {
    let u = unit("function f(o) { return o.a; }");
    for (arch, want) in [(Arch::A64, 112), (Arch::X64, 183)] {
        let size = |on: bool| {
            let mut r = request(&u.functions[1], arch, DataReg::Vector);
            if !on {
                r.layout.ic.proto = None;
            }
            let t = translate(&r).expect("translates");
            finalize_unit(&t.desc, &Unit)
                .expect("finalizes")
                .text()
                .len()
        };
        assert_eq!(size(true) - size(false), want, "{arch:?}");
    }
}

#[test]
fn a_far_cell_takes_the_family_entry() {
    let u = unit("function f(o) { return o.a; }");
    let code = |slot: u32| {
        let mut b = vec![Opcode::ExtraWide as u8, Opcode::GetNamedProperty as u8];
        b.extend((-2i32).to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend(slot.to_le_bytes());
        b.push(Opcode::Return as u8);
        b
    };
    // The value word of the slot is IC word 2 * slot + 1.
    let last = (IC_CELL_MAX - 1) / 2;
    for arch in [Arch::A64, Arch::X64] {
        for (slot, inline) in [(0, 1), (last, 1), (last + 1, 0), (u32::MAX, 0)] {
            let bytecode = code(slot);
            let mut r = request(&u.functions[1], arch, DataReg::Vector);
            r.bytecode = &bytecode;
            let t = translate(&r).expect("translates");
            let s = t.share;
            assert_eq!(
                (s.inline, s.family),
                (inline, 1 - inline),
                "{arch:?} {slot}"
            );
            finalize_jit(&t.desc, &Jit { at: 0x4000 })
                .unwrap_or_else(|e| panic!("{arch:?} {slot}: {e:?}"));
        }
    }
}

#[test]
fn the_site_cap() {
    let n = IC_SITES_MAX + 40;
    let src = format!(
        "function f(o) {{ return [{}]; }}",
        (0..n).map(|i| format!("o.p{i},")).collect::<String>()
    );
    let u = unit(&src);
    let f = &u.functions[1];
    let loads = Instructions::new(&f.bytecode)
        .map(|i| i.expect("decodes").opcode)
        .filter(|op| matches!(op, Opcode::GetNamedProperty | Opcode::GetNamedPropertyStar))
        .count() as u32;
    assert_eq!(loads, n);
    for arch in [Arch::A64, Arch::X64] {
        let inline = |sites_max: u32| {
            let mut r = request(f, arch, DataReg::Vector);
            r.layout.ic.sites_max = sites_max;
            translate(&r).expect("translates").share.inline
        };
        let none = inline(0);
        assert_eq!(inline(7) - none, 7, "{arch:?}");
        assert_eq!(inline(IC_SITES_MAX) - none, IC_SITES_MAX, "{arch:?}");
        assert_eq!(inline(u32::MAX) - none, n, "{arch:?}");
    }
}

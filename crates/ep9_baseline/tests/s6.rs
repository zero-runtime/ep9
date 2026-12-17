//! T1 S6, static: the inline int32 paths in the text.
//!
//! | Test | It shows |
//! |---|---|
//! | `the_s6_scripts_hold_each_opcode` | the run tests of `ep9_tier` (`tests/t1_ic.rs`) meet each opcode with an int32 path |
//! | `a_fused_compare_keeps_the_plain_jump` | a compare with a `JumpIf` after it ends with its own jump (rule CB-1), and the `JumpIf` keeps its site and its plain template (CB-2) |
//! | `no_fusion_under_count` | a counted translation, and one with the test leave at the jump, has the 2 plain templates (CB-3) |
//! | `a_sub_smi_of_the_least_int32_is_class_f` | `SubSmi` adds the negated value, so a value with no negation keeps the call form |

mod common;

use common::{INT32, Unit, request, unit};
use ep9_baseline::ops::{self, R};
use ep9_baseline::{Arch, Class, DataReg, Family, Miss, class_of, translate};
use ep9_bytecode::{Instructions, Opcode};
use ep9_masm::finalize_unit;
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
            assert!(used.contains(&op), "{op:?} is not in js/int32.js");
        }
    }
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

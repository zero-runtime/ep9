//! T1 S6, static: the inline int32 paths in the text.
//!
//! | Test | It shows |
//! |---|---|
//! | `the_s6_scripts_hold_each_opcode` | the run tests of `ep9_tier` (`tests/t1_ic.rs`) meet each opcode with an int32 path |
//! | `a_sub_smi_of_the_least_int32_is_class_f` | `SubSmi` adds the negated value, so a value with no negation keeps the call form |

mod common;

use common::{INT32, request, unit};
use ep9_baseline::{Arch, Class, DataReg, Family, Miss, class_of, translate};
use ep9_bytecode::{Instructions, Opcode};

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

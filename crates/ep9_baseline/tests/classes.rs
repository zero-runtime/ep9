//! Rule T-1 (the T1 S4 design, section 4): every opcode has a class (the table is a `match`
//! with no wildcard, so this walk only reads it), and the family of each opcode is the family
//! of `ep9_vm::tier::family_of`, in both directions (DC-9: `family_of` keeps its `_ => None`
//! arm, so this test is its exhaustive check).

use ep9_baseline::{Class, Family, Miss, Seam, class_of};
use ep9_bytecode::{OPCODE_COUNT, Opcode, OpcodeFlags};
use ep9_vm::tier::{Family as VmFamily, family_of};

fn all() -> Vec<Opcode> {
    (0..=255u8).filter_map(Opcode::from_u8).collect()
}

fn vm(f: Family) -> VmFamily {
    match f {
        Family::Number => VmFamily::Number,
        Family::Access => VmFamily::Access,
    }
}

#[test]
fn every_opcode_has_a_class() {
    let ops = all();
    assert_eq!(ops.len(), OPCODE_COUNT, "the walk sees each opcode once");
    for op in ops {
        let c = class_of(op);
        let prefix = op.info().flags.contains(OpcodeFlags::PREFIX);
        assert_eq!(c == Class::Prefix, prefix, "{op:?}: {c:?}");
    }
}

#[test]
fn the_families_are_the_vm_families_in_both_directions() {
    for op in all() {
        let ours = class_of(op).family().map(vm);
        assert_eq!(ours, family_of(op), "{op:?}: class {:?}", class_of(op));
    }
}

/// The class I subset of S4b, named: a change of the table shows here.
#[test]
fn the_inline_subset_is_named() {
    use Opcode as O;
    let want = [
        O::LdaZero,
        O::LdaSmi,
        O::LdaUndefined,
        O::LdaNull,
        O::LdaTheHole,
        O::LdaTrue,
        O::LdaFalse,
        O::Ldar,
        O::Star,
        O::Mov,
        O::LdaCurrentFunction,
        O::LdaNewTarget,
        O::Add,
        O::AddSmi,
        O::Inc,
        O::TestLessThan,
        O::JumpLoop,
        O::Jump,
        O::JumpIfTrue,
        O::JumpIfFalse,
        O::JumpIfToBooleanTrue,
        O::JumpIfToBooleanFalse,
        O::JumpIfNull,
        O::JumpIfNotNull,
        O::JumpIfUndefined,
        O::JumpIfNotUndefined,
        O::JumpIfUndefinedOrNull,
    ];
    let mut got: Vec<Opcode> = all()
        .into_iter()
        .filter(|&op| matches!(class_of(op), Class::Inline(_)))
        .collect();
    let mut want = want.to_vec();
    got.sort_by_key(|o| *o as u8);
    want.sort_by_key(|o| *o as u8);
    assert_eq!(got, want);
}

/// An inline path with no miss never throws and never calls: its opcode has no `Throws`
/// and no `Call` flag. An inline path with a family miss is a member of that family.
#[test]
fn an_inline_path_without_a_miss_cannot_throw() {
    for op in all() {
        let flags = op.info().flags;
        match class_of(op) {
            Class::Inline(Miss::None) => {
                assert!(!flags.contains(OpcodeFlags::THROWS), "{op:?}");
                assert!(!flags.contains(OpcodeFlags::CALL), "{op:?}");
            }
            Class::Inline(Miss::Family(f)) => assert_eq!(family_of(op), Some(vm(f)), "{op:?}"),
            _ => {}
        }
    }
}

/// The call seam takes exactly the opcodes of `call_any`; it records exactly the opcodes of
/// `record_call` that `call_any` takes (`ep9_vm` `native.rs`, `rt_call_any`, `rt_record_call`).
#[test]
fn the_call_seam_is_the_call_any_list() {
    use Opcode as O;
    for op in all() {
        let call_any = matches!(
            op,
            O::CallAnyReceiver
                | O::CallProperty
                | O::CallProperty0
                | O::CallProperty1
                | O::CallProperty2
                | O::CallUndefinedReceiver
                | O::CallUndefinedReceiver0
                | O::CallUndefinedReceiver1
                | O::CallUndefinedReceiver2
                | O::Construct
        );
        match class_of(op) {
            Class::Seam(Seam::Call { record }) => {
                assert!(call_any, "{op:?}");
                assert_eq!(record, op != O::Construct, "{op:?}");
            }
            c => assert!(!call_any, "{op:?}: {c:?}"),
        }
    }
}

/// Only `Return`, `Throw` and `ReThrow` take the return and throw seams.
#[test]
fn the_return_and_throw_seams() {
    for op in all() {
        match class_of(op) {
            Class::Seam(Seam::Return) => assert_eq!(op, Opcode::Return),
            Class::Seam(Seam::Throw) => {
                assert!(matches!(op, Opcode::Throw | Opcode::ReThrow), "{op:?}")
            }
            _ => {}
        }
    }
}

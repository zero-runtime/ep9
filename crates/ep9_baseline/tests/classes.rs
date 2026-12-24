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
        // An inline path with no miss calls no entry (`LdaConstant`, in the VM an opcode of
        // the family Access: entry 19 still takes it from class F code).
        if class_of(op) == Class::Inline(Miss::None) {
            continue;
        }
        let ours = class_of(op).family().map(vm);
        assert_eq!(ours, family_of(op), "{op:?}: class {:?}", class_of(op));
    }
}

/// The class I subset of S4b and S6 (head 1, then head 2), named: a change of the table shows here.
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
        O::Sub,
        O::SubSmi,
        O::Dec,
        O::BitwiseOr,
        O::BitwiseXor,
        O::BitwiseAnd,
        O::BitwiseOrSmi,
        O::BitwiseXorSmi,
        O::BitwiseAndSmi,
        O::BitwiseNot,
        O::ShiftLeftSmi,
        O::ShiftRightSmi,
        O::ShiftRightLogicalSmi,
        O::TestLessThan,
        O::TestGreaterThan,
        O::TestLessThanOrEqual,
        O::TestGreaterThanOrEqual,
        O::TestEqual,
        O::TestEqualStrict,
        O::GetNamedProperty,
        O::GetNamedPropertyStar,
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
        O::LdaConstant,
        O::LdaContextSlot,
        O::LdaImmutableContextSlot,
        O::LdaCurrentContextSlot,
        O::LdaImmutableCurrentContextSlot,
        O::LdaCurrentContextSlotStar,
        O::LdaContextSlotStar,
        O::LogicalNot,
        O::ToBooleanLogicalNot,
        O::ToBoolean,
        O::TestNull,
        O::TestUndefined,
        O::ThrowReferenceErrorIfHole,
        O::ThrowSuperNotCalledIfHole,
        O::ThrowSuperAlreadyCalledIfNotHole,
        O::GetSuperConstructor,
        O::ToNumber,
        O::ToNumeric,
        O::GetKeyedProperty,
        O::SetKeyedProperty,
        O::DefineKeyedOwnProperty,
        O::Mul,
        O::Div,
        O::LdaGlobal,
        O::LdaGlobalInsideTypeof,
        O::SetNamedProperty,
        O::DefineNamedOwnProperty,
        O::SwitchOnSmi,
        O::SwitchOnGeneratorState,
        O::SuspendGenerator,
        O::ResumeGenerator,
        O::PushContext,
        O::PopContext,
        O::LdaCurrentContext,
        O::StaContextSlot,
        O::StaCurrentContextSlot,
        O::LdaModuleVariable,
        O::TestReferenceEqual,
        O::TestTypeOf,
        O::JumpIfJSReceiver,
        O::ShiftLeft,
        O::ShiftRight,
        O::ShiftRightLogical,
        O::MulSmi,
        O::Negate,
        O::TestInstanceOf,
        O::StaGlobal,
        O::ToObject,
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

/// The call seam takes exactly the `call_any` opcodes but `Construct` (it takes the
/// construct seam, entry 20), and each of them records (`record_call`; `ep9_vm` `native.rs`,
/// `rt_call_any`, `rt_record_call`).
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
        );
        match class_of(op) {
            Class::Seam(Seam::Call { record }) => {
                assert!(call_any, "{op:?}");
                assert!(record, "{op:?}");
            }
            c => assert!(!call_any, "{op:?}: {c:?}"),
        }
    }
}

/// `Construct` and no other opcode takes the construct seam (entry 20 `construct`).
#[test]
fn construct_takes_the_construct_seam() {
    for op in all() {
        assert_eq!(
            class_of(op) == Class::Seam(Seam::Construct),
            op == Opcode::Construct,
            "{op:?}"
        );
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

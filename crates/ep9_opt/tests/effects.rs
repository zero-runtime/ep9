//! The effects table against the opcode list of `ep9_bytecode`: a new opcode, or a new operand of an
//! old one, changes `golden/effects.txt`, and this test fails until somebody has read the new row.

mod common;

use common::golden;
use ep9_bytecode::{OPCODE_COUNT, OPCODES, Opcode, OpcodeFlags, OperandKind};
use ep9_opt::build::{Family, family};
use ep9_opt::effects::{Fallback, FrameReads, clobbers_acc, row, step_entry, writes_acc};
use ep9_opt::ir::StepEntry;

fn fallback(op: Opcode) -> String {
    match row(op).fallback {
        Fallback::None => "none".into(),
        Fallback::Step(e) => format!("step {}", e.name()),
        Fallback::Branch(e) => format!("branch {}", e.name()),
        Fallback::Call => "call".into(),
        Fallback::Leave => "leave".into(),
        Fallback::Switch => "switch".into(),
        Fallback::Refuse => "refuse".into(),
        Fallback::Prefix => "prefix".into(),
    }
}

#[test]
fn one_row_for_each_opcode() {
    let mut text = String::from(
        "# One line for each opcode: byte, name | generic form | accumulator | registers read | \
         registers written | more\n",
    );
    for (i, info) in OPCODES.iter().enumerate() {
        let op = info.opcode;
        assert_eq!(op as usize, i);
        let mut reads: Vec<String> = Vec::new();
        let mut writes: Vec<String> = Vec::new();
        for (k, o) in info.operands.iter().enumerate() {
            let (list, count) = match o.kind {
                OperandKind::Reg => (&mut reads, ""),
                OperandKind::RegPair => (&mut reads, " 2"),
                OperandKind::RegList => (&mut reads, " n"),
                OperandKind::RegOut => (&mut writes, ""),
                OperandKind::RegOutPair => (&mut writes, " 2"),
                OperandKind::RegOutTriple => (&mut writes, " 3"),
                OperandKind::RegOutList => (&mut writes, " n"),
                OperandKind::RegInOut => {
                    reads.push(o.name.into());
                    (&mut writes, "")
                }
                _ => continue,
            };
            list.push(format!("{}{count}", o.name));
            if matches!(o.kind, OperandKind::RegList | OperandKind::RegOutList) {
                let next = info.operands[k + 1].kind;
                assert_eq!(
                    next,
                    OperandKind::RegCount,
                    "{}: a list with no count",
                    info.name
                );
            }
        }
        // `effects::writes` gives one run.
        assert!(writes.len() <= 1, "{}: two writes", info.name);
        let acc = match (info.acc.reads(), writes_acc(op), clobbers_acc(op)) {
            (r, true, true) => ["lost", "read, lost"][usize::from(r)],
            (true, true, _) => "read, write",
            (true, false, _) => "read",
            (false, true, _) => "write",
            (false, false, _) => "-",
        };
        let more = match row(op).frame {
            FrameReads::Operands => "",
            FrameReads::Parameters => "reads the parameters",
            FrameReads::All => "reads the frame",
        };
        let list = |v: &[String]| {
            if v.is_empty() {
                "-".to_string()
            } else {
                v.join(", ")
            }
        };
        let line = format!(
            "{i:#04x} {} | {} | {acc} | {} | {} | {more}",
            info.name,
            fallback(op),
            list(&reads),
            list(&writes)
        );
        text += line.trim_end();
        text += "\n";
    }
    assert_eq!(text.lines().count(), OPCODE_COUNT + 1);
    golden("effects.txt", &text);
}

/// The generic form fits what the opcode does to the control flow.
#[test]
fn the_generic_form_fits_the_flow() {
    for info in &OPCODES {
        let op = info.opcode;
        let has = |f| info.flags.contains(f);
        let form = row(op).fallback;
        match form {
            // A step goes on at the next instruction.
            Fallback::Step(_) | Fallback::Call => {
                let flow = [
                    OpcodeFlags::JUMP,
                    OpcodeFlags::SWITCH,
                    OpcodeFlags::TERMINATOR,
                    OpcodeFlags::RETURN,
                ];
                assert!(!flow.into_iter().any(has), "{}", info.name);
            }
            Fallback::Branch(_) => {
                assert!(has(OpcodeFlags::JUMP) && !has(OpcodeFlags::TERMINATOR));
                // Both successors have the accumulator from before.
                assert!(!writes_acc(op), "{}", info.name);
            }
            Fallback::None => {
                let simple = !has(OpcodeFlags::THROWS) && !has(OpcodeFlags::CALL);
                assert!(simple, "{}", info.name);
            }
            Fallback::Prefix => assert!(has(OpcodeFlags::PREFIX)),
            Fallback::Switch => assert!(has(OpcodeFlags::SWITCH)),
            Fallback::Leave | Fallback::Refuse => {}
        }
        if has(OpcodeFlags::GENERATOR) {
            assert_eq!(form, Fallback::Leave, "{}", info.name);
        }
        // Each opcode with no generic step has a builder of its own.
        match form {
            Fallback::None => assert!(
                matches!(family(op), Family::Move | Family::Control | Family::Cmp),
                "{}",
                info.name
            ),
            Fallback::Call => assert_eq!(family(op), Family::Call),
            Fallback::Leave => assert_eq!(family(op), Family::Call, "{}", info.name),
            Fallback::Switch => assert_eq!(family(op), Family::Control),
            _ => {}
        }
    }
}

/// The opcodes of the two family entries, as `ep9_vm::tier::family_of` has them. A step of another
/// opcode through a family entry runs the wrong body.
#[test]
fn the_family_entries_take_their_opcodes_only() {
    let of = |want: StepEntry| -> Vec<&str> {
        OPCODES
            .iter()
            .filter(|i| step_entry(i.opcode) == want)
            .map(|i| i.name)
            .collect()
    };
    assert_eq!(
        of(StepEntry::Number),
        [
            "Add",
            "Sub",
            "Mul",
            "Div",
            "Mod",
            "Exp",
            "BitwiseOr",
            "BitwiseXor",
            "BitwiseAnd",
            "ShiftLeft",
            "ShiftRight",
            "ShiftRightLogical",
            "AddSmi",
            "SubSmi",
            "MulSmi",
            "DivSmi",
            "ModSmi",
            "ExpSmi",
            "BitwiseOrSmi",
            "BitwiseXorSmi",
            "BitwiseAndSmi",
            "ShiftLeftSmi",
            "ShiftRightSmi",
            "ShiftRightLogicalSmi",
            "Inc",
            "Dec",
            "Negate",
            "BitwiseNot",
            "TestEqual",
            "TestEqualStrict",
            "TestLessThan",
            "TestGreaterThan",
            "TestLessThanOrEqual",
            "TestGreaterThanOrEqual",
        ]
    );
    assert_eq!(
        of(StepEntry::Access),
        [
            "LdaConstant",
            "LdaGlobal",
            "LdaGlobalInsideTypeof",
            "LdaContextSlot",
            "LdaImmutableContextSlot",
            "LdaCurrentContextSlot",
            "LdaImmutableCurrentContextSlot",
            "StaContextSlot",
            "StaCurrentContextSlot",
            "GetNamedProperty",
            "SetNamedProperty",
            "DefineNamedOwnProperty",
            "GetNamedPropertyStar",
            "LdaCurrentContextSlotStar",
            "LdaContextSlotStar",
        ]
    );
}

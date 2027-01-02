//! One row for each opcode: what it does to the frame, and its generic form. `cfg` (liveness),
//! `build` (the fallback) and `lower` (the table entry) read it.
//!
//! ```text
//!  accumulator, registers   from the opcode table of ep9_bytecode (acc use, operand kinds)
//!  more frame reads         Row::frame: the arguments objects read the parameters
//!  generic form             Row::fallback
//!
//!    None    a move, a constant, a jump, `Return`: `build` always has a form for it
//!    Step    acc = rt[entry](cx, fp, offset, acc)
//!    Branch  the same for a conditional jump: 2 successors
//!    Call    acc = rt.call_any(cx, fp, offset): nested
//!    Leave   T0 goes on here (LeaveT0)
//!    Refuse  the function is not compiled
//!    Prefix  part of the next instruction
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | X1 | The table is a `match` with no wildcard arm: a new opcode does not build here. `tests/effects.rs` compares every row with `tests/golden/effects.txt` and with the opcode table |
//! | X2 | The step entries are those of T1 (`ep9_baseline::class_of`): the number family, the access family, `step1` for the rest. A test in `ep9_tier` compares [`step_entry`] with T1 for every opcode |
//! | X3 | A step may read the registers that its row says and no other. The slots of all other registers may hold old values: the poison test writes a bad Value there |
//! | X4 | Each step can throw. The handler of a try range reads its own live registers, so `cfg` makes them live at every instruction of the range |

use ep9_bytecode::{Instruction, Opcode, OpcodeFlags, OperandKind, Register};

use crate::ir::{RegRange, StepEntry};

/// The generic form of an opcode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fallback {
    /// `build` always has a typed form: a move, a constant, a plain jump or a return.
    None,
    /// One step in T0.
    Step(StepEntry),
    /// A conditional jump as one step in T0.
    Branch(StepEntry),
    /// The nested call entry.
    Call,
    /// A chain of compares (rule W7 of `build/flow.rs`), or a leave.
    Switch,
    /// T0 goes on at the instruction.
    Leave,
    /// The function is not compiled.
    Refuse,
    /// `Wide` and `ExtraWide`: decoded with the instruction after them.
    Prefix,
}

/// The registers that an opcode reads and does not name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameReads {
    /// None.
    Operands,
    /// The parameters `a0..`.
    Parameters,
    /// The receiver, the parameters and the locals.
    All,
}

/// The row of an opcode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Row {
    /// The generic form.
    pub fallback: Fallback,
    /// What it reads with no operand for it.
    pub frame: FrameReads,
}

/// The row of `op`.
pub const fn row(op: Opcode) -> Row {
    use Opcode as O;
    const NUMBER: Fallback = Fallback::Step(StepEntry::Number);
    const ACCESS: Fallback = Fallback::Step(StepEntry::Access);
    const STEP: Fallback = Fallback::Step(StepEntry::Step1);
    let fallback = match op {
        O::Wide | O::ExtraWide => Fallback::Prefix,
        O::Illegal => Fallback::Leave,
        // ---- constants and moves ----
        O::LdaZero
        | O::LdaSmi
        | O::LdaUndefined
        | O::LdaNull
        | O::LdaTheHole
        | O::LdaTrue
        | O::LdaFalse
        | O::Ldar
        | O::Star
        | O::Mov => Fallback::None,
        O::LdaConstant => ACCESS,
        O::LdaCurrentFunction | O::LdaNewTarget => STEP,
        // ---- globals, contexts, lookup slots, modules ----
        O::LdaGlobal | O::LdaGlobalInsideTypeof => ACCESS,
        O::StaGlobal => STEP,
        O::PushContext | O::PopContext | O::LdaCurrentContext => STEP,
        O::LdaContextSlot
        | O::LdaImmutableContextSlot
        | O::LdaCurrentContextSlot
        | O::LdaImmutableCurrentContextSlot
        | O::StaContextSlot
        | O::StaCurrentContextSlot
        | O::LdaCurrentContextSlotStar
        | O::LdaContextSlotStar => ACCESS,
        O::LdaLookupSlot
        | O::LdaLookupSlotInsideTypeof
        | O::StaLookupSlot
        | O::LdaModuleVariable
        | O::StaModuleVariable => STEP,
        // ---- properties ----
        O::GetNamedProperty
        | O::GetNamedPropertyStar
        | O::SetNamedProperty
        | O::DefineNamedOwnProperty => ACCESS,
        O::GetNamedPropertyFromSuper
        | O::GetKeyedProperty
        | O::SetKeyedProperty
        | O::DefineKeyedOwnProperty
        | O::StaInArrayLiteral
        | O::DefineKeyedOwnPropertyInLiteral => STEP,
        // ---- arithmetic ----
        O::Add
        | O::Sub
        | O::Mul
        | O::Div
        | O::Mod
        | O::Exp
        | O::BitwiseOr
        | O::BitwiseXor
        | O::BitwiseAnd
        | O::ShiftLeft
        | O::ShiftRight
        | O::ShiftRightLogical
        | O::AddSmi
        | O::SubSmi
        | O::MulSmi
        | O::DivSmi
        | O::ModSmi
        | O::ExpSmi
        | O::BitwiseOrSmi
        | O::BitwiseXorSmi
        | O::BitwiseAndSmi
        | O::ShiftLeftSmi
        | O::ShiftRightSmi
        | O::ShiftRightLogicalSmi
        | O::Inc
        | O::Dec
        | O::Negate
        | O::BitwiseNot => NUMBER,
        O::ToBooleanLogicalNot
        | O::LogicalNot
        | O::TypeOf
        | O::DeletePropertyStrict
        | O::DeletePropertySloppy => STEP,
        // ---- compares ----
        O::TestEqual
        | O::TestEqualStrict
        | O::TestLessThan
        | O::TestGreaterThan
        | O::TestLessThanOrEqual
        | O::TestGreaterThanOrEqual => NUMBER,
        O::TestReferenceEqual
        | O::TestInstanceOf
        | O::TestIn
        | O::TestUndetectable
        | O::TestNull
        | O::TestUndefined
        | O::TestTypeOf => STEP,
        // ---- conversions ----
        O::ToName | O::ToNumber | O::ToNumeric | O::ToObject | O::ToString | O::ToBoolean => STEP,
        // ---- calls ----
        O::CallAnyReceiver
        | O::CallProperty
        | O::CallProperty0
        | O::CallProperty1
        | O::CallProperty2
        | O::CallUndefinedReceiver
        | O::CallUndefinedReceiver0
        | O::CallUndefinedReceiver1
        | O::CallUndefinedReceiver2
        | O::Construct => Fallback::Call,
        O::CallRuntime | O::CallRuntimeForPair => STEP,
        O::CallWithSpread | O::ConstructWithSpread | O::TailCall => Fallback::Leave,
        // ---- literals, closures, contexts, arguments ----
        O::CreateRegExpLiteral
        | O::CreateArrayLiteral
        | O::CreateEmptyArrayLiteral
        | O::CreateArrayFromIterable
        | O::CreateObjectLiteral
        | O::CreateEmptyObjectLiteral
        | O::CloneObject
        | O::GetTemplateObject
        | O::CreateClosure
        | O::CreateFunctionContext
        | O::CreateBlockContext
        | O::CreateCatchContext
        | O::CreateEvalContext
        | O::CreateWithContext
        | O::CreateUnmappedArguments
        | O::CreateRestParameter => STEP,
        O::CreateMappedArguments => Fallback::Refuse,
        // ---- control flow ----
        O::JumpLoop
        | O::Jump
        | O::JumpIfTrue
        | O::JumpIfFalse
        | O::JumpIfNull
        | O::JumpIfNotNull
        | O::JumpIfUndefined
        | O::JumpIfNotUndefined
        | O::JumpIfUndefinedOrNull => Fallback::None,
        O::JumpIfToBooleanTrue
        | O::JumpIfToBooleanFalse
        | O::JumpIfJSReceiver
        | O::JumpIfForInDone => Fallback::Branch(StepEntry::Step1),
        O::SwitchOnSmi => Fallback::Switch,
        O::SwitchOnGeneratorState => Fallback::Leave,
        // ---- iteration ----
        O::ForInEnumerate | O::ForInPrepare | O::ForInNext | O::ForInStep | O::GetIterator => STEP,
        // ---- exceptions and returns ----
        O::Throw | O::ReThrow => Fallback::Leave,
        O::Return => Fallback::None,
        O::SetPendingMessage
        | O::ThrowReferenceErrorIfHole
        | O::ThrowSuperNotCalledIfHole
        | O::ThrowSuperAlreadyCalledIfNotHole
        | O::ThrowIfNotSuperConstructor
        | O::GetSuperConstructor => STEP,
        // ---- generators and the debugger ----
        O::SuspendGenerator | O::ResumeGenerator | O::Debugger => Fallback::Leave,
    };
    let frame = match op {
        // The object holds a copy of the arguments; those with a name are in the parameter slots.
        O::CreateUnmappedArguments | O::CreateRestParameter | O::CreateMappedArguments => {
            FrameReads::Parameters
        }
        // The debugger shows the frame; a generator saves it.
        O::Debugger | O::SuspendGenerator | O::ResumeGenerator => FrameReads::All,
        _ => FrameReads::Operands,
    };
    Row { fallback, frame }
}

/// The table entry that runs `op` in T0, whatever its generic form is. The slow arm of an element
/// store and the test against T1 use it.
pub const fn step_entry(op: Opcode) -> StepEntry {
    match row(op).fallback {
        Fallback::Step(e) | Fallback::Branch(e) => e,
        _ => StepEntry::Step1,
    }
}

/// True if the opcode reads the accumulator.
pub fn reads_acc(op: Opcode) -> bool {
    op.info().acc.reads()
}

/// True if the accumulator after the opcode is not the one before it: a result, or no defined value
/// (`Clobber`).
pub fn writes_acc(op: Opcode) -> bool {
    op.info().acc.writes() || clobbers_acc(op)
}

/// True if the accumulator has no defined value after the opcode. `build` then has no value for it,
/// and the liveness says that nothing reads it.
pub fn clobbers_acc(op: Opcode) -> bool {
    op.info().flags.contains(OpcodeFlags::CLOBBER)
}

/// Calls `f` for each register that an operand of `insn` reads.
pub fn for_each_read(insn: &Instruction<'_>, mut f: impl FnMut(Register)) {
    let info = insn.opcode.info();
    for (i, o) in info.operands.iter().enumerate() {
        let count = match o.kind {
            OperandKind::Reg | OperandKind::RegInOut => 1,
            OperandKind::RegPair => 2,
            // The operand after a list is its length.
            OperandKind::RegList => insn.unsigned(i + 1),
            _ => continue,
        };
        for r in run(insn.register(i), count).iter() {
            f(r);
        }
    }
}

/// The registers that `insn` writes: none or one run. No opcode writes two runs
/// (`tests/effects.rs`).
pub fn writes(insn: &Instruction<'_>) -> RegRange {
    let info = insn.opcode.info();
    for (i, o) in info.operands.iter().enumerate() {
        let count = match o.kind {
            OperandKind::RegOut | OperandKind::RegInOut => 1,
            OperandKind::RegOutPair => 2,
            OperandKind::RegOutTriple => 3,
            OperandKind::RegOutList => insn.unsigned(i + 1),
            _ => continue,
        };
        return run(insn.register(i), count);
    }
    RegRange::NONE
}

fn run(first: Register, count: u32) -> RegRange {
    RegRange { first, count }
}

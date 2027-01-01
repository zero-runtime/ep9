//! The class table of T1 (the T1 S4 design, section 4; rule T-1): each opcode has one
//! template class, and the table is a `match` with no wildcard arm, so a new opcode with no
//! T1 row does not build. A test walks every opcode (`tests/classes.rs`).
//!
//! ```text
//!  class I  inline         the T0 fast body as machine code; a miss calls the family entry
//!                          or step1 (the T0 body runs there and records as T0 does)
//!  class F  family entry   1 table call: family_number (18) or family_access (19)
//!  class S  step entry     1 table call: step1 (14), the T0 arm of the one instruction
//!  seam                    Return (the return seam), Throw and ReThrow (the throw seam),
//!                          the calls of call_any (the call seam of form N), Construct
//!                          (the construct seam: entry 20 `construct`)
//! ```
//!
//! T1 compiles every opcode from day 1: class S is correct for every opcode (the worst case
//! is a leave to T0). No refusal names an opcode.
//!
//! | Row of the design (S4b, S6) | Here |
//! |---|---|
//! | constants and moves | I |
//! | jumps, `JumpLoop` (budget + poll) | I; `JumpIfToBooleanTrue`/`False` have no miss (`templates/value.rs`) |
//! | `SwitchOnSmi`, `SwitchOnGeneratorState` | I with a `step1` miss (decision tree up to 256 entries; larger tables keep S) |
//! | `SuspendGenerator`, `ResumeGenerator`; `CallRuntime` with `GeneratorGetResumeMode` | I with a `step1` miss (`templates/generator.rs`; a list of more than 64 registers keeps S) |
//! | `Return`, `Throw`, `ReThrow` | seams (`ReThrow`: the step form of the throw seam) |
//! | the Spike B set `Add`, `AddSmi`, `Inc`, `TestLessThan` on int32; since S6 also `Sub`, `SubSmi`, `Dec`, the logic operators, the shifts by a constant, and the other compares | I, the miss is the number family entry |
//! | `Mul`, `Div`, the shifts by a register, `Negate` | I, miss F (number family) |
//! | `DivSmi`, `Mod`, `ModSmi` | F (number family) for the choice of the functions; the text has 2 int32 inline (`Emitter::class_here`) |
//! | `Exp`, `ExpSmi` | F (number family) |
//! | calls and constructs | the call seam (`call_any`), for the `Call*` opcodes `call_any` takes; `Construct`: the construct seam (`construct`); the others S |
//! | named load `GetNamedProperty`, `GetNamedPropertyStar` (S6) | I, the miss is the access family entry; a site past the limits of the request (`IcFacts`) is F |
//! | `DefineKeyedOwnProperty` with the flags of a private name | I: a routine finds the case in the stub cache, and the miss is `step1`; with other flags S |
//! | named store, global load, context slots, `LdaConstant` | F (access family) |
//! | `StaGlobal`, `ToObject` of an object | I with a `step1` miss; a global store past the limits of the request is S |
//! | `TypeOf`, `ForInPrepare`, `ForInNext`, `StaInArrayLiteral`, `ToString` | S in this table; the text has a path with a `step1` miss (`Emitter::path_class`, `templates/for_in.rs`) |
//! | `ForInStep`, `JumpIfForInDone`, `SetPendingMessage` | S in this table; the text has all of it, with no miss (the same place) |
//! | all other opcodes | S: the site calls the step of its opcode (`layout::RuntimeTableTail::steps`) |
//! | `Wide`, `ExtraWide` | decoded at compile time (never an instruction of their own) |

use ep9_bytecode::Opcode;

/// The class F families (the RuntimeTable entries 18 and 19; `ep9_vm::tier::Family`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    /// `family_number` (18): the int32 arithmetic and the compares.
    Number,
    /// `family_access` (19): the named loads and stores, the global load, the context slots
    /// and `LdaConstant`.
    Access,
}

/// What a class I template calls when its inline path misses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Miss {
    /// Never misses.
    None,
    /// The family entry: it runs the T0 body (fast, record, cold).
    Family(Family),
    /// `step1`: it runs the T0 arm.
    Step,
}

/// The control seams that an opcode uses (the S4 design, section 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Seam {
    /// `Return`: the return seam.
    Return,
    /// `Throw` (`rt.throw`, then the throw seam) and `ReThrow` (`step1`, then the leave seam).
    Throw,
    /// The call seam of form N: `rt.record_call` (when the opcode records a call), then
    /// `rt.call_any`.
    Call {
        /// The opcode records a call in the window (`profile::record_call`).
        record: bool,
    },
    /// `Construct`: the construct seam of form N, `rt.construct` (entry 20), then the step
    /// result rule. The entry runs the T0 arm and a pushed callee frame in T0, so the construct
    /// site gets the T0 state.
    Construct,
}

/// The template class of an opcode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    /// Class I, with its miss.
    Inline(Miss),
    /// Class F.
    Family(Family),
    /// Class S.
    Step,
    /// A control seam.
    Seam(Seam),
    /// `Wide`, `ExtraWide`: decoded with the instruction after them.
    Prefix,
}

impl Class {
    /// The family whose entry runs this opcode, on the inline miss or as class F.
    pub const fn family(self) -> Option<Family> {
        match self {
            Class::Inline(Miss::Family(f)) | Class::Family(f) => Some(f),
            _ => None,
        }
    }

    /// The index of the share report (`Cx.tier_ops`; `ep9_vm::tier::OPS_I`, `OPS_F`,
    /// `OPS_S`): seams count as class S (a table call), a prefix never runs.
    pub const fn ops_index(self) -> usize {
        match self {
            Class::Inline(_) => 0,
            Class::Family(_) => 1,
            Class::Step | Class::Seam(_) | Class::Prefix => 2,
        }
    }
}

/// The longest register list of a `SuspendGenerator` or a `ResumeGenerator` with inline text: a longer one
/// is a step, as T0 copies it faster than this text (`ep9_vm::generator::HOT_LIST`).
pub const GENERATOR_LIST_MAX: i64 = 64;

/// The class of `op` (rule T-1: no wildcard arm).
pub const fn class_of(op: Opcode) -> Class {
    use Class::{Family as F, Inline as I, Seam as Z, Step as S};
    use Family::{Access as A, Number as N};
    use Opcode as O;
    const NONE: Miss = Miss::None;
    const NUM: Miss = Miss::Family(N);
    const ACC: Miss = Miss::Family(A);
    const CALL_R: Seam = Seam::Call { record: true };
    match op {
        O::Wide | O::ExtraWide => Class::Prefix,
        // Never in verified code; step1 gives the internal error of a bad opcode.
        O::Illegal | O::TailCall => S,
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
        | O::Mov
        | O::LdaCurrentFunction
        | O::LdaNewTarget => I(NONE),
        O::LdaConstant => I(NONE),
        // ---- globals, contexts, lookup slots, modules ----
        O::LdaGlobal | O::LdaGlobalInsideTypeof => I(ACC),
        O::StaGlobal => I(Miss::Step),
        O::PushContext | O::PopContext | O::LdaCurrentContext => I(NONE),
        O::LdaContextSlot
        | O::LdaImmutableContextSlot
        | O::LdaCurrentContextSlot
        | O::LdaImmutableCurrentContextSlot
        | O::LdaCurrentContextSlotStar
        | O::LdaContextSlotStar => I(ACC),
        O::StaContextSlot | O::StaCurrentContextSlot => I(ACC),
        O::LdaLookupSlot | O::LdaLookupSlotInsideTypeof | O::StaLookupSlot => S,
        O::LdaModuleVariable => I(Miss::Step),
        O::StaModuleVariable => S,
        // ---- properties ----
        O::GetNamedProperty | O::GetNamedPropertyStar => I(ACC),
        O::SetNamedProperty | O::DefineNamedOwnProperty => I(ACC),
        // `DefineKeyedOwnProperty`: the add of a private name; another one is S.
        O::GetKeyedProperty | O::SetKeyedProperty | O::DefineKeyedOwnProperty => I(Miss::Step),
        O::GetNamedPropertyFromSuper
        | O::StaInArrayLiteral
        | O::DefineKeyedOwnPropertyInLiteral => S,
        // ---- arithmetic: the int32 add, subtract, logic and constant shift paths inline
        // (the Spike B set and T1 S6), the rest of the number family F ----
        O::Add
        | O::AddSmi
        | O::Inc
        | O::Sub
        | O::SubSmi
        | O::Dec
        | O::BitwiseOr
        | O::BitwiseXor
        | O::BitwiseAnd
        | O::BitwiseOrSmi
        | O::BitwiseXorSmi
        | O::BitwiseAndSmi
        | O::BitwiseNot
        | O::ShiftLeftSmi
        | O::ShiftRightSmi
        | O::ShiftRightLogicalSmi => I(NUM),
        O::Mul | O::Div => I(NUM),
        O::ShiftLeft | O::ShiftRight | O::ShiftRightLogical | O::Negate | O::MulSmi => I(NUM),
        // The text has the common cases of these inline (`Emitter::class_here`). The choice of the
        // functions counts the call: a double and a negative left operand of `%` take it, and a function
        // with 100 divisions of doubles by constants is faster in T0 on some x86-64 processors.
        O::DivSmi | O::Mod | O::ModSmi => F(N),
        O::Exp | O::ExpSmi => F(N),
        O::LogicalNot => I(NONE),
        O::ToBooleanLogicalNot => I(NONE),
        O::TypeOf => S,
        O::DeletePropertyStrict | O::DeletePropertySloppy => S,
        // ---- compares ----
        O::TestLessThan
        | O::TestEqual
        | O::TestEqualStrict
        | O::TestGreaterThan
        | O::TestLessThanOrEqual
        | O::TestGreaterThanOrEqual => I(NUM),
        O::TestNull | O::TestReferenceEqual | O::TestTypeOf => I(NONE),
        // The front end makes no TestUndetectable.
        O::TestInstanceOf => I(Miss::Step),
        O::TestIn | O::TestUndetectable => S,
        // ---- conversions ----
        O::ToNumber | O::ToNumeric => I(Miss::Step),
        O::ToObject => I(Miss::Step),
        O::ToName | O::ToString => S,
        // ---- `!!x` and `x === undefined` (KNOWN-TRUTH, rule X7 of the front end) ----
        O::ToBoolean => I(NONE),
        O::TestUndefined => I(NONE),
        // ---- calls: the opcodes of call_any take the call seam ----
        O::CallAnyReceiver
        | O::CallProperty
        | O::CallProperty0
        | O::CallProperty1
        | O::CallProperty2
        | O::CallUndefinedReceiver
        | O::CallUndefinedReceiver0
        | O::CallUndefinedReceiver1
        | O::CallUndefinedReceiver2 => Z(CALL_R),
        O::Construct => Z(Seam::Construct),
        O::CallWithSpread | O::CallRuntime | O::ConstructWithSpread | O::CallRuntimeForPair => S,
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
        | O::CreateMappedArguments
        | O::CreateUnmappedArguments
        | O::CreateRestParameter => S,
        // ---- control flow ----
        O::JumpLoop
        | O::Jump
        | O::JumpIfTrue
        | O::JumpIfFalse
        | O::JumpIfNull
        | O::JumpIfNotNull
        | O::JumpIfUndefined
        | O::JumpIfNotUndefined
        | O::JumpIfUndefinedOrNull => I(NONE),
        O::JumpIfToBooleanTrue | O::JumpIfToBooleanFalse => I(NONE),
        O::SwitchOnSmi => I(Miss::Step),
        O::JumpIfJSReceiver => I(NONE),
        O::JumpIfForInDone => S,
        // ---- iteration ----
        O::ForInEnumerate | O::ForInPrepare | O::ForInNext | O::ForInStep | O::GetIterator => S,
        // ---- exceptions and returns ----
        O::Throw | O::ReThrow => Z(Seam::Throw),
        O::Return => Z(Seam::Return),
        O::ThrowReferenceErrorIfHole => I(Miss::Step),
        O::SetPendingMessage | O::ThrowIfNotSuperConstructor => S,
        O::ThrowSuperNotCalledIfHole
        | O::ThrowSuperAlreadyCalledIfNotHole
        | O::GetSuperConstructor => I(Miss::Step),
        // ---- generators and async functions, and the debugger ----
        O::SwitchOnGeneratorState | O::SuspendGenerator | O::ResumeGenerator => I(Miss::Step),
        O::Debugger => S,
    }
}

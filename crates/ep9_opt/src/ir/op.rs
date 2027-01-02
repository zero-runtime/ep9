//! The ops of the graph, and what each one takes, gives, reads and writes.
//!
//! ```text
//!  family      ops                                                          leaves  memory
//!  values      Param Const ConstInt32 ConstFloat64 UnitConst Phi            -       -
//!              SlotLoad FrameWord Realm                                     -       reads the frame
//!              ContextOf FunctionContext ConstOf                            -       -
//!  checks      CheckInt32 CheckNumber CheckBool CheckNotHole                guard   -
//!              TruncateInt32 TruncateFloat64                                guard   -
//!              CheckShape CheckArray CheckShapes CheckValid                 guard   reads
//!              CheckString CheckObject CheckTag CheckIs Float64ToInt32      guard   -
//!              CheckTarget CheckIter                                        guard   -
//!              CheckKnown CheckPrototype                                    guard   reads
//!              CheckView CheckIndex CheckUint32                             guard   -
//!              CheckGetter                                                  guard   reads
//!  int32       Int32(And Or Xor Shl Sar Min Max Imul) Clz32                 -       -
//!              Int32(Add Sub Mul Div Mod Shr)                               guard   -
//!  double      Float64(Add Sub Mul Div Min Max) Float64Neg Int32ToFloat64   -       -
//!              Uint32ToFloat64 ClampToUint8                                 -       -
//!              Float64Fn(Sqrt Abs Floor Ceil Trunc Round Fround Sign)       -       -
//!              Float64Call(Sin Cos Pow Mod ..): a routine of the VM         -       -
//!  compare     CompareInt32 CompareFloat64 IsTrue IsFalse IsNullish         -       -
//!              RefEqual BoolNot Float64ToBool Is Truthy IsTarget
//!  box         BoxInt32 BoxFloat64 BoxBool                                  -       -
//!  memory      LoadField LoadSlotsField ArrayLength Elements                -       reads
//!              LoadElement LoadContextSlot LoadCases                        guard   reads
//!              StoreElement StoreCases StoreContextSlot                     guard   reads, writes
//!              StoreField AddField                                          -       reads, writes
//!              NewObject InitField                                          -       -
//!              ViewLength ViewData LoadView                                 -       reads
//!              StoreView                                                    -       writes
//!              StringLength                                                 -       -
//!              CodeUnit                                                     yes     cold
//!  safepoints  Step StepBranch CallAny                                      T0      writes all
//!              Poll                                                         T0      -
//!  control     Jump Branch Return LeaveT0                                -       -
//!              Exit                                                         guard   -
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | O1 | Each property of an op is a `match` with no wildcard arm or a list that the tests walk. A new op does not build, or fails a test, until it has its rows |
//! | O2 | New variants go at the end of their family block |
//! | O3 | The checks of a guard run before any effect of its node: after a failed check the instruction has not started |
//! | O4 | An op has no bytecode offset of its own: the node has it ([`crate::ir::Node::bc`]) |

use core::fmt;

use ep9_bytecode::Register;
use ep9_facts::{ElementsKind, ElementsKindSet, ViewSet};

use super::ty::{Repr, Ty};
use super::{CaseList, CellRef, IdSet, ShapeSpan};
use crate::request::ValueBits;

/// An int32 operation with two inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Int32Op {
    /// `&`.
    And,
    /// `|`.
    Or,
    /// `^`.
    Xor,
    /// `<<` by the low 5 bits.
    Shl,
    /// `>>` by the low 5 bits.
    Sar,
    /// `+`. Leaves when the result is no int32.
    Add,
    /// `-`. Leaves when the result is no int32.
    Sub,
    /// `*`. Leaves when the result is no int32 or is -0.
    Mul,
    /// `/`. Leaves when the divisor is 0, when there is a remainder, and when the result is -0 or
    /// no int32.
    Div,
    /// `%`. Leaves when the divisor is 0 and when the result is -0.
    Mod,
    /// `>>>` by the low 5 bits. Leaves when the result is no int32.
    Shr,
    /// `Math.min`.
    Min,
    /// `Math.max`.
    Max,
    /// `Math.imul`: the low 32 bits of the product.
    Imul,
    /// [`Int32Op::Add`] whose inputs can not give another result than an int32 (rule V12 of `verify`).
    AddIn,
    /// [`Int32Op::Sub`] of that kind.
    SubIn,
    /// [`Int32Op::Mul`] of that kind: it does not leave. A -0 is 0: there is none, or no use can tell.
    MulIn,
    /// A product that is an int32 and leaves for -0.
    MulZero,
    /// A product that leaves for a result that is no int32. A -0 is 0, and no use can tell.
    MulWide,
    /// [`Int32Op::Mod`] of a value that is not negative by one that is not 0.
    ModIn,
    /// [`Int32Op::Shr`] whose result has no sign bit.
    ShrIn,
    /// The low 32 bits of a sum: each use reads no more of it (`ir/low.rs`).
    AddLow,
    /// The low 32 bits of a difference.
    SubLow,
    /// The low 32 bits of a product.
    MulLow,
}

impl Int32Op {
    /// Every operation.
    pub const ALL: [Int32Op; 24] = [
        Int32Op::And,
        Int32Op::Or,
        Int32Op::Xor,
        Int32Op::Shl,
        Int32Op::Sar,
        Int32Op::Add,
        Int32Op::Sub,
        Int32Op::Mul,
        Int32Op::Div,
        Int32Op::Mod,
        Int32Op::Shr,
        Int32Op::Min,
        Int32Op::Max,
        Int32Op::Imul,
        Int32Op::AddIn,
        Int32Op::SubIn,
        Int32Op::MulIn,
        Int32Op::MulZero,
        Int32Op::MulWide,
        Int32Op::ModIn,
        Int32Op::ShrIn,
        Int32Op::AddLow,
        Int32Op::SubLow,
        Int32Op::MulLow,
    ];

    /// The operation with every check: another name for one of the last ten.
    pub const fn checked(self) -> Int32Op {
        match self {
            Int32Op::AddIn | Int32Op::AddLow => Int32Op::Add,
            Int32Op::SubIn | Int32Op::SubLow => Int32Op::Sub,
            Int32Op::MulIn | Int32Op::MulZero | Int32Op::MulWide | Int32Op::MulLow => Int32Op::Mul,
            Int32Op::ModIn => Int32Op::Mod,
            Int32Op::ShrIn => Int32Op::Shr,
            op => op,
        }
    }

    /// The operation with no check, if it has such a form.
    pub const fn free(self) -> Int32Op {
        match self.checked() {
            Int32Op::Add => Int32Op::AddIn,
            Int32Op::Sub => Int32Op::SubIn,
            Int32Op::Mul => Int32Op::MulIn,
            Int32Op::Mod => Int32Op::ModIn,
            Int32Op::Shr => Int32Op::ShrIn,
            op => op,
        }
    }

    /// The low 32 bits of a sum, of a difference or of a product.
    pub const fn low(self) -> Option<Int32Op> {
        match self.checked() {
            Int32Op::Add => Some(Int32Op::AddLow),
            Int32Op::Sub => Some(Int32Op::SubLow),
            Int32Op::Mul => Some(Int32Op::MulLow),
            _ => None,
        }
    }

    /// True for an op that [`Int32Op::low`] gives.
    pub const fn is_low(self) -> bool {
        matches!(self, Int32Op::AddLow | Int32Op::SubLow | Int32Op::MulLow)
    }

    /// True if the op needs no guard: the result is an int32 for any inputs, or for those that it has.
    pub const fn proven(self) -> bool {
        matches!(
            self,
            Int32Op::And
                | Int32Op::Or
                | Int32Op::Xor
                | Int32Op::Shl
                | Int32Op::Sar
                | Int32Op::Min
                | Int32Op::Max
                | Int32Op::Imul
                | Int32Op::AddIn
                | Int32Op::SubIn
                | Int32Op::MulIn
                | Int32Op::ModIn
                | Int32Op::ShrIn
                | Int32Op::AddLow
                | Int32Op::SubLow
                | Int32Op::MulLow
        )
    }

    /// The result; `None` when the op leaves. This is the meaning of the op: the machine code and
    /// the evaluator follow it. `None` for a [`Int32Op::proven`] op, or for a [`Int32Op::MulZero`] with a
    /// product that is no int32: the graph is wrong, and the code gives a wrong number.
    pub const fn eval(self, a: i32, b: i32) -> Option<i32> {
        match self {
            Int32Op::MulIn | Int32Op::MulWide => a.checked_mul(b),
            Int32Op::AddIn
            | Int32Op::SubIn
            | Int32Op::MulZero
            | Int32Op::ModIn
            | Int32Op::ShrIn => self.checked().eval(a, b),
            Int32Op::And => Some(a & b),
            Int32Op::Or => Some(a | b),
            Int32Op::Xor => Some(a ^ b),
            Int32Op::Shl => Some(a.wrapping_shl(b as u32)),
            Int32Op::Sar => Some(a.wrapping_shr(b as u32)),
            Int32Op::Add => a.checked_add(b),
            Int32Op::Sub => a.checked_sub(b),
            Int32Op::Mul => match a.checked_mul(b) {
                Some(0) if a < 0 || b < 0 => None,
                r => r,
            },
            Int32Op::Div => match (a.checked_rem(b), a.checked_div(b)) {
                (Some(0), Some(0)) if b < 0 => None,
                (Some(0), r) => r,
                _ => None,
            },
            Int32Op::Mod => match a.checked_rem(b) {
                Some(0) if a < 0 => None,
                r => r,
            },
            Int32Op::Shr => {
                let r = (a as u32).wrapping_shr(b as u32);
                if r > i32::MAX as u32 {
                    None
                } else {
                    Some(r as i32)
                }
            }
            Int32Op::Min => Some(if a < b { a } else { b }),
            Int32Op::Max => Some(if a > b { a } else { b }),
            Int32Op::Imul | Int32Op::MulLow => Some(a.wrapping_mul(b)),
            Int32Op::AddLow => Some(a.wrapping_add(b)),
            Int32Op::SubLow => Some(a.wrapping_sub(b)),
        }
    }

    /// The name in a printed graph.
    pub const fn name(self) -> &'static str {
        match self {
            Int32Op::And => "And",
            Int32Op::Or => "Or",
            Int32Op::Xor => "Xor",
            Int32Op::Shl => "Shl",
            Int32Op::Sar => "Sar",
            Int32Op::Add => "Add",
            Int32Op::Sub => "Sub",
            Int32Op::Mul => "Mul",
            Int32Op::Div => "Div",
            Int32Op::Mod => "Mod",
            Int32Op::Shr => "Shr",
            Int32Op::Min => "Min",
            Int32Op::Max => "Max",
            Int32Op::Imul => "Imul",
            Int32Op::AddIn => "AddIn",
            Int32Op::SubIn => "SubIn",
            Int32Op::MulIn => "MulIn",
            Int32Op::MulZero => "MulZero",
            Int32Op::MulWide => "MulWide",
            Int32Op::ModIn => "ModIn",
            Int32Op::ShrIn => "ShrIn",
            Int32Op::AddLow => "AddLow",
            Int32Op::SubLow => "SubLow",
            Int32Op::MulLow => "MulLow",
        }
    }
}

/// A double operation with two inputs: one IEEE operation, never a fused one (H36). A double `%`
/// is a generic step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FloatOp {
    /// `+`.
    Add,
    /// `-`.
    Sub,
    /// `*`.
    Mul,
    /// `/`.
    Div,
    /// `Math.min`: a NaN if one of the two is a NaN; -0 is below 0.
    Min,
    /// `Math.max`: a NaN if one of the two is a NaN; 0 is above -0.
    Max,
}

impl FloatOp {
    /// Every operation.
    pub const ALL: [FloatOp; 6] = [
        FloatOp::Add,
        FloatOp::Sub,
        FloatOp::Mul,
        FloatOp::Div,
        FloatOp::Min,
        FloatOp::Max,
    ];

    /// The result.
    pub fn eval(self, a: f64, b: f64) -> f64 {
        match self {
            FloatOp::Add => a + b,
            FloatOp::Sub => a - b,
            FloatOp::Mul => a * b,
            FloatOp::Div => a / b,
            // `a + b` is a NaN if one is. Two equal numbers differ only as 0 and -0.
            FloatOp::Min | FloatOp::Max if a.is_nan() || b.is_nan() => a + b,
            FloatOp::Min if a == b => f64::from_bits(a.to_bits() | b.to_bits()),
            FloatOp::Max if a == b => f64::from_bits(a.to_bits() & b.to_bits()),
            FloatOp::Min => {
                if a < b {
                    a
                } else {
                    b
                }
            }
            FloatOp::Max => {
                if a > b {
                    a
                } else {
                    b
                }
            }
        }
    }

    /// The name in a printed graph.
    pub const fn name(self) -> &'static str {
        match self {
            FloatOp::Add => "Add",
            FloatOp::Sub => "Sub",
            FloatOp::Mul => "Mul",
            FloatOp::Div => "Div",
            FloatOp::Min => "Min",
            FloatOp::Max => "Max",
        }
    }
}

/// A function of one double: the functions of `Math` that need no call (H36). The result has the bits of
/// the function that T0 calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FloatFn {
    /// `Math.sqrt`.
    Sqrt,
    /// `Math.abs`.
    Abs,
    /// `Math.floor`: -0 stays.
    Floor,
    /// `Math.ceil`: -0 for a number between -1 and 0.
    Ceil,
    /// `Math.trunc`: -0 for a number between -1 and 0.
    Trunc,
    /// `Math.round`: a half goes up; -0 for -0.5 to -0.
    Round,
    /// `Math.fround`.
    Fround,
    /// `Math.sign`: 0, -0 and a NaN stay.
    Sign,
}

impl FloatFn {
    /// Every function.
    pub const ALL: [FloatFn; 8] = [
        FloatFn::Sqrt,
        FloatFn::Abs,
        FloatFn::Floor,
        FloatFn::Ceil,
        FloatFn::Trunc,
        FloatFn::Round,
        FloatFn::Fround,
        FloatFn::Sign,
    ];

    /// The result.
    pub fn eval(self, a: f64) -> f64 {
        match self {
            FloatFn::Sqrt => a.sqrt(),
            FloatFn::Abs => a.abs(),
            FloatFn::Floor => a.floor(),
            FloatFn::Ceil => a.ceil(),
            FloatFn::Trunc => a.trunc(),
            // The integer above, or the one below it if that is nearer. `up - 0.5` is exact, or it is
            // rounded to a number that is not above `a`: from 2^52 on `up` is `a`.
            FloatFn::Round => {
                let up = a.ceil();
                if up - 0.5 > a { up - 1.0 } else { up }
            }
            FloatFn::Fround => f64::from(a as f32),
            FloatFn::Sign if a == 0.0 || a.is_nan() => a,
            FloatFn::Sign => 1f64.copysign(a),
        }
    }

    /// The name in a printed graph.
    pub const fn name(self) -> &'static str {
        match self {
            FloatFn::Sqrt => "Sqrt",
            FloatFn::Abs => "Abs",
            FloatFn::Floor => "Floor",
            FloatFn::Ceil => "Ceil",
            FloatFn::Trunc => "Trunc",
            FloatFn::Round => "Round",
            FloatFn::Fround => "Fround",
            FloatFn::Sign => "Sign",
        }
    }
}

/// A function of doubles that a routine of the VM computes, the one that T0 calls: the entry `math` of the runtime
/// table. So the result has the same bits. It reads no memory, throws nothing and is no safepoint.
///
/// The number of each is that of the function in the builtin module `math`, which never changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum FloatCall {
    /// `Math.pow`, and `**`.
    Pow = 6,
    /// `Math.exp`.
    Exp = 12,
    /// `Math.log`.
    Log = 14,
    /// `Math.acos`.
    Acos = 16,
    /// `Math.acosh`.
    Acosh = 17,
    /// `Math.asin`.
    Asin = 18,
    /// `Math.asinh`.
    Asinh = 19,
    /// `Math.atan`.
    Atan = 20,
    /// `Math.atanh`.
    Atanh = 21,
    /// `Math.atan2`.
    Atan2 = 22,
    /// `Math.cbrt`.
    Cbrt = 23,
    /// `Math.cos`.
    Cos = 24,
    /// `Math.cosh`.
    Cosh = 25,
    /// `Math.expm1`.
    Expm1 = 26,
    /// `Math.hypot` of two numbers.
    Hypot = 27,
    /// `Math.log1p`.
    Log1p = 28,
    /// `Math.log10`.
    Log10 = 29,
    /// `Math.log2`.
    Log2 = 30,
    /// `Math.sin`.
    Sin = 31,
    /// `Math.sinh`.
    Sinh = 32,
    /// `Math.tan`.
    Tan = 33,
    /// `Math.tanh`.
    Tanh = 34,
    /// `Math.f16round`.
    F16round = 35,
    /// `%`. It is no builtin.
    Mod = 0x1ff,
}

impl FloatCall {
    /// Every function of `Math`, with its name in JS.
    pub const ALL: [(&'static str, FloatCall); 23] = [
        ("pow", FloatCall::Pow),
        ("exp", FloatCall::Exp),
        ("log", FloatCall::Log),
        ("acos", FloatCall::Acos),
        ("acosh", FloatCall::Acosh),
        ("asin", FloatCall::Asin),
        ("asinh", FloatCall::Asinh),
        ("atan", FloatCall::Atan),
        ("atanh", FloatCall::Atanh),
        ("atan2", FloatCall::Atan2),
        ("cbrt", FloatCall::Cbrt),
        ("cos", FloatCall::Cos),
        ("cosh", FloatCall::Cosh),
        ("expm1", FloatCall::Expm1),
        ("hypot", FloatCall::Hypot),
        ("log1p", FloatCall::Log1p),
        ("log10", FloatCall::Log10),
        ("log2", FloatCall::Log2),
        ("sin", FloatCall::Sin),
        ("sinh", FloatCall::Sinh),
        ("tan", FloatCall::Tan),
        ("tanh", FloatCall::Tanh),
        ("f16round", FloatCall::F16round),
    ];

    /// True for a function of two numbers.
    pub const fn two(self) -> bool {
        use FloatCall as F;
        matches!(self, F::Pow | F::Atan2 | F::Hypot | F::Mod)
    }

    /// The name in a printed graph.
    pub const fn name(self) -> &'static str {
        use FloatCall as F;
        match self {
            F::Pow => "Pow",
            F::Exp => "Exp",
            F::Log => "Log",
            F::Acos => "Acos",
            F::Acosh => "Acosh",
            F::Asin => "Asin",
            F::Asinh => "Asinh",
            F::Atan => "Atan",
            F::Atanh => "Atanh",
            F::Atan2 => "Atan2",
            F::Cbrt => "Cbrt",
            F::Cos => "Cos",
            F::Cosh => "Cosh",
            F::Expm1 => "Expm1",
            F::Hypot => "Hypot",
            F::Log1p => "Log1p",
            F::Log10 => "Log10",
            F::Log2 => "Log2",
            F::Sin => "Sin",
            F::Sinh => "Sinh",
            F::Tan => "Tan",
            F::Tanh => "Tanh",
            F::F16round => "F16round",
            F::Mod => "Mod",
        }
    }
}

/// A comparison. Int32 inputs compare as signed numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cond {
    /// `<`.
    Lt,
    /// `>`.
    Gt,
    /// `<=`.
    Le,
    /// `>=`.
    Ge,
    /// `==`.
    Eq,
    /// `!=`.
    Ne,
}

impl Cond {
    /// Every condition.
    pub const ALL: [Cond; 6] = [Cond::Lt, Cond::Gt, Cond::Le, Cond::Ge, Cond::Eq, Cond::Ne];

    /// The condition on two int32 values.
    pub const fn int32(self, a: i32, b: i32) -> bool {
        match self {
            Cond::Lt => a < b,
            Cond::Gt => a > b,
            Cond::Le => a <= b,
            Cond::Ge => a >= b,
            Cond::Eq => a == b,
            Cond::Ne => a != b,
        }
    }

    /// The condition on two doubles, as JS: with a NaN only [`Cond::Ne`] is true.
    pub fn float64(self, a: f64, b: f64) -> bool {
        match self {
            Cond::Lt => a < b,
            Cond::Gt => a > b,
            Cond::Le => a <= b,
            Cond::Ge => a >= b,
            Cond::Eq => a == b,
            Cond::Ne => a != b,
        }
    }

    /// The condition with the two inputs changed over.
    pub const fn swap(self) -> Cond {
        match self {
            Cond::Lt => Cond::Gt,
            Cond::Gt => Cond::Lt,
            Cond::Le => Cond::Ge,
            Cond::Ge => Cond::Le,
            Cond::Eq => Cond::Eq,
            Cond::Ne => Cond::Ne,
        }
    }

    /// The condition that is true when this one is false. For int32 only: `!(a < b)` is not
    /// `a >= b` when a double input is a NaN.
    pub const fn negate_int32(self) -> Cond {
        match self {
            Cond::Lt => Cond::Ge,
            Cond::Gt => Cond::Le,
            Cond::Le => Cond::Gt,
            Cond::Ge => Cond::Lt,
            Cond::Eq => Cond::Ne,
            Cond::Ne => Cond::Eq,
        }
    }

    /// The name in a printed graph.
    pub const fn name(self) -> &'static str {
        match self {
            Cond::Lt => "Lt",
            Cond::Gt => "Gt",
            Cond::Le => "Le",
            Cond::Ge => "Ge",
            Cond::Eq => "Eq",
            Cond::Ne => "Ne",
        }
    }
}

/// The forms of the elements cell that an element op takes. Any other cell leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stores {
    /// A cell of Values (the int32 kinds and the general kinds).
    Values,
    /// A cell of raw doubles.
    Doubles,
    /// Either; the code tests the kind byte of the cell.
    Both,
}

impl Stores {
    /// The forms of the elements kinds in `kinds`. `None` if the set is empty or has a kind with no
    /// fast form (a dictionary).
    pub fn of(kinds: ElementsKindSet) -> Option<Stores> {
        let (mut values, mut doubles) = (false, false);
        for k in kinds.kinds() {
            match k {
                ElementsKind::PackedInt32
                | ElementsKind::HoleyInt32
                | ElementsKind::PackedElements
                | ElementsKind::HoleyElements => values = true,
                ElementsKind::PackedDouble | ElementsKind::HoleyDouble => doubles = true,
                ElementsKind::Dictionary => return None,
            }
        }
        match (values, doubles) {
            (true, true) => Some(Stores::Both),
            (true, false) => Some(Stores::Values),
            (false, true) => Some(Stores::Doubles),
            (false, false) => None,
        }
    }

    /// The kinds whose cell has one of the forms.
    pub fn kinds(self) -> ElementsKindSet {
        let all = ElementsKind::ALL.iter().map(|&k| ElementsKindSet::of(k));
        let mine = all.filter(|&k| match Stores::of(k) {
            Some(form) => self == Stores::Both || self == form,
            None => false,
        });
        mine.fold(ElementsKindSet::EMPTY, ElementsKindSet::union)
    }

    /// The forms that are in both.
    pub fn intersect(self, o: Stores) -> Option<Stores> {
        match (self, o) {
            (Stores::Both, s) | (s, Stores::Both) => Some(s),
            (a, b) => (a == b).then_some(a),
        }
    }

    /// The name in a printed graph.
    pub const fn name(self) -> &'static str {
        match self {
            Stores::Values => "values",
            Stores::Doubles => "doubles",
            Stores::Both => "both",
        }
    }
}

/// The element type of a typed array whose element is one load or store (rule W1 of `build/view.rs`). The
/// numbers are the places in spec Table 71, which are those of the VM: the kind byte of a view is that of the
/// first view and this number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ViewType {
    /// Int8Array.
    Int8 = 0,
    /// Uint8Array.
    Uint8 = 1,
    /// Uint8ClampedArray.
    Uint8Clamped = 2,
    /// Int16Array.
    Int16 = 3,
    /// Uint16Array.
    Uint16 = 4,
    /// Int32Array.
    Int32 = 5,
    /// Uint32Array.
    Uint32 = 6,
    /// Float32Array.
    Float32 = 10,
    /// Float64Array.
    Float64 = 11,
}

impl ViewType {
    /// Every type.
    pub const ALL: [ViewType; 9] = [
        ViewType::Int8,
        ViewType::Uint8,
        ViewType::Uint8Clamped,
        ViewType::Int16,
        ViewType::Uint16,
        ViewType::Int32,
        ViewType::Uint32,
        ViewType::Float32,
        ViewType::Float64,
    ];

    /// The one type of the set, if it has a plain form.
    pub fn of(set: ViewSet) -> Option<ViewType> {
        let one = |t: &ViewType| ViewSet::from_bits(1 << t.number()) == Some(set);
        ViewType::ALL.into_iter().find(one)
    }

    /// The place in spec Table 71.
    pub const fn number(self) -> u8 {
        self as u8
    }

    /// The bytes of an element, as a power of 2.
    pub const fn shift(self) -> u8 {
        match self {
            ViewType::Int8 | ViewType::Uint8 | ViewType::Uint8Clamped => 0,
            ViewType::Int16 | ViewType::Uint16 => 1,
            ViewType::Int32 | ViewType::Uint32 | ViewType::Float32 => 2,
            ViewType::Float64 => 3,
        }
    }

    /// The form of an element. The one of a Uint32Array is the int32 with the same bits: a
    /// [`Op::Uint32ToFloat64`] or a [`Op::CheckUint32`] of it is the number.
    pub const fn repr(self) -> Repr {
        match self {
            ViewType::Float32 | ViewType::Float64 => Repr::Float64,
            _ => Repr::Int32,
        }
    }

    /// The int32 of the element with these bits. For the types with [`Repr::Int32`].
    pub const fn int32(self, bits: u64) -> i32 {
        match self {
            ViewType::Int8 => bits as i8 as i32,
            ViewType::Uint8 | ViewType::Uint8Clamped => bits as u8 as i32,
            ViewType::Int16 => bits as i16 as i32,
            ViewType::Uint16 => bits as u16 as i32,
            _ => bits as i32,
        }
    }

    /// The double of the element with these bits. For the types with [`Repr::Float64`].
    pub fn float64(self, bits: u64) -> f64 {
        match self {
            ViewType::Float32 => f64::from(f32::from_bits(bits as u32)),
            _ => f64::from_bits(bits),
        }
    }

    /// The bits of an element that gets the double `v`: one NaN, as T0 writes it.
    pub fn bits_of(self, v: f64) -> u64 {
        match self {
            ViewType::Float32 if v.is_nan() => u64::from(f32::NAN.to_bits()),
            ViewType::Float32 => u64::from((v as f32).to_bits()),
            _ if v.is_nan() => f64::NAN.to_bits(),
            _ => v.to_bits(),
        }
    }

    /// The name in a printed graph.
    pub const fn name(self) -> &'static str {
        match self {
            ViewType::Int8 => "int8",
            ViewType::Uint8 => "uint8",
            ViewType::Uint8Clamped => "uint8-clamped",
            ViewType::Int16 => "int16",
            ViewType::Uint16 => "uint16",
            ViewType::Int32 => "int32",
            ViewType::Uint32 => "uint32",
            ViewType::Float32 => "float32",
            ViewType::Float64 => "float64",
        }
    }
}

/// ToUint8Clamp of a double: 0 for a NaN, and a half goes to the even number.
pub fn clamp_to_uint8(v: f64) -> i32 {
    // A NaN stays one, and its int32 is 0.
    v.clamp(0.0, 255.0).round_ties_even() as i32
}

/// The runtime table entry that runs one instruction in T0. The three have one ABI:
/// `(cx, fp, offset, acc) -> acc at the next instruction, or 0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StepEntry {
    /// Any instruction.
    Step1,
    /// The int32 arithmetic and the compares.
    Number,
    /// The named loads and stores, the global load, the context slots, `LdaConstant`.
    Access,
}

impl StepEntry {
    /// The name in a printed graph and in the effects table.
    pub const fn name(self) -> &'static str {
        match self {
            StepEntry::Step1 => "step1",
            StepEntry::Number => "number",
            StepEntry::Access => "access",
        }
    }
}

/// A run of registers that one instruction writes; `count` 0 is none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RegRange {
    /// The first register. A run of more than one is all locals.
    pub first: Register,
    /// How many.
    pub count: u32,
}

impl RegRange {
    /// No register.
    pub const NONE: RegRange = RegRange {
        first: Register::RECEIVER,
        count: 0,
    };

    /// The one register `r`.
    pub const fn one(r: Register) -> RegRange {
        RegRange { first: r, count: 1 }
    }

    /// The registers.
    pub fn iter(self) -> impl Iterator<Item = Register> {
        (0..self.count as i32).map(move |i| Register::from_operand(self.first.to_operand() + i))
    }

    /// True if `r` is one of them.
    pub fn contains(self, r: Register) -> bool {
        let i = i64::from(r.to_operand()) - i64::from(self.first.to_operand());
        i >= 0 && i < i64::from(self.count)
    }
}

/// A word of the frame header that JS can see.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameWord {
    /// The function that runs.
    Callee,
    /// `new.target`.
    NewTarget,
    /// The current context. A step of `PushContext` or `PopContext` changes it.
    Context,
}

/// A cell of the current realm. It is one cell as long as the function runs: a call that goes to another
/// realm comes back to this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RealmCell {
    /// The global object.
    Global,
    /// The global lexical record: the `let`, `const` and `class` bindings of the scripts.
    Lexical,
}

/// The place of a field, as a byte offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FieldAt {
    /// In the object.
    Inside(u32),
    /// In the SLOTS cell of the object.
    Outside(u32),
}

impl FieldAt {
    /// The load of the field.
    pub const fn load(self) -> Op {
        match self {
            FieldAt::Inside(offset) => Op::LoadField { offset },
            FieldAt::Outside(offset) => Op::LoadSlotsField { offset },
        }
    }
}

impl fmt::Display for FieldAt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FieldAt::Inside(o) => write!(f, "+{o}"),
            FieldAt::Outside(o) => write!(f, "slots+{o}"),
        }
    }
}

/// A set of memory classes. A node may be shared with an earlier equal node, or move over other
/// nodes, only if no node between writes a class that it reads ([`Op::reads`], [`Op::writes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Mem(u16);

impl Mem {
    /// Nothing.
    pub const NONE: Mem = Mem(0);
    /// The shape of an object, and the IC cells that name shapes.
    pub const SHAPE: Mem = Mem(1 << 0);
    /// Fields and the SLOTS cell.
    pub const FIELD: Mem = Mem(1 << 1);
    /// The elements kind of an array, and its integrity flags.
    pub const KIND: Mem = Mem(1 << 2);
    /// Which elements cell an array has.
    pub const STORE: Mem = Mem(1 << 3);
    /// The `length` of an array.
    pub const LENGTH: Mem = Mem(1 << 4);
    /// The elements.
    pub const ELEMENT: Mem = Mem(1 << 5);
    /// Context slots, and the current context of the frame.
    pub const CONTEXT: Mem = Mem(1 << 6);
    /// The register slots of the frame.
    pub const FRAME: Mem = Mem(1 << 7);
    /// The state of the validity cells: which objects are on a prototype chain, and what they have.
    pub const CHAIN: Mem = Mem(1 << 8);
    /// The bytes and the length that a typed array has: only JS and the host change them (a buffer that is
    /// detached).
    pub const VIEW: Mem = Mem(1 << 9);
    /// The bytes of the buffers: two typed arrays can be on the same ones.
    pub const BYTES: Mem = Mem(1 << 10);
    /// Everything.
    pub const ALL: Mem = Mem(0x7FF);

    /// The classes of both.
    pub const fn union(self, o: Mem) -> Mem {
        Mem(self.0 | o.0)
    }

    /// True if no class is in both.
    pub const fn disjoint(self, o: Mem) -> bool {
        self.0 & o.0 == 0
    }
}

/// What a node does to the values in registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Safepoint {
    /// Nothing.
    None,
    /// The table call is in a cold block. The hot path keeps its registers; the cold block does the
    /// sync, saves what is live and loads it again.
    Cold,
    /// Always a table call: a sync before it, and no register holds a value after it.
    Hot,
}

/// What a node does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    // ---- values ----
    /// The receiver or a parameter at entry.
    Param(Register),
    /// An immediate Value, never a cell.
    Const(u64),
    /// An int32.
    ConstInt32(i32),
    /// A double, by its bits.
    ConstFloat64(u64),
    /// Entry i of the constant pool of the function, read through the FunctionInfo (a string or a
    /// BigInt; a number is a [`Op::ConstInt32`] or a [`Op::ConstFloat64`]).
    UnitConst(u32),
    /// The phi of a block: one input for each predecessor, in their order.
    Phi,
    /// The frame slot of a register that the step just above it wrote.
    SlotLoad(Register),
    /// A word of the frame header.
    FrameWord(FrameWord),
    /// A cell of the current realm.
    Realm(RealmCell),
    /// The context that the function of this index of
    /// [`LiveIds::holders`](crate::request::LiveIds::holders) was made in. A function keeps it.
    ContextOf(u32),
    /// The context that a function was made in. The input is a function for certain: it is below a
    /// [`Op::CheckTarget`], or on the way of a [`Op::IsTarget`]. A function keeps it.
    FunctionContext,
    /// Entry `i` of the constant pool of the function in the input, a cell that a check above says to be one: its
    /// strings and BigInts.
    ConstOf(u32),

    // ---- checks ----
    /// The Value is an int32. A double Value leaves, also 5.0.
    CheckInt32,
    /// The Value is a number: its double.
    CheckNumber,
    /// The Value is `true` or `false`.
    CheckBool,
    /// The Value is not the hole.
    CheckNotHole,
    /// ToInt32 of a Value that is a number. Leaves on any other Value and where
    /// [`Op::TruncateFloat64`] leaves.
    TruncateInt32,
    /// ToInt32 of a double. Leaves on a NaN, on an infinity and when the integer part is not
    /// between -2^63 and 2^63 (both not in the range).
    TruncateFloat64,
    /// The Value is a cell whose shape is a case of the IC entry at `cell` (the key word), and the
    /// handler of the case is still `handler`.
    CheckShape {
        /// The key word of the feedback slot.
        cell: CellRef,
        /// The shapes of the fact.
        shapes: ShapeSpan,
        /// The handler: an int32 Value.
        handler: u64,
    },
    /// The Value is an Array and its elements kind is one of `kinds`.
    CheckArray {
        /// The kinds that pass. A dictionary is never one of them. The empty set asks for no kind: any Array
        /// passes.
        kinds: ElementsKindSet,
        /// True for the array of a store: a frozen array leaves too.
        writable: bool,
    },
    /// The Value is a cell whose ShapeId is one of the set.
    CheckShapes(IdSet),
    /// The validity cell is valid. No input: the two are indices of
    /// [`LiveIds::holders`](crate::request::LiveIds::holders). The result is the holder. Where nothing
    /// reads a field of it, `holder` is `cell`.
    CheckValid {
        /// The validity cell.
        cell: u32,
        /// The object that has the field.
        holder: u32,
    },
    /// The Value is a string.
    CheckString,
    /// The Value is a number (`true`), or is no number (`false`). It stays a Value.
    CheckTag(bool),
    /// The Value is the live cell of this index of [`LiveIds::holders`](crate::request::LiveIds::holders):
    /// a function, or the pair of an accessor.
    CheckIs(u32),
    /// The int32 that is this double. Leaves on a fraction, on -0, on a NaN and on a number that is no
    /// int32.
    Float64ToInt32,
    /// The Value is an object: also an array or a function. What it is never changes.
    CheckObject,
    /// The function has the live cell `value` as its `prototype`, which is the first field outside of it. A
    /// constructor has the field from the start and never loses it, so it is there while the function has a
    /// SLOTS cell; one with a property table leaves.
    CheckPrototype {
        /// The offset in the SLOTS cell.
        offset: u32,
        /// The value: an index of [`LiveIds::holders`](crate::request::LiveIds::holders).
        value: u32,
    },
    /// The link with this number has its shape (rule I9 of [`LiveIds`](crate::request::LiveIds)). Only for unit
    /// text: in the text of the JIT an id is there for certain.
    CheckKnown(u32),
    /// The Value is a function whose FunctionInfo is that of the function with this id in the unit of the code:
    /// any closure of it. The code names no cell, so it is good for a unit too (rule C1 of `lower/call.rs`).
    CheckTarget(u32),
    /// The Value is an iterator over the values of an object, as `values` of an Array makes it. It stays one.
    CheckIter,
    /// The result object of a step of such an iterator, which nobody makes: `build/iter.rs` answers each read of
    /// it, so no node takes it.
    IterResult,
    // typed arrays (build/view.rs)
    /// The Value is a typed array of this type, or of any type for `None`. It has a fixed length below 2^31, or 0
    /// since its buffer was detached, and its bytes are not shared. None of that ever changes, but for that 0.
    CheckView(Option<ViewType>),
    /// The int32 index of the inputs `index, length` is not negative and below the length.
    CheckIndex,
    /// The int32 is not negative: then the number with its bits, as a uint32, is the int32.
    CheckUint32,
    /// The Value is an object with the shape of the IC entry at `cell`, and the handler of the entry is a getter
    /// that lies on its prototype chain now: the builtin with this function id.
    CheckGetter {
        /// The key word of the feedback slot.
        cell: CellRef,
        /// The word of the FunctionInfo that names the builtin.
        getter: u32,
    },

    // ---- int32 ----
    /// An int32 operation.
    Int32(Int32Op),
    /// `Math.clz32`: the zeros above the highest bit that is set; 32 for 0.
    Clz32,

    // ---- double ----
    /// A double operation.
    Float64(FloatOp),
    /// The double with the other sign.
    Float64Neg,
    /// The double of an int32.
    Int32ToFloat64,
    /// A function of a double.
    Float64Fn(FloatFn),
    /// A function of one or two doubles, by a call of the VM ([`FloatCall`]).
    Float64Call(FloatCall),
    // typed arrays (build/view.rs)
    /// The double of the uint32 with the bits of an int32.
    Uint32ToFloat64,
    /// ToUint8Clamp of a double ([`clamp_to_uint8`]).
    ClampToUint8,

    // ---- compare ----
    /// Two int32 values.
    CompareInt32(Cond),
    /// Two doubles, as JS.
    CompareFloat64(Cond),
    /// The Value is `true`.
    IsTrue,
    /// The Value is `false`.
    IsFalse,
    /// The Value is `undefined` or `null`.
    IsNullish,
    /// Two Values have the same bits.
    RefEqual,
    /// `!` of a boolean.
    BoolNot,
    /// ToBoolean of a double: false for 0, -0 and NaN.
    Float64ToBool,
    /// The Value is the live cell of this index of [`LiveIds::holders`](crate::request::LiveIds::holders).
    Is(u32),
    /// ToBoolean of a Value of any type: it never leaves. What it reads of a cell never changes: the length of
    /// a string and of a BigInt.
    Truthy,
    /// The Value is a function of the one with this id, as [`Op::CheckTarget`].
    IsTarget(u32),

    // ---- box ----
    /// The Value of an int32.
    BoxInt32,
    /// The Value of a double, as [`ValueBits::number`].
    BoxFloat64,
    /// The Value of a boolean.
    BoxBool,

    // ---- memory ----
    /// The field at a byte offset of an object below its [`Op::CheckShape`].
    LoadField {
        /// The byte offset in the object.
        offset: u32,
    },
    /// The field at a byte offset of the SLOTS cell of an object below its [`Op::CheckShape`].
    LoadSlotsField {
        /// The byte offset in the SLOTS cell.
        offset: u32,
    },
    /// The `length` of an Array.
    ArrayLength,
    /// The address of element 0 of the elements cell of an Array that has room for each index below `length`.
    /// Leaves when the array has another kind or the cell has less room; an array with the length 0 passes with any cell,
    /// and then the result is 0. Never in a frame state. Only the element ops take it: they test the bounds
    /// by `length` and the hole.
    Elements {
        /// The kinds that pass, never a dictionary. With kinds of both forms of the cell the lowest bit of the
        /// result is set for a cell of Values.
        kinds: ElementsKindSet,
    },
    /// `array[index]`, inputs `array, index` and a [`Op::Elements`] or not. Leaves when the
    /// index is not in the bounds, when the element is a hole, when the cell is of no form in
    /// `stores`, and, for a Float64 or an Int32 result, when the element is no such number.
    LoadElement {
        /// The forms of the elements cell.
        stores: Stores,
        /// The index is below `length` and not negative, so there is no test of it (rule V13 of `verify`).
        inside: bool,
        /// The kinds that the site saw: a hint for [`Op::Elements`], no claim.
        kinds: ElementsKindSet,
    },
    /// `array[index] = value`, inputs `array, index, value` and a [`Op::Elements`] or not. It
    /// leaves as [`Op::LoadElement`] does: only an element that is there takes the store. A value
    /// that the cell can not take as it is (a kind change, or a store barrier that must run) goes
    /// through `step1` in a cold block.
    StoreElement {
        /// The forms of the elements cell.
        stores: Stores,
        /// The index is below `length` and not negative, so there is no test of it (rule V13 of `verify`).
        inside: bool,
        /// The kinds that the site saw: a hint for [`Op::Elements`], no claim.
        kinds: ElementsKindSet,
    },
    // ---- elements that are not there (build/elem.rs) ----
    /// The input, below a [`Op::CheckArray`]: an extensible array that is no prototype, in a realm where no
    /// prototype has an index key. So a store of an element that is not there runs no JS.
    CheckGrows,
    /// `array[index] = value`, inputs `array, index, value`: also into a hole and at the length. What needs
    /// another kind or another elements cell goes through `step1` in a cold block. It leaves for an index
    /// that is negative or 2^30 and more.
    GrowElement {
        /// The forms of the elements cell.
        stores: Stores,
    },
    /// Slot `index` of the context `depth` steps out from the input. Leaves when a cell on the way
    /// is no context or has no such slot. The slot may hold the hole.
    LoadContextSlot {
        /// The steps outward.
        depth: u32,
        /// The slot.
        index: u32,
    },
    /// The same slot = input 1. `barrier`: the value can be a cell, and the slow arm runs the instruction in T0.
    StoreContextSlot {
        /// The steps outward.
        depth: u32,
        /// The slot.
        index: u32,
        /// The value can be a cell.
        barrier: bool,
    },
    /// The `length` of a string.
    StringLength,
    /// The code unit of a string at an int32 index: `[text, index]`, `text` below its [`Op::CheckString`]. It leaves
    /// for an index outside of the string. The cold part is a call of the VM, which makes a rope flat.
    CodeUnit,
    /// The property of an object by its shape: one compare for each shape of the cases, in their order.
    /// Leaves when no case has the shape, and when the validity cell of the case is not valid.
    LoadCases(CaseList),
    /// `object.field = value`, inputs `object, value`, for an object below its check. With `barrier` the
    /// value may be a cell: a store that needs the barrier of the collector goes through `step1` in a
    /// cold block. Without it the value is no cell, and the node has no state.
    StoreField {
        /// The field.
        at: FieldAt,
        /// True if the value may be a cell.
        barrier: bool,
    },
    /// The same by the shape of the object, as [`Op::LoadCases`]. Each case is a field of the object.
    StoreCases {
        /// The cases.
        cases: CaseList,
        /// True if the value may be a cell.
        barrier: bool,
    },
    /// A new field, inputs `object, value`: the object has the shape `from`; it gets the field and the
    /// shape `to`. Each of the two sets has one shape. A store that needs the barrier, or room in the SLOTS
    /// cell, goes through `step1` in a cold block. After it the block compares the shape with `to`: if T0
    /// gave another one, T0 goes on at the next instruction.
    AddField {
        /// The shape before.
        from: IdSet,
        /// The shape after.
        to: IdSet,
        /// The field.
        at: FieldAt,
        /// The next instruction.
        next: u32,
    },
    /// A new ordinary object with one shape and `undefined` in each field. The fields get their values by an
    /// [`Op::StoreField`] each, with no barrier: a new cell needs none before the next safepoint. It is no
    /// effect: nothing has the object yet. But two of them are two objects.
    NewObject {
        /// The shape.
        shape: IdSet,
        /// The fields inside the object.
        capacity: u16,
        /// The bytes of its cell.
        size: u16,
    },
    /// The first value of a field of an [`Op::NewObject`], inputs `object, value`. It comes before the next
    /// safepoint, so it needs no barrier. Nothing has read the field and nothing else has the object: it is no
    /// effect, and it goes away with its object.
    InitField {
        /// The field.
        at: FieldAt,
    },
    // typed arrays (build/view.rs)
    /// The length of a typed array below its [`Op::CheckView`].
    ViewLength,
    /// The address of element 0 of a typed array below its [`Op::CheckView`]. With no bytes it is no address, and
    /// then the length is 0. Never in a frame state: only the view ops take it. The bytes live as long as a state
    /// of T0 can read them (rule W6 of `build/view.rs`).
    ViewData,
    /// The element of the inputs `data, index`. The index is a [`Op::CheckIndex`] by the length of the same
    /// view, or it is `inside`.
    LoadView {
        /// The type.
        ty: ViewType,
        /// The index is below the length and not negative, so there is no test of it (rule V13 of `verify`).
        inside: bool,
    },
    /// The element of the inputs `data, index, value` gets the value: the low bits of an int32, or a double.
    StoreView {
        /// The type.
        ty: ViewType,
        /// As [`Op::LoadView`].
        inside: bool,
    },
    /// Preheader bound guard on `limit, length`: leaves if signed `limit > length`.
    CheckBound,
    /// Preheader slice guard on `base, limit, length`: if `limit > 0`, leaves unless `0 <= base` and
    /// `base + limit <= length`.
    CheckSlice,
    /// Preheader row pointer `data + (base << ty.shift())` for a typed array slice.
    ViewSlice {
        /// The element type.
        ty: ViewType,
    },
    /// Preheader 64-bit unsigned reciprocal `ceil(2^62 / u)` for a proven positive int32 `u >= 1`.
    DivMagic,
    /// Exact remainder `j % u` for proven `j >= 0`, `u >= 1`, using `m = DivMagic(u)`.
    ModMagic,
    /// Unchecked store of a `Float64` into a proven in-bounds `PackedDouble` elements cell (`arr, idx, val, cell`).
    /// Never leaves and never calls out (handles NaN canonicalization inline).
    StorePackedDouble,
    /// Strip-mined loop chunk end `i + min(limit - i, max(budget, 1), 4096)` on `i, limit, budget`.
    ChunkEnd,
    /// Remaining budget after a chunk: `budget - (end - i)` on `i, end, budget`.
    ChunkBudget,
    /// Strip-mined loop poll at chunk exit on `budget`: polls if `budget <= 0` without decrementing.
    ChunkPoll {
        /// The feedback slot of the loop.
        slot: u32,
    },
    /// Base budget `budget + i` for early exits of a strip-mined loop (`i, budget`).
    ChunkBase,
    /// Stores exact remaining budget `base - i` to `Cx.budget` on an early exit (`base, i`).
    ChunkStore,

    // ---- safepoints ----
    /// The instruction in T0. The input is the accumulator, if it is live into the instruction (with
    /// no input the table call gets `undefined`). The result is the accumulator at the next
    /// instruction.
    Step {
        /// The table entry.
        entry: StepEntry,
        /// The registers that the instruction writes.
        writes: RegRange,
    },
    /// A jump instruction in T0, with the input of a [`Op::Step`]. Successor 0 is the next
    /// instruction, successor 1 the jump target. The accumulator does not change.
    StepBranch {
        /// The table entry.
        entry: StepEntry,
    },
    /// A call or a construct instruction. The callee, the receiver and the arguments are in their slots; the
    /// input of a construct is new.target. Nested, but for the ones of [`Graph::sites`](super::Graph::sites).
    CallAny,
    /// The budget of a back edge: takes 1; at 0 the poll of the loop runs in a cold block.
    Poll {
        /// The feedback slot of the `JumpLoop`.
        slot: u32,
    },
    /// The budget of the isolate, as a word (`pass/poll.rs`).
    BudgetLoad,
    /// The poll of a loop that has the budget in a register: the input less 1, or the budget after the poll.
    BudgetPoll {
        /// The feedback slot of the `JumpLoop`.
        slot: u32,
    },
    /// The budget of the isolate gets the input.
    BudgetStore,

    // ---- control ----
    /// To the only successor.
    Jump,
    /// On a boolean: successor 0 for true, successor 1 for false.
    Branch,
    /// Return the Value.
    Return,
    /// T0 goes on at the instruction of the node, in this frame. The input is the accumulator, if it
    /// is live there.
    LeaveT0,
    /// A guard that always fails: no path goes on here. It ends a block of a body at a `throw` (rule T11 of
    /// `build/leaf.rs`).
    Exit,
}

/// What an op takes as one input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Takes {
    /// This form.
    Is(Repr),
    /// A Value, an int32 or a double.
    Number,
    /// The form of the node itself (a phi).
    Same,
}

impl Op {
    /// The fewest and the most inputs. A phi has one for each predecessor.
    pub const fn arity(&self) -> (usize, usize) {
        match self {
            Op::Param(_)
            | Op::Const(_)
            | Op::ConstInt32(_)
            | Op::ConstFloat64(_)
            | Op::UnitConst(_)
            | Op::SlotLoad(_)
            | Op::FrameWord(_)
            | Op::Realm(_)
            | Op::ContextOf(_)
            | Op::IterResult
            | Op::CheckValid { .. }
            | Op::Poll { .. }
            | Op::NewObject { .. }
            | Op::CheckKnown(_)
            | Op::BudgetLoad
            | Op::Jump
            | Op::Exit => (0, 0),
            Op::CallAny => (0, 1),
            Op::Phi => (0, usize::MAX),
            Op::Float64Call(f) => (if f.two() { 2 } else { 1 }, if f.two() { 2 } else { 1 }),
            Op::CheckInt32
            | Op::CheckNumber
            | Op::CheckBool
            | Op::CheckNotHole
            | Op::TruncateInt32
            | Op::TruncateFloat64
            | Op::CheckShape { .. }
            | Op::CheckArray { .. }
            | Op::CheckShapes(_)
            | Op::CheckString
            | Op::CheckObject
            | Op::CheckTag(_)
            | Op::CheckIs(_)
            | Op::CheckTarget(_)
            | Op::CheckIter
            | Op::CheckPrototype { .. }
            | Op::Float64ToInt32
            | Op::Clz32
            | Op::Float64Neg
            | Op::Int32ToFloat64
            | Op::Float64Fn(_)
            | Op::IsTrue
            | Op::IsFalse
            | Op::IsNullish
            | Op::Is(_)
            | Op::IsTarget(_)
            | Op::FunctionContext
            | Op::ConstOf(_)
            | Op::Truthy
            | Op::BoolNot
            | Op::Float64ToBool
            | Op::BoxInt32
            | Op::BoxFloat64
            | Op::BoxBool
            | Op::LoadField { .. }
            | Op::LoadSlotsField { .. }
            | Op::ArrayLength
            | Op::Elements { .. }
            | Op::LoadContextSlot { .. }
            | Op::StringLength
            | Op::LoadCases(_)
            | Op::CheckView(_)
            | Op::CheckGrows
            | Op::CheckUint32
            | Op::CheckGetter { .. }
            | Op::Uint32ToFloat64
            | Op::ClampToUint8
            | Op::ViewLength
            | Op::ViewData
            | Op::DivMagic
            | Op::BudgetPoll { .. }
            | Op::ChunkPoll { .. }
            | Op::BudgetStore
            | Op::Branch
            | Op::Return => (1, 1),
            Op::Int32(_)
            | Op::Float64(_)
            | Op::CompareInt32(_)
            | Op::CompareFloat64(_)
            | Op::RefEqual
            | Op::StoreField { .. }
            | Op::InitField { .. }
            | Op::StoreCases { .. }
            | Op::StoreContextSlot { .. }
            | Op::CodeUnit
            | Op::AddField { .. }
            | Op::CheckIndex
            | Op::CheckBound
            | Op::ViewSlice { .. }
            | Op::LoadView { .. }
            | Op::ChunkBase
            | Op::ChunkStore => (2, 2),
            Op::StoreView { .. }
            | Op::GrowElement { .. }
            | Op::CheckSlice
            | Op::ModMagic
            | Op::ChunkEnd
            | Op::ChunkBudget => (3, 3),
            Op::StorePackedDouble => (4, 4),
            Op::LoadElement { .. } => (2, 3),
            Op::StoreElement { .. } => (3, 4),
            Op::Step { .. } | Op::StepBranch { .. } | Op::LeaveT0 => (0, 1),
        }
    }

    /// The form of input `i`.
    pub const fn takes(&self, i: usize) -> Takes {
        match self {
            Op::Phi => Takes::Same,
            Op::TruncateFloat64
            | Op::Float64ToInt32
            | Op::Float64(_)
            | Op::Float64Neg
            | Op::Float64Fn(_)
            | Op::Float64Call(_)
            | Op::CompareFloat64(_)
            | Op::Float64ToBool
            | Op::ClampToUint8
            | Op::BoxFloat64 => Takes::Is(Repr::Float64),
            Op::Int32(_)
            | Op::Clz32
            | Op::Int32ToFloat64
            | Op::CompareInt32(_)
            | Op::CheckIndex
            | Op::CheckBound
            | Op::CheckSlice
            | Op::DivMagic
            | Op::CheckUint32
            | Op::Uint32ToFloat64
            | Op::BoxInt32 => Takes::Is(Repr::Int32),
            Op::ViewSlice { .. } if i == 1 => Takes::Is(Repr::Int32),
            Op::ModMagic if i < 2 => Takes::Is(Repr::Int32),
            Op::ChunkEnd | Op::ChunkBudget if i < 2 => Takes::Is(Repr::Int32),
            Op::ChunkBase if i == 0 => Takes::Is(Repr::Int32),
            Op::ChunkStore if i == 1 => Takes::Is(Repr::Int32),
            Op::StorePackedDouble if i == 1 => Takes::Is(Repr::Int32),
            Op::StorePackedDouble if i == 2 => Takes::Is(Repr::Float64),
            Op::LoadView { .. } | Op::StoreView { .. } if i == 1 => Takes::Is(Repr::Int32),
            Op::StoreView { ty, .. } if i == 2 => Takes::Is(ty.repr()),
            Op::BoolNot | Op::BoxBool | Op::Branch => Takes::Is(Repr::Bool),
            Op::LoadElement { .. } | Op::CodeUnit if i == 1 => Takes::Is(Repr::Int32),
            Op::StoreElement { .. } | Op::GrowElement { .. } if i == 1 => Takes::Is(Repr::Int32),
            Op::StoreElement { .. } | Op::GrowElement { .. } if i == 2 => Takes::Number,
            Op::StoreField { .. }
            | Op::InitField { .. }
            | Op::StoreCases { .. }
            | Op::StoreContextSlot { .. }
            | Op::AddField { .. }
                if i == 1 =>
            {
                Takes::Number
            }
            _ => Takes::Is(Repr::Tagged),
        }
    }

    /// True if a node of this op may have the form `r`.
    pub const fn gives(&self, r: Repr) -> bool {
        match self {
            Op::Phi => r.is_js(),
            Op::LoadElement { .. } => matches!(r, Repr::Tagged | Repr::Float64 | Repr::Int32),
            _ => self.repr() as u8 == r as u8,
        }
    }

    /// The form of the result. A phi and an element load may have another one ([`Op::gives`]).
    pub const fn repr(&self) -> Repr {
        match self {
            Op::Param(_)
            | Op::Const(_)
            | Op::UnitConst(_)
            | Op::Phi
            | Op::SlotLoad(_)
            | Op::FrameWord(_)
            | Op::Realm(_)
            | Op::ContextOf(_)
            | Op::FunctionContext
            | Op::ConstOf(_)
            | Op::CheckNotHole
            | Op::CheckShape { .. }
            | Op::CheckArray { .. }
            | Op::CheckShapes(_)
            | Op::CheckValid { .. }
            | Op::CheckString
            | Op::CheckObject
            | Op::CheckTag(_)
            | Op::CheckIs(_)
            | Op::CheckTarget(_)
            | Op::CheckIter
            | Op::IterResult
            | Op::LoadCases(_)
            | Op::BoxInt32
            | Op::BoxFloat64
            | Op::BoxBool
            | Op::LoadField { .. }
            | Op::LoadSlotsField { .. }
            | Op::Elements { .. }
            | Op::LoadElement { .. }
            | Op::LoadContextSlot { .. }
            | Op::NewObject { .. }
            | Op::CheckView(_)
            | Op::CheckGrows
            | Op::CheckGetter { .. }
            | Op::ViewData
            | Op::ViewSlice { .. }
            | Op::DivMagic
            | Op::BudgetLoad
            | Op::BudgetPoll { .. }
            | Op::ChunkBudget
            | Op::ChunkPoll { .. }
            | Op::ChunkBase
            | Op::Step { .. }
            | Op::CallAny => Repr::Tagged,
            Op::LoadView { ty, .. } => ty.repr(),
            Op::ConstInt32(_)
            | Op::CheckInt32
            | Op::TruncateInt32
            | Op::TruncateFloat64
            | Op::Float64ToInt32
            | Op::Int32(_)
            | Op::Clz32
            | Op::CheckIndex
            | Op::CheckUint32
            | Op::ClampToUint8
            | Op::ViewLength
            | Op::ArrayLength
            | Op::StringLength
            | Op::CodeUnit
            | Op::ModMagic
            | Op::ChunkEnd => Repr::Int32,
            Op::ConstFloat64(_)
            | Op::CheckNumber
            | Op::Float64(_)
            | Op::Float64Neg
            | Op::Float64Fn(_)
            | Op::Float64Call(_)
            | Op::Uint32ToFloat64
            | Op::Int32ToFloat64 => Repr::Float64,
            Op::CheckBool
            | Op::CompareInt32(_)
            | Op::CompareFloat64(_)
            | Op::IsTrue
            | Op::IsFalse
            | Op::IsNullish
            | Op::Is(_)
            | Op::IsTarget(_)
            | Op::Truthy
            | Op::RefEqual
            | Op::BoolNot
            | Op::Float64ToBool => Repr::Bool,
            Op::StoreElement { .. }
            | Op::StoreField { .. }
            | Op::InitField { .. }
            | Op::CheckKnown(_)
            | Op::CheckPrototype { .. }
            | Op::StoreCases { .. }
            | Op::StoreContextSlot { .. }
            | Op::AddField { .. }
            | Op::GrowElement { .. }
            | Op::StoreView { .. }
            | Op::CheckBound
            | Op::CheckSlice
            | Op::StorePackedDouble
            | Op::ChunkStore
            | Op::StepBranch { .. }
            | Op::Poll { .. }
            | Op::BudgetStore
            | Op::Jump
            | Op::Branch
            | Op::Return
            | Op::LeaveT0
            | Op::Exit => Repr::None,
        }
    }

    /// The narrowest type that the op itself proves, from the types of its inputs. `repr` is the
    /// form of the node.
    pub fn ty(&self, values: &ValueBits, repr: Repr, ins: &[Ty]) -> Ty {
        let first = ins.first().copied().unwrap_or(Ty::NONE);
        match self {
            Op::Param(_) => Ty::ANY,
            Op::Const(v) => values.type_of(*v),
            Op::UnitConst(_) | Op::ConstOf(_) => Ty::STRING.union(Ty::OTHER),
            Op::Phi => ins.iter().fold(Ty::NONE, |a, &b| a.union(b)),
            Op::SlotLoad(_)
            | Op::LoadField { .. }
            | Op::LoadSlotsField { .. }
            | Op::LoadContextSlot { .. }
            | Op::LoadCases(_)
            | Op::Step { .. } => Ty::TOP,
            Op::FrameWord(FrameWord::Callee) => Ty::FUNCTION,
            Op::FrameWord(FrameWord::NewTarget) => Ty::RECEIVER.union(Ty::UNDEFINED),
            Op::FrameWord(FrameWord::Context) | Op::ContextOf(_) | Op::FunctionContext => Ty::OTHER,
            Op::Realm(_) => Ty::RECEIVER,
            Op::ConstInt32(_)
            | Op::CheckInt32
            | Op::TruncateInt32
            | Op::TruncateFloat64
            | Op::Float64ToInt32
            | Op::Int32(_)
            | Op::Clz32
            | Op::BoxInt32
            | Op::CheckIndex
            | Op::CheckUint32
            | Op::ClampToUint8
            | Op::ViewLength
            | Op::ArrayLength
            | Op::StringLength
            | Op::CodeUnit => Ty::INT32,
            Op::LoadView { ty, .. } => match ty.repr() {
                Repr::Int32 => Ty::INT32,
                _ => Ty::NUMBER,
            },
            Op::ConstFloat64(_)
            | Op::CheckNumber
            | Op::Float64(_)
            | Op::Float64Neg
            | Op::Float64Fn(_)
            | Op::Float64Call(_)
            | Op::Int32ToFloat64
            | Op::Uint32ToFloat64
            | Op::BoxFloat64 => Ty::NUMBER,
            Op::CheckBool
            | Op::CompareInt32(_)
            | Op::CompareFloat64(_)
            | Op::IsTrue
            | Op::IsFalse
            | Op::IsNullish
            | Op::Is(_)
            | Op::IsTarget(_)
            | Op::Truthy
            | Op::RefEqual
            | Op::BoolNot
            | Op::Float64ToBool
            | Op::BoxBool => Ty::BOOL,
            Op::CheckNotHole => first.intersect(Ty::ANY),
            Op::CheckShape { .. } | Op::CheckShapes(_) => first.intersect(Ty::RECEIVER),
            Op::CheckValid { cell, holder } => {
                if cell == holder {
                    Ty::OTHER
                } else {
                    Ty::RECEIVER
                }
            }
            Op::CheckString => first.intersect(Ty::STRING),
            Op::CheckObject | Op::CheckIter => first.intersect(Ty::RECEIVER),
            Op::IterResult => Ty::RECEIVER,
            Op::CheckTag(true) => first.intersect(Ty::NUMBER),
            Op::CheckTag(false) => first.without(Ty::NUMBER),
            Op::CheckIs(_) => first.intersect(Ty::CELL),
            Op::CheckTarget(_) => first.intersect(Ty::FUNCTION),
            Op::CheckArray { .. } | Op::CheckGrows => first.intersect(Ty::ARRAY),
            Op::CheckView(_) => first.intersect(Ty::OBJECT),
            Op::CheckGetter { .. } => first.intersect(Ty::RECEIVER),
            Op::Elements { .. }
            | Op::ViewData
            | Op::ViewSlice { .. }
            | Op::DivMagic
            | Op::BudgetLoad
            | Op::BudgetPoll { .. }
            | Op::ChunkBudget
            | Op::ChunkPoll { .. }
            | Op::ChunkBase => Ty::OTHER,
            Op::ModMagic | Op::ChunkEnd => Ty::INT32,
            Op::LoadElement { stores, .. } => {
                if repr as u8 == Repr::Int32 as u8 {
                    Ty::INT32
                } else if repr as u8 == Repr::Float64 as u8 || *stores == Stores::Doubles {
                    Ty::NUMBER
                } else {
                    Ty::ANY
                }
            }
            Op::NewObject { .. } => Ty::OBJECT,
            Op::CallAny => Ty::ANY,
            Op::StoreElement { .. }
            | Op::StoreField { .. }
            | Op::InitField { .. }
            | Op::CheckKnown(_)
            | Op::CheckPrototype { .. }
            | Op::StoreCases { .. }
            | Op::StoreContextSlot { .. }
            | Op::AddField { .. }
            | Op::GrowElement { .. }
            | Op::StoreView { .. }
            | Op::CheckBound
            | Op::CheckSlice
            | Op::StorePackedDouble
            | Op::ChunkStore
            | Op::StepBranch { .. }
            | Op::Poll { .. }
            | Op::BudgetStore
            | Op::Jump
            | Op::Branch
            | Op::Return
            | Op::LeaveT0
            | Op::Exit => Ty::NONE,
        }
    }

    /// True if the result has its type for any input: no fact and no guard is needed (H30).
    pub const fn proven(&self) -> bool {
        match self {
            Op::Const(_)
            | Op::ConstInt32(_)
            | Op::ConstFloat64(_)
            | Op::UnitConst(_)
            | Op::FrameWord(_)
            | Op::Realm(_)
            | Op::ContextOf(_)
            | Op::FunctionContext
            | Op::ConstOf(_)
            | Op::NewObject { .. }
            | Op::StringLength
            | Op::TruncateInt32
            | Op::TruncateFloat64
            | Op::Clz32
            | Op::Float64(_)
            | Op::Float64Neg
            | Op::Float64Fn(_)
            | Op::Float64Call(_)
            | Op::Int32ToFloat64
            | Op::Uint32ToFloat64
            | Op::ClampToUint8
            | Op::CompareInt32(_)
            | Op::CompareFloat64(_)
            | Op::IsTrue
            | Op::IsFalse
            | Op::IsNullish
            | Op::Is(_)
            | Op::IsTarget(_)
            | Op::Truthy
            | Op::RefEqual
            | Op::BoolNot
            | Op::Float64ToBool => true,
            Op::Int32(o) => o.proven(),
            _ => false,
        }
    }

    /// True for an op that is no safepoint and calls a function in the machine code. The values that live over it
    /// leave their registers, as at a [`Safepoint::Cold`].
    pub const fn calls_out(&self) -> bool {
        matches!(self, Op::Float64Call(_))
    }

    /// True if the node can leave to T0 through an exit stub. Such a node has a
    /// [`crate::ir::Guard`] and a frame state.
    pub const fn is_guard(&self) -> bool {
        match self {
            Op::CheckInt32
            | Op::CheckNumber
            | Op::CheckBool
            | Op::CheckNotHole
            | Op::TruncateInt32
            | Op::TruncateFloat64
            | Op::CheckShape { .. }
            | Op::CheckArray { .. }
            | Op::CheckShapes(_)
            | Op::CheckValid { .. }
            | Op::CheckString
            | Op::CheckObject
            | Op::CheckTag(_)
            | Op::CheckIs(_)
            | Op::CheckTarget(_)
            | Op::CheckIter
            | Op::CheckKnown(_)
            | Op::CheckPrototype { .. }
            | Op::Float64ToInt32
            | Op::LoadElement { .. }
            | Op::StoreElement { .. }
            | Op::LoadContextSlot { .. }
            | Op::LoadCases(_)
            | Op::StoreCases { .. }
            | Op::StoreContextSlot { .. }
            | Op::CodeUnit
            | Op::CheckView(_)
            | Op::CheckIndex
            | Op::CheckBound
            | Op::CheckSlice
            | Op::CheckUint32
            | Op::CheckGetter { .. }
            | Op::CheckGrows
            | Op::GrowElement { .. }
            | Op::Elements { .. }
            | Op::Exit => true,
            Op::Int32(o) => !o.proven(),
            _ => false,
        }
    }

    /// What the node does to the registers. A safepoint has a frame state.
    pub const fn safepoint(&self) -> Safepoint {
        match self {
            Op::Step { .. } | Op::StepBranch { .. } | Op::CallAny | Op::LeaveT0 => Safepoint::Hot,
            Op::Poll { .. }
            | Op::BudgetPoll { .. }
            | Op::ChunkPoll { .. }
            | Op::StoreElement { .. }
            | Op::GrowElement { .. }
            | Op::StoreField { barrier: true, .. }
            | Op::StoreCases { barrier: true, .. }
            | Op::StoreContextSlot { barrier: true, .. }
            | Op::AddField { .. }
            | Op::CodeUnit
            | Op::NewObject { .. } => Safepoint::Cold,
            _ => Safepoint::None,
        }
    }

    /// True for a call of a JS function. Only values with a home live across it.
    pub const fn is_js_call(&self) -> bool {
        matches!(self, Op::CallAny)
    }

    /// True for the last node of a block.
    pub const fn is_terminator(&self) -> bool {
        self.successors().is_some()
    }

    /// The number of successors of a terminator; `None` for any other op.
    pub const fn successors(&self) -> Option<usize> {
        match self {
            Op::Return | Op::LeaveT0 | Op::Exit => Some(0),
            Op::Jump => Some(1),
            Op::Branch | Op::StepBranch { .. } => Some(2),
            _ => None,
        }
    }

    /// The memory that the result depends on.
    pub const fn reads(&self) -> Mem {
        match self {
            Op::SlotLoad(_) => Mem::FRAME,
            Op::FrameWord(FrameWord::Context) => Mem::CONTEXT,
            Op::CheckShape { .. } | Op::CheckShapes(_) => Mem::SHAPE,
            Op::CheckValid { .. } | Op::CheckKnown(_) => Mem::CHAIN,
            Op::CheckArray { .. } => Mem::KIND,
            Op::CheckGrows => Mem::KIND.union(Mem::CHAIN),
            Op::LoadField { .. } | Op::LoadSlotsField { .. } => Mem::FIELD,
            Op::CheckPrototype { .. } => Mem::FIELD.union(Mem::SHAPE),
            Op::ArrayLength => Mem::LENGTH,
            Op::Elements { .. } => Mem::STORE.union(Mem::LENGTH),
            Op::LoadElement { .. } | Op::StoreElement { .. } | Op::GrowElement { .. } => {
                Mem::STORE.union(Mem::LENGTH).union(Mem::ELEMENT)
            }
            Op::LoadContextSlot { .. } => Mem::CONTEXT,
            Op::LoadCases(_) => Mem::SHAPE.union(Mem::FIELD).union(Mem::CHAIN),
            Op::StoreCases { .. } => Mem::SHAPE,
            Op::CheckGetter { .. } => Mem::SHAPE.union(Mem::CHAIN),
            Op::ViewLength | Op::ViewData | Op::ViewSlice { .. } => Mem::VIEW,
            Op::LoadView { .. } => Mem::BYTES,
            Op::Step { .. } | Op::StepBranch { .. } | Op::CallAny | Op::LeaveT0 => Mem::ALL,
            _ => Mem::NONE,
        }
    }

    /// The memory that the node changes. A store into an element that is there changes the elements;
    /// its cold arm can change the kind, the cell and so the shape of the array, and an array can be a
    /// prototype. A store into a field changes that field only. An added field also changes the shape of
    /// its object, which is no prototype: such an object has a shape of its own that no row names.
    ///
    /// [`Graph::keeps`](super::Graph::keeps) says more: which fields and which shapes.
    pub const fn writes(&self) -> Mem {
        match self {
            Op::StoreElement { .. } => Mem::ELEMENT
                .union(Mem::KIND)
                .union(Mem::STORE)
                .union(Mem::SHAPE)
                .union(Mem::CHAIN),
            Op::GrowElement { .. } => Mem::ELEMENT
                .union(Mem::KIND)
                .union(Mem::STORE)
                .union(Mem::SHAPE)
                .union(Mem::CHAIN)
                .union(Mem::LENGTH),
            Op::StoreField { .. } | Op::StoreCases { .. } => Mem::FIELD,
            Op::StoreContextSlot { .. } => Mem::CONTEXT,
            Op::AddField { .. } => Mem::FIELD.union(Mem::SHAPE),
            Op::StoreView { .. } => Mem::BYTES,
            Op::StorePackedDouble => Mem::ELEMENT,
            Op::Step { .. } | Op::StepBranch { .. } | Op::CallAny | Op::LeaveT0 => Mem::ALL,
            _ => Mem::NONE,
        }
    }

    /// True if T0 must not run the instruction again after this node: it changed something that JS
    /// can see.
    pub const fn is_effect(&self) -> bool {
        !self.writes().disjoint(Mem::ALL)
    }

    /// True if a node with no use can go. A guard stays: the generic form that it stands for can
    /// throw or run JS.
    pub const fn removable(&self) -> bool {
        !self.is_guard()
            && !self.is_effect()
            && !self.is_terminator()
            && !matches!(
                self,
                Op::Poll { .. }
                    | Op::BudgetPoll { .. }
                    | Op::BudgetStore
                    | Op::ChunkPoll { .. }
                    | Op::ChunkStore
            )
    }

    /// True if the value of the node is an input that a check passed on: the JS value of the two is
    /// the same.
    pub const fn same_js_value(&self) -> bool {
        matches!(
            self,
            Op::CheckInt32
                | Op::CheckNumber
                | Op::CheckBool
                | Op::CheckNotHole
                | Op::CheckShape { .. }
                | Op::CheckArray { .. }
                | Op::CheckGrows
                | Op::CheckShapes(_)
                | Op::CheckString
                | Op::CheckObject
                | Op::CheckTag(_)
                | Op::CheckIs(_)
                | Op::CheckTarget(_)
                | Op::CheckIter
                | Op::CheckView(_)
                | Op::CheckIndex
                | Op::CheckGetter { .. }
                | Op::Float64ToInt32
                | Op::Int32ToFloat64
                | Op::BoxInt32
                | Op::BoxFloat64
                | Op::BoxBool
        )
    }

    /// The check gives its input as it is, and the code moves it after the last exit: the result may be in the
    /// register of the input, also if a state names that.
    pub const fn in_place(&self) -> bool {
        matches!(
            self,
            Op::CheckInt32
                | Op::CheckNotHole
                | Op::CheckShape { .. }
                | Op::CheckArray { .. }
                | Op::CheckGrows
                | Op::CheckShapes(_)
                | Op::CheckString
                | Op::CheckObject
                | Op::CheckTag(_)
                | Op::CheckIs(_)
                | Op::CheckView(_)
                | Op::CheckIndex
        )
    }

    /// The name in a printed graph, with no parameter.
    pub const fn name(&self) -> &'static str {
        match self {
            Op::Param(_) => "Param",
            Op::Const(_) => "Const",
            Op::ConstInt32(_) => "ConstInt32",
            Op::ConstFloat64(_) => "ConstFloat64",
            Op::UnitConst(_) => "UnitConst",
            Op::Phi => "Phi",
            Op::SlotLoad(_) => "SlotLoad",
            Op::FrameWord(_) => "FrameWord",
            Op::Realm(_) => "Realm",
            Op::ContextOf(_) => "ContextOf",
            Op::FunctionContext => "FunctionContext",
            Op::ConstOf(_) => "ConstOf",
            Op::CheckTarget(_) => "CheckTarget",
            Op::CheckIter => "CheckIter",
            Op::IterResult => "IterResult",
            Op::IsTarget(_) => "IsTarget",
            Op::CheckInt32 => "CheckInt32",
            Op::CheckNumber => "CheckNumber",
            Op::CheckBool => "CheckBool",
            Op::CheckNotHole => "CheckNotHole",
            Op::TruncateInt32 => "TruncateInt32",
            Op::TruncateFloat64 => "TruncateFloat64",
            Op::CheckShape { .. } => "CheckShape",
            Op::CheckArray { .. } => "CheckArray",
            Op::CheckShapes(_) => "CheckShapes",
            Op::CheckValid { .. } => "CheckValid",
            Op::CheckString => "CheckString",
            Op::CheckObject => "CheckObject",
            Op::CheckTag(true) => "CheckIsNumber",
            Op::CheckTag(false) => "CheckNoNumber",
            Op::CheckIs(_) => "CheckIs",
            Op::Float64ToInt32 => "Float64ToInt32",
            Op::CheckView(_) => "CheckView",
            Op::CheckIndex => "CheckIndex",
            Op::CheckUint32 => "CheckUint32",
            Op::CheckGetter { .. } => "CheckGetter",
            Op::Uint32ToFloat64 => "Uint32ToFloat64",
            Op::ClampToUint8 => "ClampToUint8",
            Op::ViewLength => "ViewLength",
            Op::ViewData => "ViewData",
            Op::ViewSlice { .. } => "ViewSlice",
            Op::CheckBound => "CheckBound",
            Op::CheckSlice => "CheckSlice",
            Op::DivMagic => "DivMagic",
            Op::ModMagic => "ModMagic",
            Op::StorePackedDouble => "StorePackedDouble",
            Op::ChunkEnd => "ChunkEnd",
            Op::ChunkBudget => "ChunkBudget",
            Op::ChunkPoll { .. } => "ChunkPoll",
            Op::ChunkBase => "ChunkBase",
            Op::ChunkStore => "ChunkStore",
            Op::LoadView { .. } => "LoadView",
            Op::StoreView { .. } => "StoreView",
            Op::Int32(_) => "Int32",
            Op::Clz32 => "Clz32",
            Op::Float64(_) => "Float64",
            Op::Float64Fn(_) => "Float64",
            Op::Float64Call(_) => "Call",
            Op::Float64Neg => "Float64Neg",
            Op::Int32ToFloat64 => "Int32ToFloat64",
            Op::CompareInt32(_) => "CompareInt32",
            Op::CompareFloat64(_) => "CompareFloat64",
            Op::IsTrue => "IsTrue",
            Op::IsFalse => "IsFalse",
            Op::IsNullish => "IsNullish",
            Op::Is(_) => "Is",
            Op::Truthy => "Truthy",
            Op::RefEqual => "RefEqual",
            Op::BoolNot => "BoolNot",
            Op::Float64ToBool => "Float64ToBool",
            Op::BoxInt32 => "BoxInt32",
            Op::BoxFloat64 => "BoxFloat64",
            Op::BoxBool => "BoxBool",
            Op::LoadField { .. } => "LoadField",
            Op::LoadSlotsField { .. } => "LoadSlotsField",
            Op::ArrayLength => "ArrayLength",
            Op::Elements { .. } => "Elements",
            Op::LoadElement { .. } => "LoadElement",
            Op::StoreElement { .. } => "StoreElement",
            Op::CheckGrows => "CheckGrows",
            Op::GrowElement { .. } => "GrowElement",
            Op::LoadContextSlot { .. } => "LoadContextSlot",
            Op::StoreContextSlot { .. } => "StoreContextSlot",
            Op::StringLength => "StringLength",
            Op::CodeUnit => "CodeUnit",
            Op::LoadCases(_) => "LoadCases",
            Op::StoreField { .. } => "StoreField",
            Op::StoreCases { .. } => "StoreCases",
            Op::AddField { .. } => "AddField",
            Op::NewObject { .. } => "NewObject",
            Op::InitField { .. } => "InitField",
            Op::CheckKnown(_) => "CheckKnown",
            Op::CheckPrototype { .. } => "CheckPrototype",
            Op::Step { .. } => "Step",
            Op::StepBranch { .. } => "StepBranch",
            Op::CallAny => "CallAny",
            Op::Poll { .. } => "Poll",
            Op::BudgetLoad => "BudgetLoad",
            Op::BudgetPoll { .. } => "BudgetPoll",
            Op::BudgetStore => "BudgetStore",
            Op::Jump => "Jump",
            Op::Branch => "Branch",
            Op::Return => "Return",
            Op::LeaveT0 => "LeaveT0",
            Op::Exit => "Exit",
        }
    }

    /// The op with its parameters, as the printed graph has it.
    pub fn text(&self, values: &ValueBits) -> OpText {
        OpText(*self, *values)
    }
}

/// The text of an op ([`Op::text`]).
#[derive(Clone, Copy, Debug)]
pub struct OpText(Op, ValueBits);

impl fmt::Display for OpText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.0.name();
        match self.0 {
            Op::Param(r) | Op::SlotLoad(r) => write!(f, "{name}({r})"),
            Op::Const(v) => write!(f, "{name}({})", self.1.text(v)),
            Op::ConstInt32(i) => write!(f, "{name}({i})"),
            Op::ConstFloat64(b) => write!(f, "{name}({:?})", f64::from_bits(b)),
            Op::UnitConst(i) | Op::ConstOf(i) => write!(f, "{name}(k{i})"),
            Op::FrameWord(w) => write!(f, "{name}({w:?})"),
            Op::Realm(c) => write!(f, "{name}({c:?})"),
            Op::CheckShapes(ids) => write!(f, "{name}({ids})"),
            Op::CheckValid { cell, holder } if cell == holder => write!(f, "{name}(h{cell})"),
            Op::CheckValid { cell, holder } => write!(f, "{name}(h{cell}, h{holder})"),
            Op::LoadCases(cases) => write!(f, "{name}({cases})"),
            Op::StoreContextSlot {
                depth,
                index,
                barrier,
            } => {
                let barrier = if barrier { ", barrier" } else { "" };
                write!(f, "{name}(^{depth}, {index}{barrier})")
            }
            Op::StoreField { at, barrier } => {
                write!(f, "{name}({at}{})", if barrier { ", barrier" } else { "" })
            }
            Op::StoreCases { cases, barrier } => {
                write!(
                    f,
                    "{name}({cases}{})",
                    if barrier { ", barrier" } else { "" }
                )
            }
            Op::AddField { from, to, at, .. } => write!(f, "{name}({from} -> {to}, {at})"),
            Op::NewObject {
                shape, capacity, ..
            } => write!(f, "{name}({shape}, {capacity})"),
            Op::InitField { at } => write!(f, "{name}({at})"),
            Op::CheckKnown(id) => write!(f, "{name}({id})"),
            Op::CheckPrototype { offset, value } => write!(f, "{name}(+{offset}, h{value})"),
            Op::CheckShape {
                cell,
                shapes,
                handler,
            } => write!(f, "{name}({cell}, {shapes}, {:#x})", handler as u32),
            Op::CheckArray { kinds, writable } => {
                write!(f, "{name}(")?;
                for (i, k) in kinds.kinds().enumerate() {
                    if i > 0 {
                        f.write_str("|")?;
                    }
                    f.write_str(k.name())?;
                }
                f.write_str(if writable { ", store)" } else { ")" })
            }
            Op::CheckView(ty) => write!(f, "{name}({})", ty.map_or("any", ViewType::name)),
            Op::CheckGetter { cell, getter } => write!(f, "{name}({cell}, {getter:#x})"),
            Op::ViewSlice { ty } => write!(f, "{name}({})", ty.name()),
            Op::LoadView { ty, inside } | Op::StoreView { ty, inside } => {
                let inside = if inside { ", inside" } else { "" };
                write!(f, "{name}({}{inside})", ty.name())
            }
            Op::Int32(o) => write!(f, "{name}{}", o.name()),
            Op::Float64(o) => write!(f, "{name}{}", o.name()),
            Op::Float64Fn(o) => write!(f, "{name}{}", o.name()),
            Op::Float64Call(o) => write!(f, "{name}{}", o.name()),
            Op::CheckIs(i) | Op::Is(i) | Op::ContextOf(i) => write!(f, "{name}(h{i})"),
            Op::CheckTarget(i) | Op::IsTarget(i) => write!(f, "{name}(f{i})"),
            Op::CompareInt32(c) | Op::CompareFloat64(c) => write!(f, "{name}{}", c.name()),
            Op::LoadField { offset } | Op::LoadSlotsField { offset } => {
                write!(f, "{name}(+{offset})")
            }
            Op::LoadElement { stores, inside, .. } | Op::StoreElement { stores, inside, .. } => {
                let inside = if inside { ", inside" } else { "" };
                write!(f, "{name}({}{inside})", stores.name())
            }
            Op::GrowElement { stores } => write!(f, "{name}({})", stores.name()),
            Op::Elements { kinds } => {
                write!(f, "{name}(")?;
                for (i, k) in kinds.kinds().enumerate() {
                    write!(f, "{}{}", if i > 0 { "|" } else { "" }, k.name())?;
                }
                f.write_str(")")
            }
            Op::LoadContextSlot { depth, index } => write!(f, "{name}(^{depth}, {index})"),
            Op::Step { entry, writes } => {
                write!(f, "{name}({}", entry.name())?;
                for r in writes.iter() {
                    write!(f, ", {r}")?;
                }
                f.write_str(")")
            }
            Op::StepBranch { entry } => write!(f, "{name}({})", entry.name()),
            Op::Poll { slot } | Op::BudgetPoll { slot } | Op::ChunkPoll { slot } => {
                write!(f, "{name}(slot {slot})")
            }
            _ => f.write_str(name),
        }
    }
}

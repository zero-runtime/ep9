//! Arithmetic: int32 and double operations from the BinaryOp bits.
//!
//! ```text
//!  a + b, bits {int32}            CheckInt32 a ; CheckInt32 b ; Int32(Add)
//!  a + b, bits {int32, number}    CheckNumber a ; CheckNumber b ; Float64(Add)
//!        or {int32, overflow}
//!  a | b, bits {int32}            CheckInt32 a ; CheckInt32 b ; Int32(Or)
//!         bits {int32, number}    TruncateInt32 a ; TruncateInt32 b ; Int32(Or)
//!  a >>> 5                        Int32(Sar) by 5 ; Int32(And) with 0x07ff_ffff
//!  a >>> 0, bits with overflow    s = Int32(Sar) a, 31 ; double(a) - double(s) * 2^32
//!  -a                             Int32(Mul) by -1, or Float64Neg
//!  a ** b, a % b of doubles       Float64Call; a ** 2 is a Float64(Mul)
//!  ~a                             Int32(Xor) by -1
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | A1 | An input that is int32 for certain needs no check; an `Int32` where a double is wanted gets `Int32ToFloat64` |
//! | A2 | `/` with int32 bits only is `Int32(Div)`; with a number bit it is `Float64(Div)`. `%` with a number bit is generic |
//! | A3 | Any other bit (string, BigInt, oddball, other) is no fact. An input whose type is no number makes the operation generic |
//! | A4 | `ToNumber` and `ToNumeric` of a number are the number: nothing if it is one for certain, else the check that the bits ask for |
//! | A5 | `Exp` is always generic |
//! | A6 | With int32 bits and an input that is a double in the graph, `+ - * /` are double operations: they are right for every number, and T0 saw int32 only because it writes 5.0 as 5 |
//! | A7 | `>>>` by a constant that is not 0 gives an int32 always: no guard. Else it has the range guard of `Int32(Shr)`; but where the site saw a number, `>>> 0` is the double, and where it saw an int32 leave int32, a shift that is not known is generic |
//! | A8 | With no fact (an exited slot, or rule A3) an operation on numbers for certain is typed if it needs no guard |

use ep9_bytecode::Opcode;
use ep9_facts::{BinaryHint, SlotFacts};

use super::{Builder, Done};
use crate::ir::{FloatCall, FloatOp, Guard, Int32Op, NodeId, Op, Repr, Ty};
use crate::request::Refusal;

/// What the bits of a site allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Only int32 (or the site never ran).
    Int32(Guard),
    /// Numbers. True: the result of two int32 inputs was no int32 (overflow, -0, a fraction).
    Number(Guard, bool),
    /// No fact: only what is known for certain.
    Known,
}

/// What an instruction computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    /// An operation that is one int32 op or one double op.
    Both(Int32Op, FloatOp),
    /// `%`.
    Mod,
    /// `**`.
    Exp,
    /// A bit operation.
    Bits(Int32Op),
}

/// Builds the instruction of `b`.
pub fn build(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    use Opcode as O;
    let insn = b.insn()?;
    let op = match insn.opcode {
        O::Add | O::AddSmi | O::Inc => Operation::Both(Int32Op::Add, FloatOp::Add),
        O::Sub | O::SubSmi | O::Dec => Operation::Both(Int32Op::Sub, FloatOp::Sub),
        O::Mul | O::MulSmi | O::Negate => Operation::Both(Int32Op::Mul, FloatOp::Mul),
        O::Div | O::DivSmi => Operation::Both(Int32Op::Div, FloatOp::Div),
        O::Mod | O::ModSmi => Operation::Mod,
        O::Exp | O::ExpSmi => Operation::Exp,
        O::BitwiseOr | O::BitwiseOrSmi => Operation::Bits(Int32Op::Or),
        O::BitwiseXor | O::BitwiseXorSmi | O::BitwiseNot => Operation::Bits(Int32Op::Xor),
        O::BitwiseAnd | O::BitwiseAndSmi => Operation::Bits(Int32Op::And),
        O::ShiftLeft | O::ShiftLeftSmi => Operation::Bits(Int32Op::Shl),
        O::ShiftRight | O::ShiftRightSmi => Operation::Bits(Int32Op::Sar),
        O::ShiftRightLogical | O::ShiftRightLogicalSmi => Operation::Bits(Int32Op::Shr),
        O::ToNumber | O::ToNumeric => return to_number(b, insn.unsigned(0)),
        _ => return Ok(Done::Generic),
    };
    let acc = b.acc()?;
    // The feedback slot, and the two inputs.
    let (slot, left, right) = match insn.opcode {
        O::Inc | O::Dec => (insn.unsigned(0), acc, b.int(1)),
        O::Negate | O::BitwiseNot => (insn.unsigned(0), acc, b.int(-1)),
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
        | O::ShiftRightLogical => (insn.unsigned(1), b.reg(insn.register(0))?, acc),
        _ => (insn.unsigned(1), acc, b.int(insn.signed(0))),
    };
    let mode = mode(b, slot);
    if never(b, left) || never(b, right) {
        return Ok(Done::Generic);
    }
    let result = match op {
        Operation::Both(int, float) => {
            let double = is_double(b, left) || is_double(b, right);
            match mode {
                Mode::Int32(guard) if !double => {
                    let (l, r) = (b.int32(left, guard)?, b.int32(right, guard)?);
                    Some(b.check(Op::Int32(int), &[l, r], guard)?)
                }
                Mode::Int32(guard) | Mode::Number(guard, _) => {
                    let l = b.number(left, guard)?;
                    if insn.opcode == O::Negate {
                        Some(b.op(Op::Float64Neg, &[l]))
                    } else {
                        let r = b.number(right, guard)?;
                        Some(b.op(Op::Float64(float), &[l, r]))
                    }
                }
                Mode::Known => match (b.known_number(left), b.known_number(right)) {
                    (Some(l), Some(_)) if insn.opcode == O::Negate => {
                        Some(b.op(Op::Float64Neg, &[l]))
                    }
                    (Some(l), Some(r)) => Some(b.op(Op::Float64(float), &[l, r])),
                    _ => None,
                },
            }
        }
        Operation::Mod => match mode {
            Mode::Int32(guard) => {
                let (l, r) = (b.int32(left, guard)?, b.int32(right, guard)?);
                Some(b.check(Op::Int32(Int32Op::Mod), &[l, r], guard)?)
            }
            mode => called(b, FloatCall::Mod, left, right, mode)?,
        },
        Operation::Exp => called(b, FloatCall::Pow, left, right, mode)?,
        Operation::Bits(int) => bits(b, int, left, right, mode)?,
    };
    let Some(v) = result else {
        return Ok(Done::Generic);
    };
    b.env.acc = Some(v);
    Ok(Done::Typed)
}

/// The function `f` of the VM on the two numbers.
fn called(
    b: &mut Builder<'_>,
    f: FloatCall,
    left: NodeId,
    right: NodeId,
    mode: Mode,
) -> Result<Option<NodeId>, Refusal> {
    let two = match mode {
        Mode::Int32(guard) | Mode::Number(guard, _) => {
            Some((b.number(left, guard)?, b.number(right, guard)?))
        }
        Mode::Known => b.known_number(left).zip(b.known_number(right)),
    };
    Ok(two.map(|(l, r)| function(b, f, l, r)))
}

/// `f` of the doubles `l` and `r`. The square of `l` is exactly what one product rounds to.
pub(super) fn function(b: &mut Builder<'_>, f: FloatCall, l: NodeId, r: NodeId) -> NodeId {
    let two = b.g.const_value(r).and_then(|v| b.g.values.as_number(v)) == Some(2.0);
    if f == FloatCall::Pow && two {
        return b.op(Op::Float64(FloatOp::Mul), &[l, l]);
    }
    b.op(Op::Float64Call(f), &[l, r])
}

/// The mode of the site `slot`.
fn mode(b: &Builder<'_>, slot: u32) -> Mode {
    let numbers = BinaryHint::INT32 | BinaryHint::INT32_OVERFLOW | BinaryHint::NUMBER;
    match b.fact(slot) {
        Some((&SlotFacts::BinaryOp(bits), guard)) if BinaryHint::INT32.contains(bits) => {
            Mode::Int32(guard)
        }
        Some((&SlotFacts::BinaryOp(bits), guard)) if numbers.contains(bits) => {
            Mode::Number(guard, bits.contains(BinaryHint::INT32_OVERFLOW))
        }
        _ => Mode::Known,
    }
}

/// True if `v` is no number for certain: a check would always leave (rule B8 of the builder).
pub(super) fn never(b: &Builder<'_>, v: NodeId) -> bool {
    b.ty(v).disjoint(Ty::NUMBER)
}

/// True if `v` is a double in the graph that is not the double of an int32 (rule A6). The element of a
/// Uint32Array is one only if the site saw it leave int32: a test of its sign gives the int32.
fn is_double(b: &mut Builder<'_>, v: NodeId) -> bool {
    let form = b.form(v);
    let node = b.g.node(form);
    node.repr == Repr::Float64 && node.op != Op::Uint32ToFloat64 && b.known_int32(form).is_none()
}

/// ToInt32 of `v` by `mode`.
fn to_int32(b: &mut Builder<'_>, v: NodeId, mode: Mode) -> Result<Option<NodeId>, Refusal> {
    match mode {
        // A check gives the int32 of the JS value itself, which later instructions can use.
        Mode::Int32(guard) if !is_double(b, v) => b.int32(v, guard).map(Some),
        Mode::Int32(guard) | Mode::Number(guard, _) => b.truncated(v, guard).map(Some),
        Mode::Known => Ok(b.known_int32(v)),
    }
}

/// A bit operation.
fn bits(
    b: &mut Builder<'_>,
    op: Int32Op,
    left: NodeId,
    right: NodeId,
    mode: Mode,
) -> Result<Option<NodeId>, Refusal> {
    let shift =
        b.g.const_value(right)
            .filter(|&v| b.g.values.is_int32(v))
            .map(|v| v as u32 & 31);
    if op == Int32Op::Shr && shift.is_none() && matches!(mode, Mode::Number(_, true) | Mode::Known)
    {
        return Ok(None);
    }
    let Some(l) = to_int32(b, left, mode)? else {
        return Ok(None);
    };
    let Some(r) = to_int32(b, right, mode)? else {
        return Ok(None);
    };
    if op != Int32Op::Shr {
        return Ok(Some(b.op(Op::Int32(op), &[l, r])));
    }
    match (shift, mode) {
        (Some(n @ 1..), _) => {
            let mask = b.int((u32::MAX >> n) as i32);
            let moved = b.op(Op::Int32(Int32Op::Sar), &[l, r]);
            Ok(Some(b.op(Op::Int32(Int32Op::And), &[moved, mask])))
        }
        (_, Mode::Int32(guard)) | (None, Mode::Number(guard, _)) => {
            Ok(Some(b.check(Op::Int32(Int32Op::Shr), &[l, r], guard)?))
        }
        // The int32 is the number, or the number less 2^32: `sign` is 0 or -1. Each step is exact, and
        // 0 - 0 is 0.
        _ => {
            let count = b.int(31);
            let sign = b.op(Op::Int32(Int32Op::Sar), &[l, count]);
            let low = b.op(Op::Int32ToFloat64, &[l]);
            let sign = b.op(Op::Int32ToFloat64, &[sign]);
            let two32 = b.op(Op::ConstFloat64(4_294_967_296f64.to_bits()), &[]);
            let high = b.op(Op::Float64(FloatOp::Mul), &[sign, two32]);
            Ok(Some(b.op(Op::Float64(FloatOp::Sub), &[low, high])))
        }
    }
}

/// `ToNumber` and `ToNumeric` (rule A4).
fn to_number(b: &mut Builder<'_>, slot: u32) -> Result<Done, Refusal> {
    let v = b.acc()?;
    if never(b, v) {
        return Ok(Done::Generic);
    }
    if !b.ty(v).is(Ty::NUMBER) {
        let checked = match mode(b, slot) {
            Mode::Int32(guard) if !is_double(b, v) => b.int32(v, guard)?,
            Mode::Int32(guard) | Mode::Number(guard, _) => b.number(v, guard)?,
            Mode::Known if b.known_number(v).is_some() => b.form(v),
            Mode::Known => return Ok(Done::Generic),
        };
        b.env.acc = Some(checked);
    }
    Ok(Done::Typed)
}

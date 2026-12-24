//! Calls and leaves.
//!
//! ```text
//!  Math.sqrt(x)       CheckIs callee {h} ; CheckNumber x ; Float64(Sqrt)          no call
//!  f(x), a leaf       CheckIs callee {h} ; the nodes of its body (leaf.rs)        no call
//!  Fallback::Call     CallAny with the state before the call ; acc = its result
//!  Fallback::Leave    LeaveT0 with the state ; the block ends
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | L1 | The operands of a call are in the state, so the sync puts them into their slots. `CallAny` has no input |
//! | L2 | Rule V5: a value that lives on after a call must be in the state. `FrameWord` and `UnitConst` values are loaded again after it: [`Memo::call`](super::memo::Memo::call) |
//! | L3 | A call is typed if the fact has one callee and the row of the slot names one of the same sort: a builtin for a function of `Math`, or the same JS function. The row then says which cell the callee must be. Another cell leaves to the call, also another closure of the same function |
//! | L4 | A function of `Math` reads no object and calls nothing, so with numbers as arguments the call is the operation. An argument that is no number leaves: T0 runs `ToNumber`. An argument that is no number for certain makes the call generic (rule B8) |
//! | L5 | The checks of the callee and of the arguments have the slot of the call. Two exits there make the call generic |

use ep9_bytecode::{Instruction, Opcode, Register};
use ep9_facts::{FunctionRef, IcState, SlotFacts};

use super::num::never;
use super::{Builder, Done, leaf};
use crate::effects::Fallback;
use crate::ir::{FloatFn, FloatOp, Guard, Int32Op, JsValue, NodeId, Op};
use crate::request::{Callee, MathFn, Refusal};

/// Builds the instruction of `b`.
pub fn build(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    let bad = Refusal::Bytecode(b.bc());
    if b.cfg.insns[b.at].fallback == Fallback::Leave {
        if b.body.is_some() {
            return Err(bad);
        }
        b.safepoint(Op::LeaveT0)?;
        b.ended = true;
        return Ok(Done::Typed);
    }
    if b.cfg.acc_is_live(b.at) {
        // No call opcode reads the accumulator.
        return Err(bad);
    }
    if let Some(v) = typed(b)? {
        b.env.acc = Some(v);
        return Ok(Done::Typed);
    }
    if b.body.is_some() {
        return Err(bad);
    }
    let n = b.safepoint(Op::CallAny)?;
    let state = b.state()?;
    let homes: Vec<JsValue> = b.g.frame(state).values().map(|v| b.g.js(v)).collect();
    let g = &b.g;
    b.memo.call(|v| match g.js(v) {
        JsValue::Const(_) => true,
        js => homes.contains(&js),
    });
    b.env.acc = Some(n);
    Ok(Done::Typed)
}

/// The operands of a call.
struct Call {
    callee: Register,
    args: Vec<Register>,
    slot: u32,
}

impl Call {
    /// `None` for an opcode that spreads an argument.
    fn of(insn: &Instruction<'_>) -> Option<Call> {
        use Opcode as O;
        // The first argument and the slot. A list has its length before the slot.
        let (first, slot) = match insn.opcode {
            O::CallUndefinedReceiver0 => (1, 1),
            O::CallUndefinedReceiver1 => (1, 2),
            O::CallUndefinedReceiver2 => (1, 3),
            O::CallProperty0 => (2, 2),
            O::CallProperty1 => (2, 3),
            O::CallProperty2 => (2, 4),
            O::CallUndefinedReceiver | O::CallProperty | O::CallAnyReceiver => {
                // The receiver is the first one of the list, but for the calls that have none.
                let skip = i32::from(insn.opcode != O::CallUndefinedReceiver);
                let (list, count) = (insn.register(1).to_operand(), insn.unsigned(2) as i32);
                let args = (skip..count).map(|i| Register::from_operand(list + i));
                return Some(Call {
                    callee: insn.register(0),
                    args: args.collect(),
                    slot: insn.unsigned(3),
                });
            }
            _ => return None,
        };
        Some(Call {
            callee: insn.register(0),
            args: (first..slot).map(|i| insn.register(i)).collect(),
            slot: insn.unsigned(slot),
        })
    }
}

/// The result of a call that is no call in the graph (rule L3).
fn typed(b: &mut Builder<'_>) -> Result<Option<NodeId>, Refusal> {
    let Some(call) = Call::of(&b.insn()?) else {
        return Ok(None);
    };
    let Some((SlotFacts::Call(facts), guard)) = b.fact(call.slot) else {
        return Ok(None);
    };
    let (IcState::Monomorphic, &[target]) = (facts.callees.state, &facts.callees.targets[..])
    else {
        return Ok(None);
    };
    let Some(&row) = b.req.live.and_then(|l| l.call(call.slot)) else {
        return Ok(None);
    };
    let good = match (target, row.is) {
        (FunctionRef::Builtin(_), Callee::Math(_)) => true,
        (target, Callee::Body(i)) => leaf::is(b, i, target),
        _ => false,
    };
    if !good {
        return Ok(None);
    }
    let callee = b.reg(call.callee)?;
    let mut args = Vec::with_capacity(call.args.len());
    for r in call.args {
        args.push(b.reg(r)?);
    }
    let is = |b: &mut Builder<'_>| {
        let callee = b.tagged(callee);
        b.check(Op::CheckIs(row.callee), &[callee], guard)
    };
    match row.is {
        Callee::Math(f) => {
            let Some((x, y)) = operands(b, f, &args) else {
                return Ok(None);
            };
            is(b)?;
            b.g.asked.calls += 1;
            math(b, f, x, y, guard).map(Some)
        }
        Callee::Body(i) => {
            let Some(plan) = leaf::plan(b, i, false) else {
                return Ok(None);
            };
            b.attempt(|b| {
                is(b)?;
                leaf::build(b, &plan, None, &args, call.slot)
            })
        }
    }
}

/// The arguments that `f` reads. `None` with too few, where the result is a constant that nobody asks for,
/// and for one that is no number for certain.
fn operands(b: &Builder<'_>, f: MathFn, args: &[NodeId]) -> Option<(NodeId, Option<NodeId>)> {
    // `max` and `min` take all arguments; the others do not read more than they have.
    let (x, y) = match (f, args) {
        (MathFn::Max | MathFn::Min, &[x, y]) => (x, Some(y)),
        (MathFn::Max | MathFn::Min, _) => return None,
        (MathFn::Imul, &[x, y, ..]) => (x, Some(y)),
        (MathFn::Imul, _) => return None,
        (_, &[x, ..]) => (x, None),
        _ => return None,
    };
    let bad = never(b, x) || y.is_some_and(|y| never(b, y));
    (!bad).then_some((x, y))
}

/// The function `f` of `Math` on these arguments (rule L4).
fn math(
    b: &mut Builder<'_>,
    f: MathFn,
    x: NodeId,
    y: Option<NodeId>,
    guard: Guard,
) -> Result<NodeId, Refusal> {
    let one = |f| Op::Float64Fn(f);
    let op = match f {
        MathFn::Clz32 => {
            let x = b.truncated(x, guard)?;
            return Ok(b.op(Op::Clz32, &[x]));
        }
        MathFn::Imul | MathFn::Max | MathFn::Min => {
            let y = y.unwrap_or(x);
            let (int, float) = match f {
                MathFn::Max => (Int32Op::Max, FloatOp::Max),
                _ => (Int32Op::Min, FloatOp::Min),
            };
            let v = if f == MathFn::Imul {
                let (x, y) = (b.truncated(x, guard)?, b.truncated(y, guard)?);
                b.op(Op::Int32(Int32Op::Imul), &[x, y])
            } else if let (Some(x), Some(y)) = (b.known_int32(x), b.known_int32(y)) {
                b.op(Op::Int32(int), &[x, y])
            } else {
                let (x, y) = (b.number(x, guard)?, b.number(y, guard)?);
                b.op(Op::Float64(float), &[x, y])
            };
            return Ok(v);
        }
        MathFn::Floor => one(FloatFn::Floor),
        MathFn::Ceil => one(FloatFn::Ceil),
        MathFn::Trunc => one(FloatFn::Trunc),
        MathFn::Round => one(FloatFn::Round),
        MathFn::Abs => one(FloatFn::Abs),
        MathFn::Sign => one(FloatFn::Sign),
        MathFn::Fround => one(FloatFn::Fround),
        MathFn::Sqrt => one(FloatFn::Sqrt),
    };
    if let Some(x) = b.known_int32(x) {
        match f {
            // An int32 is its own integer.
            MathFn::Floor | MathFn::Ceil | MathFn::Trunc | MathFn::Round => return Ok(x),
            // The larger one of `x` and `0 - x`, which leaves for -2^31.
            MathFn::Abs => {
                let zero = b.int(0);
                let other = b.check(Op::Int32(Int32Op::Sub), &[zero, x], guard)?;
                return Ok(b.op(Op::Int32(Int32Op::Max), &[x, other]));
            }
            MathFn::Sign => {
                let (low, high) = (b.int(-1), b.int(1));
                let v = b.op(Op::Int32(Int32Op::Max), &[x, low]);
                return Ok(b.op(Op::Int32(Int32Op::Min), &[v, high]));
            }
            _ => {}
        }
    }
    let x = b.number(x, guard)?;
    Ok(b.op(op, &[x]))
}

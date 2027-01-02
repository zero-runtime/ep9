//! Compares, tests and conditional jumps.
//!
//! ```text
//!  a < b, bits {int32}            CheckInt32 a, b ; CompareInt32(Lt)
//!  a < b, bits {int32, number}    CheckNumber a, b ; CompareFloat64(Lt)
//!  a === null                     RefEqual a, Const(null)
//!  a == null                      IsNullish a
//!  JumpIfFalse                    Branch(acc) with the target as successor 1
//!  JumpIfToBoolean*               bool: Branch ; int32: CompareInt32(Ne, 0) ; double: Float64ToBool ;
//!                                 a constant, nullish, an object: Jump ; else Truthy ; Branch
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | T1 | `===` and `==` on two numbers are one compare. On other bits they are generic, but: with an input that is nullish for certain, `==` is `IsNullish` of the other one; with an input that is a boolean, nullish or an object for certain, `===` is `RefEqual`. Both need no fact |
//! | T2 | The accumulator after a conditional jump is the one before it, on both edges |
//! | T3 | A compare that only the next jump reads stays one node next to its `Branch`: `lower` makes one compare and branch of the two (rule W3) |
//! | T4 | A test whose answer the type gives is a constant, and a jump on it is a `Jump`: the other edge is not built |
//! | T5 | No object is undetectable (T0 has no `document.all`: `TestUndetectable` in `interp/ops.rs`), so an object is true as a boolean and never `== null` |
//! | T6 | The form of a loop phi is not known in round 1, so a jump on it has a `Truthy`. Round 2 knows it (`learn.rs`) |
//! | T7 | `Truthy` needs no fact and never leaves: it has the answer for every Value. A jump on a value has no feedback slot, so an exit there could not turn itself off |
//! | T9 | `JumpIfJSReceiver` asks for the result object of an iterator, and T0 throws for any other value. So any other value leaves: an exit that is taken is a throw |
//! | T8 | `==` and `===` of two booleans, or of two objects, is a compare of the bits below a check of each side. A site that saw another pair is generic: `==` of an object and a string runs JS |

use ep9_bytecode::Opcode;
use ep9_facts::{CompareHint, SlotFacts};

use super::num::never;
use super::{Builder, Done, iter};
use crate::ir::{Cond, NodeId, Op, Repr, Ty};
use crate::pass::forms::no_call_since;
use crate::request::Refusal;

/// The answer of a test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Test {
    /// Known now.
    Is(bool),
    /// A boolean node.
    Node(NodeId),
}

/// Builds the instruction of `b`.
pub fn build(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    use Opcode as O;
    let insn = b.insn()?;
    let acc = b.acc()?;
    let test = match insn.opcode {
        O::TestEqual
        | O::TestEqualStrict
        | O::TestLessThan
        | O::TestGreaterThan
        | O::TestLessThanOrEqual
        | O::TestGreaterThanOrEqual => {
            let left = b.reg(insn.register(0))?;
            compare(b, insn.opcode, left, acc, insn.unsigned(1))?
        }
        O::TestReferenceEqual => {
            let left = b.reg(insn.register(0))?;
            Some(same(b, left, acc))
        }
        O::TestNull | O::JumpIfNull | O::JumpIfNotNull => {
            let null = b.g.values.null;
            Some(is_constant(b, acc, null))
        }
        O::TestUndefined | O::JumpIfUndefined | O::JumpIfNotUndefined => {
            let undefined = b.g.values.undefined;
            Some(is_constant(b, acc, undefined))
        }
        O::TestUndetectable | O::JumpIfUndefinedOrNull => Some(nullish(b, acc)),
        // The accumulator is a boolean; T0 compares it with one of the two Values. A boolean node is
        // the test itself: the compare that made it stays next to the branch (rule T3).
        O::JumpIfFalse if b.g.node(b.form(acc)).repr == Repr::Bool => Some(Test::Node(b.form(acc))),
        O::JumpIfTrue => Some(is_boolean(b, acc, true)),
        // The key of `a[k] += v`: an object would run its `toString` first.
        O::JumpIfJSReceiver if b.ty(acc).disjoint(Ty::RECEIVER.union(Ty::OTHER)) => {
            Some(Test::Is(false))
        }
        // Rule T9.
        O::JumpIfJSReceiver if b.ty(acc).is(Ty::RECEIVER) => Some(Test::Is(true)),
        O::JumpIfJSReceiver if b.ty(acc).disjoint(Ty::RECEIVER) => None,
        O::JumpIfJSReceiver => match b.no_fact() {
            Some(guard) => {
                let v = b.tagged(acc);
                b.check(Op::CheckObject, &[v], guard)?;
                Some(Test::Is(true))
            }
            None => None,
        },
        O::LogicalNot | O::JumpIfFalse => Some(is_boolean(b, acc, false)),
        _ => truth(b, acc),
    };
    let Some(test) = test else {
        return Ok(Done::Generic);
    };
    // The jump is taken when the test gives this.
    let when = match insn.opcode {
        O::JumpIfFalse => b.g.node(b.form(acc)).repr != Repr::Bool,
        O::JumpIfTrue
        | O::JumpIfNull
        | O::JumpIfUndefined
        | O::JumpIfUndefinedOrNull
        | O::JumpIfJSReceiver
        | O::JumpIfToBooleanTrue => true,
        O::JumpIfNotNull | O::JumpIfNotUndefined | O::JumpIfToBooleanFalse => false,
        _ => {
            let test = if insn.opcode == O::ToBooleanLogicalNot {
                not(b, test)
            } else {
                test
            };
            let v = match test {
                Test::Is(t) => b.boolean(t),
                Test::Node(n) => n,
            };
            b.env.acc = Some(v);
            return Ok(Done::Typed);
        }
    };
    match test {
        Test::Is(t) => b.jump(usize::from(t == when))?,
        Test::Node(n) if iter::is_end(b, n) => {
            iter::end(b, n, usize::from(when), usize::from(!when))?
        }
        Test::Node(n) => b.branch(n, usize::from(when), usize::from(!when))?,
    }
    Ok(Done::Typed)
}

/// The six compares.
fn compare(
    b: &mut Builder<'_>,
    op: Opcode,
    left: NodeId,
    right: NodeId,
    slot: u32,
) -> Result<Option<Test>, Refusal> {
    let cond = match op {
        Opcode::TestLessThan => Cond::Lt,
        Opcode::TestGreaterThan => Cond::Gt,
        Opcode::TestLessThanOrEqual => Cond::Le,
        Opcode::TestGreaterThanOrEqual => Cond::Ge,
        _ => Cond::Eq,
    };
    // Rule T1. `Ty::NONE` is no answer: the code does not run.
    let is = |b: &Builder<'_>, v: NodeId, ty: Ty| b.ty(v) != Ty::NONE && b.ty(v).is(ty);
    if op == Opcode::TestEqual {
        for (one, other) in [(left, right), (right, left)] {
            if is(b, one, Ty::NULLISH) {
                return Ok(Some(nullish(b, other)));
            }
        }
    }
    let by_bits = Ty::BOOL.union(Ty::NULLISH).union(Ty::RECEIVER);
    if op == Opcode::TestEqualStrict && (is(b, left, by_bits) || is(b, right, by_bits)) {
        return Ok(Some(same(b, left, right)));
    }

    if cond == Cond::Eq
        && let Some(test) = same_kind(b, left, right, slot)?
    {
        return Ok(Some(test));
    }
    if never(b, left) || never(b, right) {
        return Ok(None);
    }
    let known = [b.known_int32(left), b.known_int32(right)];
    if let [Some(l), Some(r)] = known {
        return Ok(Some(Test::Node(b.op(Op::CompareInt32(cond), &[l, r]))));
    }
    let numbers = CompareHint::INT32 | CompareHint::NUMBER;
    let (l, r) = match b.fact(slot) {
        Some((&SlotFacts::CompareOp(bits), guard)) if numbers.contains(bits) => {
            let is_double = |v: NodeId, known: Option<NodeId>| {
                known.is_none() && b.g.node(b.form(v)).repr == Repr::Float64
            };
            let double = is_double(left, known[0]) || is_double(right, known[1]);
            if CompareHint::INT32.contains(bits) && !double {
                let (l, r) = (b.int32(left, guard)?, b.int32(right, guard)?);
                return Ok(Some(Test::Node(b.op(Op::CompareInt32(cond), &[l, r]))));
            }
            (b.number(left, guard)?, b.number(right, guard)?)
        }
        _ => match (b.known_number(left), b.known_number(right)) {
            (Some(l), Some(r)) => (l, r),
            _ => return Ok(None),
        },
    };
    Ok(Some(Test::Node(b.op(Op::CompareFloat64(cond), &[l, r]))))
}

/// Rule T8: `==` and `===` at a site that saw two booleans only, or two objects only.
fn same_kind(
    b: &mut Builder<'_>,
    left: NodeId,
    right: NodeId,
    slot: u32,
) -> Result<Option<Test>, Refusal> {
    let Some((&SlotFacts::CompareOp(bits), guard)) = b.fact(slot) else {
        return Ok(None);
    };
    // A slot starts as one that saw int32.
    let (op, ty) = if bits | CompareHint::INT32 == CompareHint::BOOLEAN | CompareHint::INT32 {
        (Op::CheckBool, Ty::BOOL)
    } else if bits | CompareHint::INT32 == CompareHint::RECEIVER | CompareHint::INT32 {
        (Op::CheckObject, Ty::RECEIVER)
    } else {
        return Ok(None);
    };
    if b.ty(left).disjoint(ty) || b.ty(right).disjoint(ty) {
        return Ok(None);
    }
    let mut sides = [left, right];
    for v in &mut sides {
        let form = b.state_form(*v);
        if !b.ty(form).is(ty) {
            let v1 = b.tagged(form);
            *v = b.check(op, &[v1], guard)?;
        }
    }
    let [left, right] = sides;
    Ok(Some(same(b, left, right)))
}

/// The two are the same Value.
fn same(b: &mut Builder<'_>, left: NodeId, right: NodeId) -> Test {
    for (one, other) in [(left, right), (right, left)] {
        if let Some(v) = b.g.const_value(one) {
            return is_constant(b, other, v);
        }
    }
    if b.ty(left).disjoint(b.ty(right)) {
        return Test::Is(false);
    }
    let (l, r) = (b.tagged(left), b.tagged(right));
    let (lj, rj) = (b.g.js(l), b.g.js(r));
    if lj == rj {
        return Test::Is(true);
    }
    if let (crate::ir::JsValue::Node(a), crate::ir::JsValue::Node(c)) = (lj, rj)
        && matches!(b.g.node(a).op, Op::NewObject { .. })
        && matches!(b.g.node(c).op, Op::NewObject { .. })
    {
        return Test::Is(false);
    }
    Test::Node(b.op(Op::RefEqual, &[l, r]))
}

/// `v` is the immediate Value `bits`.
fn is_constant(b: &mut Builder<'_>, v: NodeId, bits: u64) -> Test {
    let values = b.g.values;
    if let Some(have) = b.g.const_value(v) {
        return Test::Is(have == bits);
    }
    if b.ty(v).disjoint(values.type_of(bits)) {
        return Test::Is(false);
    }
    if values.type_of(bits) == Ty::BOOL {
        return is_boolean(b, v, bits == values.true_);
    }
    let (v, c) = (b.tagged(v), b.constant(bits));
    Test::Node(b.op(Op::RefEqual, &[v, c]))
}

/// `v` is `undefined` or `null`.
fn nullish(b: &mut Builder<'_>, v: NodeId) -> Test {
    let ty = b.ty(v);
    if ty.disjoint(Ty::NULLISH) {
        return Test::Is(false);
    }
    if ty.is(Ty::NULLISH) {
        return Test::Is(true);
    }
    let v = b.tagged(v);
    Test::Node(b.op(Op::IsNullish, &[v]))
}

/// `v` is the Value `true` (or `false`).
fn is_boolean(b: &mut Builder<'_>, v: NodeId, which: bool) -> Test {
    let v = b.form(v);
    let values = b.g.values;
    if let Some(have) = b.g.const_value(v) {
        return Test::Is(have == values.boolean(which));
    }
    if b.g.node(v).repr == Repr::Bool {
        let test = Test::Node(v);
        return if which { test } else { not(b, test) };
    }
    if b.ty(v).disjoint(Ty::BOOL) {
        return Test::Is(false);
    }
    let v = b.tagged(v);
    let op = if which { Op::IsTrue } else { Op::IsFalse };
    Test::Node(b.op(op, &[v]))
}

/// ToBoolean of `v`; `None`: generic.
fn truth(b: &mut Builder<'_>, v: NodeId) -> Option<Test> {
    if let Some(test) = known_truth(b, v) {
        return Some(test);
    }
    // The code does not run, or the value is the hole for certain, which no bytecode tests.
    if b.ty(v).is(Ty::HOLE) {
        return None;
    }
    let v = b.tagged(v);
    Some(Test::Node(b.op(Op::Truthy, &[v])))
}

/// ToBoolean of `v`, if its type says how.
fn known_truth(b: &mut Builder<'_>, v: NodeId) -> Option<Test> {
    let v = b.form(v);
    let values = b.g.values;
    if let Some(bits) = b.g.const_value(v) {
        if let Some(d) = values.as_number(bits) {
            return Some(Test::Is(d != 0.0 && !d.is_nan()));
        }
        if values.type_of(bits).disjoint(Ty::HOLE) {
            return Some(Test::Is(bits == values.true_));
        }
        return None;
    }
    if let Some(i) = b.known_int32(v) {
        let zero = b.int(0);
        return Some(Test::Node(b.op(Op::CompareInt32(Cond::Ne), &[i, zero])));
    }
    let ty = b.ty(v);
    match b.g.node(v).repr {
        Repr::Bool => Some(Test::Node(v)),
        Repr::Float64 => Some(Test::Node(b.op(Op::Float64ToBool, &[v]))),
        _ if ty == Ty::NONE => None,
        _ if ty.is(Ty::BOOL) => Some(is_boolean(b, v, true)),
        _ if ty.is(Ty::NULLISH) => Some(Test::Is(false)),
        _ if ty.is(Ty::RECEIVER) => Some(Test::Is(true)),
        _ => None,
    }
}

/// The other answer.
fn not(b: &mut Builder<'_>, test: Test) -> Test {
    match test {
        Test::Is(t) => Test::Is(!t),
        Test::Node(n) => Test::Node(match b.g.node(n).op {
            Op::CompareInt32(c) if no_call_since(&b.g, b.block, n, None) => {
                let ins = b.g.node(n).ins.clone();
                b.op(Op::CompareInt32(c.negate_int32()), &ins)
            }
            _ => b.op(Op::BoolNot, &[n]),
        }),
    }
}

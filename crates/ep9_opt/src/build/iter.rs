//! A step of the iterator of an Array: `for (x of a)` and `[x, y] = a`.
//!
//! ```text
//!  bytecode                        nodes
//!    r = next.call(it)               CheckIs next ; CheckIter it ; a = CheckArray it.object ; i = it.next
//!    JumpIfJSReceiver r              (r is an object)
//!    done = r.done                   done = i >= a.length
//!    JumpIfToBooleanTrue done ──┐    Branch done ──┐
//!    x = r.value                │    x = a[i]      │        an exit: T0 at the call, nothing changed yet
//!                               │    it.next = i+1 │
//!                               v                  v  it.object = undefined
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | I1 | The result object of a step is new and nobody else has it. If the bytecode below the call reads `done`, branches on it and reads `value`, and does nothing else with the object, the object is not made: [`Op::IterResult`] stands for it. Its shape is the one of the row [`LiveIds::iter_result`](crate::request::LiveIds::iter_result), so the rows of the two reads say which field each one reads |
//! | I2 | The step changes the iterator, and T0 does it in the call. Here it is below the branch: nothing between the two can see the iterator, throw or leave. So each check of the step still leaves to the call, also the one of the element |
//! | I3 | A hole leaves: the call may ask the prototype. So does an iterator that is not over an Array |
//! | I4 | Not in a leaf: an exit of it runs the whole call again (rule T2 of `leaf.rs`) |

use ep9_bytecode::{Instruction, Opcode, Register};
use ep9_facts::ElementsKindSet;

use super::Builder;
use super::prop::{Fits, field_of};
use crate::cfg::decode;
use crate::ir::{Cond, FieldAt, FrameId, Guard, Int32Op, NodeId, Op, Stores};
use crate::request::{LiveAccess, Refusal};

/// A step whose result object is not made.
#[derive(Clone, Copy, Debug)]
pub(super) struct Iter {
    /// The node that stands for the object.
    result: NodeId,
    /// The iterator, below its check.
    iterator: NodeId,
    /// The Array, below its check.
    array: NodeId,
    /// The index of the step.
    index: NodeId,
    /// There is no element at the index.
    done: NodeId,
    /// The state, the offset and the guard of the call.
    state: FrameId,
    bc: u32,
    guard: Guard,
}

/// What a read of the result object gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Value,
    Done,
}

/// The call of `next`, the cell `known`, on `this`. `None` with no node built: it is a call.
pub(super) fn next(
    b: &mut Builder<'_>,
    callee: NodeId,
    this: NodeId,
    known: u32,
    guard: Guard,
) -> Result<Option<NodeId>, Refusal> {
    if b.in_leaf() || !fits(b) {
        return Ok(None);
    }
    let o = b.req.layout.object;
    let callee = b.tagged(callee);
    b.check(Op::CheckIs(known), &[callee], guard)?;
    let iterator = b.tagged(this);
    let iterator = b.check(Op::CheckIter, &[iterator], guard)?;
    let field = |offset| Op::LoadField { offset };
    let array = b.op(field(o.iterator_object), &[iterator]);
    let array = b.array(array, Stores::Both, false, guard)?;
    let index = b.op(field(o.iterator_next), &[iterator]);
    let index = b.int32(index, guard)?;
    let length = b.op(Op::ArrayLength, &[array]);
    let done = b.op(Op::CompareInt32(Cond::Ge), &[index, length]);
    let (block, bc, state) = (b.block, b.bc(), b.state()?);
    let result = b.g.push(block, bc, Op::IterResult, &[]);
    b.iter = Some(Iter {
        result,
        iterator,
        array,
        index,
        done,
        state,
        bc,
        guard,
    });
    b.g.asked.calls += 1;
    Ok(Some(result))
}

/// The part of the result object that the load `insn` reads, by the row of its slot.
fn part(b: &Builder<'_>, insn: &Instruction<'_>) -> Option<Part> {
    let live = b.req.live?;
    let [row] = live.of(insn.unsigned(2)) else {
        return None;
    };
    if Some(row.shape_id) != live.iter_result || row.access != LiveAccess::Own {
        return None;
    }
    let first = b.req.layout.object.fields;
    match field_of(b.req.layout, row.handler)? {
        (FieldAt::Inside(at), Fits::Any) if at == first => Some(Part::Value),
        (FieldAt::Inside(at), Fits::Any) if at == first + 8 => Some(Part::Done),
        _ => None,
    }
}

/// Rule I1: the instructions below the call at `b`.
fn fits(b: &Builder<'_>) -> bool {
    let insn = |i: usize| {
        b.cfg
            .insns
            .get(i)
            .and_then(|x| decode(b.req, x.offset).ok())
    };
    let block = |k: usize, of: usize| {
        let all = &b.cfg.blocks;
        all[of].succs.get(k).map(|&t| (t, all[t].insns.start))
    };
    let own = b.flow.at;
    let steps = || {
        let star = insn(b.at + 1).filter(|x| x.opcode == Opcode::Star)?;
        let r: Register = star.register(0);
        insn(b.at + 2).filter(|x| x.opcode == Opcode::JumpIfJSReceiver)?;
        // Successor 1 is the target of a jump.
        let (at, first) = block(1, own)?;
        let done = insn(first).filter(|x| x.opcode == Opcode::GetNamedProperty)?;
        if done.register(0) != r || part(b, &done)? != Part::Done {
            return None;
        }
        insn(first + 1).filter(|x| x.opcode == Opcode::JumpIfToBooleanTrue)?;
        let (_, out) = block(1, at)?;
        let (_, first) = block(0, at)?;
        let value = insn(first).filter(|x| x.opcode == Opcode::GetNamedPropertyStar)?;
        if value.register(0) != r || part(b, &value)? != Part::Value {
            return None;
        }
        let gone = value.register(3) == r || !b.cfg.is_live(first + 1, r);
        (gone && !b.cfg.is_live(out, r)).then_some(())
    };
    steps().is_some()
}

/// The load `insn` of a part of a result object that is not made. False: of another object.
pub(super) fn read(b: &mut Builder<'_>, insn: &Instruction<'_>) -> Result<bool, Refusal> {
    let object = b.reg(insn.register(0))?;
    let Some(iter) = b.iter.filter(|i| i.result == object) else {
        return Ok(false);
    };
    let bad = Refusal::Bytecode(b.bc());
    if part(b, insn).ok_or(bad)? == Part::Done {
        b.env.acc = Some(iter.done);
        return Ok(true);
    }
    // Rule I2: the exits are those of the call.
    let load = Op::LoadElement {
        stores: Stores::Both,
        inside: false,
        kinds: ElementsKindSet::EMPTY,
    };
    let one = b.int(1);
    let mut step = |op, ins: &[NodeId]| {
        b.g.push_guard(b.block, iter.bc, op, ins, iter.state, iter.guard)
    };
    let value = step(load, &[iter.array, iter.index]);
    let next = step(Op::Int32(Int32Op::Add), &[iter.index, one]);
    store(b, iter.iterator, b.req.layout.object.iterator_next, next);
    b.set(insn.register(3), value)?;
    b.env.acc = Some(value);
    Ok(true)
}

/// A field of the iterator = `v`, which is no cell.
fn store(b: &mut Builder<'_>, iterator: NodeId, offset: u32, v: NodeId) {
    let op = Op::StoreField {
        at: FieldAt::Inside(offset),
        barrier: false,
    };
    let (block, bc) = (b.block, b.bc());
    let n = b.g.push(block, bc, op, &[iterator, v]);
    b.memo.store(&b.g, n);
}

/// The branch on `n` is the one on the `done` of a step.
pub(super) fn is_end(b: &Builder<'_>, n: NodeId) -> bool {
    b.iter.is_some_and(|i| i.done == n)
}

/// That branch: to the successor `yes` if the iterator is at its end, else to `no`.
pub(super) fn end(b: &mut Builder<'_>, n: NodeId, yes: usize, no: usize) -> Result<(), Refusal> {
    let bc = b.bc();
    let iter = b.iter.ok_or(Refusal::Bytecode(bc))?;
    let (from, memo) = (b.block, b.memo.clone());
    b.g.push(from, bc, Op::Branch, &[n]);
    let (done, more) = (b.add_block(bc), b.add_block(bc));
    b.g.add_edge(from, done);
    b.g.add_edge(from, more);
    b.after.push((from, done.0..more.0 + 1));
    b.block = done;
    let undefined = b.constant(b.g.values.undefined);
    store(
        b,
        iter.iterator,
        b.req.layout.object.iterator_object,
        undefined,
    );
    b.jump(yes)?;
    (b.block, b.memo) = (more, memo);
    b.jump(no)
}

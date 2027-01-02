//! `new F(..)`: the object with all its fields in one allocation.
//!
//! ```text
//!  class P { x; constructor(a) { this.x = a } }        p = new P(e)
//!
//!    CheckIs callee {P}                 the row names the constructor and the first shape S of its objects
//!    CheckKnown T                       only in a unit
//!    the field initializer of P  ──┐    a store into `this` makes no node: it says that the object has one
//!    the body of P                 ├──> more field, or another value in a field, and which shape it has then
//!      this.x = a                ──┘    S -> T, x = a
//!    p = NewObject(T)                   the only safepoint: all checks are above it
//!    InitField(x) p, a
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | M1 | The body is a leaf (`leaf.rs`), so an exit in it runs the whole construct again. Nobody has seen the object until then, so there is nothing to undo |
//! | M2 | No node reads the object before it is there. The body may store into it, read a field that it has, and read a property of its prototypes. Any other use, as an argument or as a value, makes the construct a call |
//! | M3 | A store into it counts only where each way through the body comes along (`Builder::always`). Else the object could have more than one shape. The bodies of a call with 2 functions or more are not on each way |
//! | M4 | The shapes go along the rows of the stores: the row for the shape that the object has now. The check of the value is that of the row, as for an object that is there |
//! | M5 | A constructor whose `prototype` can change gets a check of the value of that field. The one of a class never changes |
//! | M6 | The result is the object if the body gives no object for certain. A body that can give one makes the construct a call |
//! | M7 | Each field is inside the object. A constructor whose objects need a SLOTS cell stays a call |
//! | M8 | The graph counts on each shape on the way from S to T, but only T can be in the code. So [`Graph::counted`](crate::ir::Graph::counted) has all of them: a unit needs their rows. There [`Op::CheckKnown`] says that the link of T has a shape. It is above the body, as each check is above each effect (rule T2 of `leaf.rs`): a constructor that counts and then leaves would count again. All links that hang together get their shapes together, so then S is the first shape of the constructor |
//! | M9 | The object needs no home in a frame before it is stored or in a register of the bytecode. If only its fields are read, `pass::dce` takes it away with its stores |

use ep9_bytecode::{Opcode, Register, RuntimeId};
use ep9_facts::{IcState, PropertyFacts, SlotFacts};

use super::leaf::{self, Named};
use super::prop::{Fits, agrees, field_of};
use super::{Builder, Done};
use crate::ir::{FieldAt, Guard, NodeId, Op, Ty};
use crate::request::{LiveAccess, LiveCase, LiveNew, Refusal, Target};

/// The most fields of a new object here.
const FIELDS: usize = 32;

/// An object that is not there yet.
#[derive(Clone, Debug)]
pub(super) struct Made {
    /// What stands for it. The node is in no block (rule M2).
    node: NodeId,
    /// The constructor.
    callee: NodeId,
    row: LiveNew,
    /// The shape that it has now.
    shape: u32,
    /// Each field, with its value in the form of a store.
    fields: Vec<(FieldAt, NodeId)>,
}

/// The value of a `Construct` that is no call in the graph.
pub(super) fn construct(b: &mut Builder<'_>) -> Result<Option<NodeId>, Refusal> {
    let insn = b.insn()?;
    let slot = insn.unsigned(3);
    let Some((SlotFacts::Call(facts), guard)) = b.fact(slot) else {
        return Ok(None);
    };
    let Some(&row) = b.req.live.and_then(|l| l.constructor(slot)) else {
        return Ok(None);
    };
    let one = facts.callees.state == IcState::Monomorphic;
    let &[target] = &facts.callees.targets[..] else {
        return Ok(None);
    };
    if !one || !leaf::is(b, row.body, target) {
        return Ok(None);
    }
    let (callee, new_target) = (b.reg(insn.register(0))?, b.acc()?);
    let (list, count) = (insn.register(1).to_operand(), insn.unsigned(2) as i32);
    let mut args = Vec::with_capacity(count as usize);
    for i in 0..count {
        args.push(b.reg(Register::from_operand(list + i))?);
    }
    let Some(plan) = leaf::plan_new(b, row.body) else {
        return Ok(None);
    };
    b.attempt(|b| {
        let own = b.tagged(callee);
        let own = b.check(Op::CheckIs(row.callee), &[own], guard)?;
        if b.g.js(new_target) != b.g.js(callee) {
            let other = b.tagged(new_target);
            b.check(Op::CheckIs(row.callee), &[other], guard)?;
        }
        if let Some(p) = row.prototype {
            // Rule M5.
            let op = Op::CheckPrototype {
                offset: p.offset,
                value: p.value,
            };
            b.check(op, &[own], guard)?;
        }
        let first = b.g.add_ids(&[row.first]);
        let (block, bc) = (b.block, b.bc());
        let new = |shape| Op::NewObject {
            shape,
            capacity: row.capacity,
            size: row.size,
        };
        let node = b.g.push(block, bc, new(first), &[]);
        b.g.kill(node);
        let outer = b.made.replace(Made {
            node,
            callee: own,
            row,
            shape: row.first,
            fields: Vec::new(),
        });
        // Rule M8. The body says which shape it is.
        let known = match b.req.target {
            Target::Jit => None,
            _ => {
                let (op, state) = (Op::CheckKnown(row.first), b.state()?);
                Some(b.g.push_guard(block, bc, op, &[], state, guard))
            }
        };
        let from = b.g.nodes.len();
        let named = Named::New(row.callee, own);
        let done = leaf::build(
            b,
            &plan,
            Some((named, Some(own))),
            (Some(node), &args),
            slot,
        );
        let made = core::mem::replace(&mut b.made, outer);
        let (Some(result), Some(made)) = (done?, made) else {
            return Ok(None);
        };
        // Rule M2.
        let read = b.g.nodes[from..].iter().any(|n| n.ins.contains(&node));
        let own_value = made.fields.iter().any(|f| f.1 == node);
        // Rule M6.
        let this = result == node || b.ty(result).disjoint(Ty::RECEIVER);
        if read || own_value || !this {
            return Ok(None);
        }
        let ids = b.g.add_ids(&[made.shape]);
        b.g.counted.insert(made.shape);
        if let Some(n) = known {
            let op = Op::CheckKnown(made.shape);
            b.g.node_mut(n).op = op;
            b.memo.add(&b.g, op, &[], n);
        }
        let (block, bc, state) = (b.block, b.bc(), b.state()?);
        let n = b.g.push_safepoint(block, bc, new(ids), &[], state);
        b.memo.add_shape(&b.g, n, ids, n);
        let undefined = b.g.values.undefined;
        for (at, v) in made.fields {
            // Each field of a new cell is `undefined`.
            if b.g.const_value(v) != Some(undefined) {
                b.g.push(block, bc, Op::InitField { at }, &[n, v]);
            }
            b.memo.add(&b.g, at.load(), &[n], v);
        }
        Ok(Some(n))
    })
}

/// `CallRuntime RunClassFieldsInitializer(F, this)` at the start of the constructor F.
pub(super) fn initializer(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    let insn = b.insn()?;
    let id = RuntimeId::RunClassFieldsInitializer as u32;
    let one = insn.opcode == Opcode::CallRuntime && insn.unsigned(0) == id && insn.unsigned(2) == 2;
    let Some(made) = b.made.as_ref().filter(|_| one) else {
        return Ok(Done::Generic);
    };
    let (node, callee, row) = (made.node, made.callee, made.row);
    // The VM asks the same: does the object have a property already?
    let empty = made.shape == row.first && made.fields.is_empty();
    let first = insn.register(1);
    let (f, this) = (
        b.reg(first)?,
        b.reg(Register::from_operand(first.to_operand() + 1))?,
    );
    let good = empty && this == node && b.g.js(f) == b.g.js(callee) && b.always();
    let (Some((cell, index)), Some(body), true) = (row.initializer, &b.body, good) else {
        return Ok(Done::Generic);
    };
    let slot = body.slot;
    let Some(plan) = leaf::plan_fields(b, index) else {
        return Ok(Done::Generic);
    };
    let named = cell.map(|c| (Named::Cell(c), None));
    if leaf::build(b, &plan, named, (Some(node), &[]), slot)?.is_none() {
        return Ok(Done::Generic);
    }
    let undefined = b.g.values.undefined;
    b.env.acc = Some(b.constant(undefined));
    Ok(Done::Typed)
}

/// The row of `facts` for the shape that the object has now (rule M4), and where its field is.
fn row<'a>(b: &Builder<'a>, slot: u32, facts: &PropertyFacts) -> Option<&'a LiveCase> {
    let shape = b.made.as_ref()?.shape;
    let mut rows = b.req.live?.of(slot).iter();
    let row = rows.find(|r| r.shape_id == shape)?;
    agrees(b.req.layout, facts, row).then_some(row)
}

/// The load of a property of the object that is not there yet; `None`: the body is no leaf.
pub(super) fn load(
    b: &mut Builder<'_>,
    slot: u32,
    facts: &PropertyFacts,
    guard: Guard,
) -> Result<Option<NodeId>, Refusal> {
    let Some(row) = row(b, slot, facts) else {
        return Ok(None);
    };
    let at = field_of(b.req.layout, row.handler);
    match (row.access, at) {
        (LiveAccess::Own, Some((at, Fits::Any))) => {
            let made = b.made.iter().flat_map(|m| &m.fields);
            Ok(made.into_iter().find(|f| f.0 == at).map(|f| f.1))
        }
        (LiveAccess::Proto { holder, valid }, Some((at, Fits::Any))) => {
            b.count(row.shape_id);
            let holder = b.valid(valid, holder, guard)?;
            Ok(Some(b.field(holder, at)))
        }
        _ => Ok(None),
    }
}

/// The store of `value` into it; `false`: the body is no leaf.
pub(super) fn store(
    b: &mut Builder<'_>,
    slot: u32,
    facts: &PropertyFacts,
    value: NodeId,
    guard: Guard,
) -> Result<bool, Refusal> {
    // Rule M3.
    if !b.always() {
        return Ok(false);
    }
    let Some(&row) = row(b, slot, facts) else {
        return Ok(false);
    };
    let Some((at @ FieldAt::Inside(_), takes)) = field_of(b.req.layout, row.handler) else {
        return Ok(false);
    };
    if !b.can_fit(value, takes) {
        return Ok(false);
    }
    let to = match row.access {
        LiveAccess::Own => None,
        LiveAccess::Add { to, valid } => {
            if let Some(cell) = valid {
                b.valid(cell, cell, guard)?;
            }
            Some(to)
        }
        _ => return Ok(false),
    };
    let value = b.fitting(value, takes, guard)?;
    b.count(row.shape_id);
    let Some(made) = &mut b.made else {
        return Ok(false);
    };
    let field = made.fields.iter().position(|f| f.0 == at);
    match (to, field) {
        (None, Some(i)) => made.fields[i].1 = value,
        (Some(to), None) if made.fields.len() < FIELDS => {
            made.fields.push((at, value));
            made.shape = to;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

impl Builder<'_> {
    /// True if `v` is the object that is not there yet.
    pub(super) fn is_made(&self, v: NodeId) -> bool {
        self.made.as_ref().is_some_and(|m| m.node == v)
    }

    /// Rule M8.
    fn count(&mut self, shape: u32) {
        self.g.counted.insert(shape);
    }

    /// True if each way through the function, and through the bodies around it, comes to this instruction.
    pub(super) fn always(&self) -> bool {
        let blocks = &self.cfg.blocks;
        let Some(here) = blocks.iter().position(|b| b.insns.contains(&self.at)) else {
            return false;
        };
        self.sure
            && blocks[..here].iter().filter(|b| b.compiled).all(|b| {
                // A way that ends with a `throw` leaves.
                let last = b.insns.clone().last().map(|i| self.cfg.insns[i].opcode);
                let ends = b.succs.is_empty() && last == Some(Opcode::Throw);
                ends || (!b.succs.is_empty() && b.succs.iter().all(|&s| s <= here))
            })
    }
}

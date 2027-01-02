//! The body of a small function in the place of its call: a function or a method that a call site always calls, a
//! getter, a setter.
//!
//! ```text
//!  function add(p, q) { return p.x + q; }          s = add(o, i)
//!
//!    CheckIs callee {h}            exit ──┐        the row of the slot names the cell
//!    CheckShapes o ; LoadField     exit ──┤        a node of the body: the offset, the slot and the
//!    CheckInt32 .. ; Int32(Add)    exit ──┤        state are those of the call
//!    s = the sum                          └──────> T0 at the call, with the frame of before it
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | T1 | A leaf has at most [`MOST`] instructions, no loop, no handler, and is no generator, no async function and no class constructor (a call of one throws; for `new` see `make.rs`). Each instruction has a typed form with no safepoint: no call, no step, no poll, no store that can need the barrier. A function of `Math` that is a node is no call, and neither is another leaf (rule T8). A new object is the one safepoint: it runs no JS, and an exit below it can run the call again. It is not below an effect: its state is the one of before the call, and after a store that may not name a typed array any more whose bytes the body still reads (rule W6 of `view.rs`) |
//! | T2 | **An exit runs the whole call again.** So no guard comes after an effect on any path. A store waits, therefore: it is in no block until its path meets another one, until a load can see it, or until the outermost body ends. The checks below it in the source are above it in the graph, and an exit there drops it. Rule V3 of `ir::verify` sees a guard that is below an effect, because all nodes have the offset of the call |
//! | T3 | **A leaf can not throw, and nothing can look at its frame.** An exception needs a call of the runtime, and a node with no safepoint makes none (rule V10). Where the function would throw, a guard leaves before it, and T0 makes the call: the stack of the error has the frame of the callee. The only other thing that T0 does and the graph does not is the check of the stack depth at the call |
//! | T4 | The words of the frame are those of the caller. So a leaf does not read its own function, `new.target`, the constants of its unit (strings and BigInts) or its arguments object. Its context is the one that its function was made in, which is in the cell that the check of the callee knows: [`Op::ContextOf`]. A getter and a setter have no such row |
//! | T5 | **`this` is the receiver as it is.** That is what a strict function gets, and what a sloppy one gets if the receiver is an object. So a sloppy body that reads `this` has an object: one that a check above says to be one, or one below a new [`Op::CheckObject`]. A sloppy function makes a new object of a number, a boolean or a string, and takes the global object of its realm for `undefined` and `null`: with such a receiver the call is a call. In a getter and in a setter `this` is the object below the check of its shape |
//! | T6 | A missing argument is `undefined`; one more is not read |
//! | T7 | A body that breaks a rule leaves no node: `Builder::attempt` takes all of them out, and the call is a call |
//! | T8 | A leaf may call leaves: their bodies go into its body, with its offset, its slot and its state. At most [`DEEP`] bodies are in each other, and the field initializer of a class does not count, because it is a part of its constructor. No function is in itself, so a function that calls itself is no leaf. If the outer body is no leaf, the inner ones go out with it |
//! | T9 | The feedback is that of the callee (its facts, its rows, its exited slots); an exit counts at the slot of the call. Two exits there end the whole speculation at the call |
//! | T10 | All bodies of one function have at most [`MOST_IN_ALL`] instructions together, the first ones of the walk. The bodies that turn out to be no leaf have a bound of the same size, and a callee that is no leaf [`TRIES`] times is not tried again. A body that was too deep for a call in it can be one at another call, so that is no such time. Each call after a bound stays a call. What the bytecode of a callee says is read once. So the graph, and the time for it, grow by a bound and not with the number of the calls |
//! | T12 | **The framed form.** A body that is no leaf can have a frame of its own ([`Inline`]): the place, the header and the registers that the call would make, above the frame of its caller. Then rule T2 does not hold: each instruction of the body has its own state, with the registers of all frames, so an exit goes on in the middle of the body, and a step or a call in the body runs in its frame. The frame is not written before a safepoint or an exit needs it (`pass::sync`, rule S5). A body with a frame has no loop, no handler and no context of its own, does not look at its arguments as a list, and is only for a call of form T; [`MOST_FRAMED`] instructions at most. A leaf is tried first: its exits are smaller |
//! | T13 | In a body with a frame an exit runs the instruction again, so no check with its state comes after an effect of it. Rule V3 of `ir::verify` can not see that: all nodes of the body have the offset of the call |
//! | T14 | **A frame has its receiver.** The stack of an error and its call sites name it. So each state in a body with a frame has it, also where the body does not read it any more or never did: the receiver of the call, and the global object for a sloppy function that is called with none. If only the call can make it (a sloppy function and a receiver that is no object), the call is a call |
//! | T11 | **A `throw` is an exit.** It ends its path with [`Op::Exit`], and T0 makes the call. The exits count at the slot of the call, so an error that is common ends the speculation there (rule T9). No other instruction is an exit, also none whose site has no record: that does not say that T0 never ran it. A named property of a number and a global that is not there have none after any number of runs (`facts_export.rs` of the VM), and an exit for them leaves in every run |

use core::ops::Range;

use ep9_bytecode::{Instructions, Opcode, Register};
use ep9_facts::FunctionRef;

use super::Builder;
use super::env::Env;
use super::flow::{Flow, Merged};
use super::memo::Memo;
use crate::cfg::{self, Cfg};
use crate::effects;
use crate::ir::{
    BlockId, Direct, FrameId, FrameState, Graph, Guard, HEADER, Inline, NodeId, Op, RealmCell,
    RegRange, Safepoint, Ty, Who,
};
use crate::request::{CompileRequest, Control, FunctionFacts, Inlinee, Refusal, TestControls};

/// The most instructions of a leaf.
pub const MOST: usize = 48;
/// The most instructions of all bodies of a function, and of all those that turned out to be no leaf.
pub const MOST_IN_ALL: usize = 1200;
/// A callee that was no leaf this often is not tried again. Once is not enough: the values at that one call
/// can be the reason.
pub const TRIES: u32 = 2;
/// The most instructions of a body with a frame (rule T12).
pub const MOST_FRAMED: usize = 80;
/// The most bodies in each other.
pub const DEEP: usize = 3;

/// How the code of a body knows its function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Named {
    /// As [`Who::Cell`].
    Cell(u32),
    /// The callee of the call, which passed the check of [`Who::Function`].
    Value(NodeId),
    /// The constructor that a construct runs: its cell as [`Who::Cell`], and its value (`make.rs`).
    New(u32, NodeId),
}

/// The place of a body: the call that it stands for.
#[derive(Debug)]
pub(super) struct Body {
    /// The offset of the call.
    pub bc: u32,
    /// The feedback slot of the call.
    pub slot: u32,
    /// How the code knows the function; `None` if no row names it.
    pub callee: Option<Named>,
    /// The function itself, below its check; `None` for one that no value of the caller is.
    pub function: Option<NodeId>,
    /// Its frame (rule T12).
    pub framed: Option<Framed>,
    /// The receiver; `None` if the body may not read it (rule T5).
    pub this: Option<NodeId>,
    /// The arguments.
    pub args: Vec<NodeId>,
    /// Each `return`.
    pub ends: Vec<End>,
    /// The inlinees of this body and of the bodies around it (rule T8).
    pub inside: Vec<usize>,
}

/// The frame of a body, and the registers of its callers that are live after the call or in a handler.
#[derive(Clone, Debug)]
pub(super) struct Framed {
    /// The index in [`Graph::inlines`].
    pub index: u32,
    /// The registers of all frames below it, by their names as locals of the function of the graph.
    pub below: Vec<(Register, NodeId)>,
    /// Its receiver: each state names it (rule T14).
    pub this: NodeId,
}

/// A `return` of a body.
#[derive(Debug)]
pub(super) struct End {
    pub block: BlockId,
    pub value: NodeId,
    pub memo: Memo,
    /// The stores that the block does not have yet.
    pub late: Vec<NodeId>,
}

/// New blocks, and the block that they come after.
pub(super) type After = (BlockId, Range<u32>);

/// True if inlinee `index` is the function `target` of the fact.
pub(super) fn is(b: &Builder<'_>, index: u32, target: FunctionRef) -> bool {
    let leaf = b.req.inlinees.get(index as usize);
    leaf.is_some_and(|l| name(l) == target)
}

fn name(leaf: &Inlinee<'_>) -> FunctionRef {
    FunctionRef::Js {
        unit: leaf.facts.header().unit_hash,
        function: leaf.function,
    }
}

/// What the bodies of a function have cost so far (rule T10).
#[derive(Debug, Default)]
pub(super) struct Work {
    /// The instructions of the bodies in the graph.
    taken: usize,
    /// The instructions of the bodies that turned out to be no leaf.
    lost: usize,
    /// The body of now has a call that was too deep for a body.
    deep: bool,
    /// By inlinee: what is known about it.
    known: Vec<Known>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Known {
    /// `None`: nobody asked.
    look: Option<Look>,
    /// How often it was no leaf.
    lost: u32,
    /// How often it had no form with a frame.
    no_frame: u32,
}

/// What the bytecode of a function says without its blocks.
#[derive(Clone, Copy, Debug)]
struct Look {
    /// Its instructions; `None` for a function that is in no body (rules T1 and T12).
    length: Option<usize>,
    /// It can have a frame (rule T12).
    frame: bool,
    /// An instruction reads the receiver.
    this: bool,
}

/// Reads at most [`MOST_FRAMED`] instructions of `leaf` and one more.
fn look(f: &FunctionFacts, leaf: &Inlinee<'_>) -> Look {
    let never = f.flag_generator | f.flag_async | f.flag_async_generator;
    let mut look = Look {
        length: None,
        frame: true,
        this: false,
    };
    if leaf.flags & never != 0 || !leaf.handlers.is_empty() {
        return look;
    }
    let mut length = 0;
    for insn in Instructions::new(leaf.bytecode) {
        length += 1;
        match insn {
            // Each edge back is one of a `JumpLoop`.
            Ok(insn) if length <= MOST_FRAMED && insn.opcode != Opcode::JumpLoop => {
                effects::for_each_read(&insn, |r| look.this |= r.is_receiver());
                look.frame &= !matches!(
                    insn.opcode,
                    Opcode::PushContext
                        | Opcode::PopContext
                        | Opcode::CreateMappedArguments
                        | Opcode::CreateUnmappedArguments
                        | Opcode::CreateRestParameter
                );
            }
            _ => return look,
        }
    }
    look.length = Some(length);
    look
}

/// A function that can be in the graph here, as far as its bytecode says it.
pub(super) struct Plan<'r> {
    index: usize,
    req: CompileRequest<'r>,
    cfg: Cfg,
    name: FunctionRef,
    /// The body reads its receiver.
    this: bool,
    /// It gets a frame (rule T12).
    framed: bool,
}

/// What a body gets for the receiver of its call (rule T5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Receiver {
    /// Nothing: it reads none.
    Unread,
    /// The receiver.
    Same,
    /// The receiver below the check that it is an object.
    Checked,
    /// The global object (rule T14).
    Global,
    /// Another value, that only the call makes.
    Other,
}

impl Receiver {
    /// For a function that reads a receiver of the type `ty`.
    fn of(strict: bool, ty: Ty) -> Receiver {
        if strict || ty.is(Ty::RECEIVER) {
            Receiver::Same
        } else if ty.disjoint(Ty::RECEIVER) {
            Receiver::Other
        } else {
            Receiver::Checked
        }
    }
}

/// How the body of inlinee `index` can have `this`, the receiver of the call of `b`; `None` if it is no leaf
/// here for certain.
pub(super) fn receiver(b: &mut Builder<'_>, index: u32, this: NodeId) -> Option<Receiver> {
    let look = can(b, index, false, DEEP).or_else(|| can(b, index, true, DEEP))?;
    let flags = b.req.inlinees.get(index as usize)?.flags;
    if flags & b.req.layout.function.flag_class_constructor != 0 {
        return None;
    }
    let strict = flags & b.req.layout.function.flag_strict != 0;
    let ty = b.ty(b.state_form(this));
    Some(if !look.this {
        Receiver::Unread
    } else {
        Receiver::of(strict, ty)
    })
}

/// The same for the frame of a body, which has a receiver also if the body reads none (rule T14).
pub(super) fn frame_receiver(b: &mut Builder<'_>, index: u32, this: NodeId) -> Option<Receiver> {
    let how = receiver(b, index, this)?;
    if how != Receiver::Unread {
        return Some(how);
    }
    let flags = b.req.inlinees.get(index as usize)?.flags;
    let strict = flags & b.req.layout.function.flag_strict != 0;
    let ty = b.ty(b.state_form(this));
    Some(if !strict && ty.is(Ty::NULLISH) {
        Receiver::Global
    } else {
        Receiver::of(strict, ty)
    })
}

/// What the bytecode of inlinee `index` says; `None` if it is no leaf here for certain, or has no form with a
/// frame if `framed`. It reads at most [`MOST_FRAMED`] instructions, once.
fn can(b: &mut Builder<'_>, index: u32, framed: bool, deep: usize) -> Option<Look> {
    if framed && !b.may_have_frames() {
        return None;
    }
    let (all, index) = (b.req.inlinees, index as usize);
    let inside = b.body.as_ref().map_or(&[][..], |body| &body.inside);
    let leaf = all.get(index)?;
    let self_count = inside.iter().filter(|&&x| x == index).count();
    if self_count >= 3 || (!framed && self_count >= 1) {
        return None;
    }
    let too_deep = inside.len() >= deep;
    let work = &mut b.work;
    if too_deep {
        work.deep = true;
        return None;
    }
    work.known.resize(all.len(), Known::default());
    let known = &mut work.known[index];
    let look = *known
        .look
        .get_or_insert_with(|| look(&b.req.layout.function, leaf));
    let length = look.length?;
    // Allow bounded multi-level framed self-inlining only for very small recursive bodies.
    if (self_count == 1 && length > 28) || (self_count == 2 && length > 20) {
        return None;
    }
    let (fits, lost) = match framed {
        true => (look.frame, known.no_frame),
        false => (length <= MOST, known.lost),
    };
    let most = MOST_IN_ALL - length;
    (fits && lost < TRIES && work.taken <= most && work.lost <= most).then_some(look)
}

/// The plan for inlinee `index`. `None` with no node built, so the caller asks this before its checks.
pub(super) fn plan<'r>(b: &mut Builder<'r>, index: u32, framed: bool) -> Option<Plan<'r>> {
    // A call of one throws.
    let class = b.req.layout.function.flag_class_constructor;
    let leaf = b.req.inlinees.get(index as usize)?;
    if leaf.flags & class != 0 {
        return None;
    }
    plan_of(b, index, framed, DEEP)
}

/// The plan for a construct of inlinee `index`, which can be a class.
pub(super) fn plan_new<'r>(b: &mut Builder<'r>, index: u32) -> Option<Plan<'r>> {
    plan_of(b, index, false, DEEP)
}

/// The plan for inlinee `index`, the field initializer of the class whose constructor `b` builds.
pub(super) fn plan_fields<'r>(b: &mut Builder<'r>, index: u32) -> Option<Plan<'r>> {
    plan_of(b, index, false, DEEP + 1)
}

fn plan_of<'r>(b: &mut Builder<'r>, index: u32, framed: bool, deep: usize) -> Option<Plan<'r>> {
    let look = can(b, index, framed, deep)?;
    let index = index as usize;
    let leaf = b.req.inlinees.get(index)?;
    let req = CompileRequest {
        function: leaf.function,
        bytecode: leaf.bytecode,
        handlers: leaf.handlers,
        constants: leaf.constants,
        slot_kinds: leaf.slot_kinds,
        register_count: leaf.register_count,
        parameter_count: leaf.parameter_count,
        flags: leaf.flags,
        facts: leaf.facts,
        exited: leaf.exited,
        live: leaf.live,
        has_vector: leaf.has_vector,
        osr: None,
        tests: TestControls::OFF,
        ..*b.req
    };
    let Ok(cfg) = cfg::build(&req) else {
        b.work.lose(index, look.length.unwrap_or(MOST), framed);
        return None;
    };
    let name = name(leaf);
    Some(Plan {
        index,
        req,
        cfg,
        name,
        this: look.this,
        framed,
    })
}

impl Work {
    /// Inlinee `index` was no leaf only because a call in it is too deep here. So is the body around it.
    fn forgive(&mut self, index: usize, framed: bool) {
        self.deep = true;
        let known = &mut self.known[index];
        match framed {
            true => known.no_frame -= 1,
            false => known.lost -= 1,
        }
    }

    /// Inlinee `index` was no leaf.
    fn lose(&mut self, index: usize, length: usize, framed: bool) {
        self.lost += length;
        let known = &mut self.known[index];
        match framed {
            true => known.no_frame += 1,
            false => known.lost += 1,
        }
    }
}

/// The body of `plan` in place of the instruction of `b`: the value that it returns. `None`: it is no leaf,
/// and [`Builder::attempt`] around this takes out what is built.
pub(super) fn build(
    b: &mut Builder<'_>,
    plan: &Plan<'_>,
    callee: Option<(Named, Option<NodeId>)>,
    (this, args): (Option<NodeId>, &[NodeId]),
    slot: u32,
) -> Result<Option<NodeId>, Refusal> {
    let (req, cfg) = (&plan.req, &plan.cfg);
    let framed = match (plan.framed, callee) {
        (false, _) => None,
        (true, Some((_, Some(_)))) => match b.frame(req, args.len(), this) {
            Some(f) => Some(f),
            None => return Ok(None),
        },
        (true, _) => return Ok(None),
    };
    let this = this.filter(|_| plan.this);
    // A leaf in a body with a frame.
    let around = b.body.as_ref().is_some_and(|b| b.framed.is_some());
    let (block, bc, state) = (b.block, b.bc(), b.state()?);
    let (slot, mut inside) = match &b.body {
        Some(body) => (body.slot, body.inside.clone()),
        None => (slot, Vec::new()),
    };
    inside.push(plan.index);
    let first = b.g.blocks.len() as u32;
    let flow = Flow::new(req, cfg, &mut b.g, Some((block, bc)))?;
    let own = b.g.blocks.len() as u32;
    let taken = b.work.taken;
    let deep = core::mem::take(&mut b.work.deep);
    let values = b.g.values;
    let sure = matches!(callee, Some((Named::New(..), _))) || b.always();
    let mut body = Builder {
        req,
        cfg,
        g: core::mem::replace(&mut b.g, Graph::new(0, 0, 0, values)),
        env: Env::new(cfg),
        block,
        at: 0,
        state: Some(state),
        memo: core::mem::take(&mut b.memo),
        ended: false,
        shapes: Vec::new(),
        flow,
        hints: &[],
        body: Some(Body {
            bc,
            slot,
            callee: callee.map(|c| c.0),
            function: callee.and_then(|c| c.1),
            framed,
            this,
            args: args.to_vec(),
            ends: Vec::new(),
            inside,
        }),
        after: Vec::new(),
        work: core::mem::take(&mut b.work),
        late: core::mem::take(&mut b.late),
        ints: core::mem::take(&mut b.ints),
        iter: None,
        made: b.made.take(),
        sure,
    };
    let done = body.walk(state);
    (b.g, b.memo, b.block, b.work) = (body.g, body.memo, body.block, body.work);
    (b.late, b.ints, b.made) = (body.late, body.ints, body.made);
    let too_deep = core::mem::replace(&mut b.work.deep, deep);
    // Each refusal of the body says the same: it is no leaf.
    let Ok((v, last)) = done else {
        // The bodies in it go out with it.
        b.work.lost += b.work.taken - taken;
        b.work.taken = taken;
        b.work.lose(plan.index, cfg.insns.len(), plan.framed);
        if too_deep {
            b.work.forgive(plan.index, plan.framed);
        }
        return Ok(None);
    };
    // The bodies in it are above its other blocks, and the block below its returns is the last one.
    b.after.extend(body.after);
    let end = b.g.blocks.len() as u32;
    for range in [first..own, last..end] {
        if !range.is_empty() {
            b.after.push((block, range));
        }
    }
    if !b.in_leaf() {
        b.settle();
    }
    b.work.taken += cfg.insns.len();
    if !plan.framed && !around {
        let copy = b.g.block(block).copy;
        b.g.bodies.push((bc, copy, plan.name));
    }
    b.g.asked.calls += 1;
    Ok(Some(v))
}

/// The body of the one of `arms` that `callee` is, each with its function (rule L7 of `call.rs`). Another function
/// leaves at the check for the last one, or with `known` takes a call behind them: one for each function of that
/// list, and the last one is for any other function too. `bad`: the function whose body did not fit.
pub(super) fn switch(
    b: &mut Builder<'_>,
    callee: NodeId,
    arms: &[(Who, Plan<'_>)],
    (this, args): (NodeId, &[NodeId]),
    (slot, guard, known): (u32, Guard, Option<&[Direct]>),
    bad: &mut Option<Who>,
) -> Result<Option<NodeId>, Refusal> {
    let (from, bc) = (b.block, b.bc());
    let mut ends = Vec::with_capacity(arms.len() + 1);
    let end = |b: &mut Builder<'_>, value| End {
        block: b.block,
        value,
        memo: core::mem::take(&mut b.memo),
        late: core::mem::take(&mut b.late),
    };
    let test = |b: &mut Builder<'_>, who: Who| {
        let is = match who {
            Who::Cell(cell) => Op::Is(cell),
            Who::Function(f) => Op::IsTarget(f),
        };
        let test = b.op(is, &[callee]);
        let (yes, no) = (b.add_block(bc), b.add_block(bc));
        b.g.push(b.block, bc, Op::Branch, &[test]);
        b.g.add_edge(b.block, yes);
        b.g.add_edge(b.block, no);
        b.after.push((b.block, yes.0..no.0 + 1));
        b.block = yes;
        (no, b.memo.clone(), b.late.clone())
    };
    for (i, (who, plan)) in arms.iter().enumerate() {
        let mut callee = callee;
        let mut rest = None;
        if i + 1 == arms.len() && known.is_none() {
            let check = match *who {
                Who::Cell(cell) => Op::CheckIs(cell),
                Who::Function(f) => Op::CheckTarget(f),
            };
            callee = b.check(check, &[callee], guard)?;
        } else {
            rest = Some(test(b, *who));
        }
        let this = (plan.this || plan.framed).then_some(this);
        let named = match *who {
            Who::Cell(cell) => Named::Cell(cell),
            Who::Function(_) => Named::Value(callee),
        };
        let Some(value) = build(b, plan, Some((named, Some(callee))), (this, args), slot)? else {
            *bad = Some(*who);
            return Ok(None);
        };
        let done = end(b, value);
        ends.push(done);
        if let Some(rest) = rest {
            (b.block, b.memo, b.late) = rest;
        }
    }
    if let Some(known) = known {
        for i in 0..known.len().max(1) {
            let rest = (i + 1 < known.len()).then(|| test(b, known[i].who));
            let value = super::call::others(b, known.get(i).copied())?;
            let done = end(b, value);
            ends.push(done);
            if let Some(rest) = rest {
                (b.block, b.memo, b.late) = rest;
            }
        }
    }
    let first = b.g.blocks.len() as u32;
    let v = b.meet(ends)?;
    let end = b.g.blocks.len() as u32;
    if end > first {
        b.after.push((from, first..end));
    }
    Ok(Some(v))
}

/// True if a node of this op can be in a body of `g` (rules T1 to T4). `stored`: an effect came before it.
pub(crate) fn may_be_in_body(g: &Graph, op: Op, stored: bool) -> bool {
    // It has its state and its registers in its cold part, and it runs no JS. An exit below it runs the call
    // again: nothing has the object.
    if matches!(op, Op::NewObject { .. }) {
        return !stored;
    }
    let frame = match op {
        Op::SlotLoad(_) | Op::FrameWord(_) | Op::UnitConst(_) => true,
        // The data register has the feedback of the caller. So the entry is one of another function by its name.
        Op::CheckShape { cell, .. } | Op::CheckGetter { cell, .. } => {
            g.word(cell).is_none_or(|(of, _)| of.is_none())
        }
        _ => false,
    };
    op.safepoint() == Safepoint::None && !frame && !(stored && op.is_guard())
}

/// The blocks of a body with an effect in them or above them (rule T2).
#[derive(Debug, Default)]
struct Effects {
    /// The block of the last node.
    block: Option<BlockId>,
    /// An effect is above the next node.
    above: bool,
    done: Vec<BlockId>,
}

impl Effects {
    /// Takes the node `n`, the next one that was made. True if an effect is above it.
    fn take(&mut self, g: &Graph, n: NodeId) -> bool {
        let node = g.node(n);
        if !node.live {
            return false;
        }
        if self.block != Some(node.block) {
            self.done.extend(self.block.filter(|_| self.above));
            let done = |b: &BlockId| self.done.contains(b);
            self.above = done(&node.block) || g.block(node.block).preds.iter().any(done);
            self.block = Some(node.block);
        }
        let above = self.above;
        self.above |= node.op.is_effect();
        above
    }
}

impl Builder<'_> {
    /// True in a body.
    pub(super) fn in_body(&self) -> bool {
        self.body.is_some()
    }

    /// True in a leaf: a body with no frame.
    pub(super) fn in_leaf(&self) -> bool {
        self.body.as_ref().is_some_and(|b| b.framed.is_none())
    }

    /// True if a body here can have a frame (rule T12): the frame of a leaf is not there, and form N ends a walk
    /// of the frames at the one of the native code.
    fn may_have_frames(&self) -> bool {
        self.req.control == Control::Threaded
            && self.req.layout.runtime.inline_room > 0
            && !self.in_leaf()
    }

    /// The frame of a body of `req` with `count` arguments and the receiver `this` at the call of this instruction;
    /// `None` if there is no room.
    fn frame(
        &mut self,
        req: &CompileRequest<'_>,
        count: usize,
        this: Option<NodeId>,
    ) -> Option<Framed> {
        let this = this?;
        let next = self.cfg.insns.get(self.at + 1)?.offset;
        let (parent, top) = match self.body.as_ref().map(|b| &b.framed) {
            None => (None, self.g.register_count),
            Some(None) => return None,
            Some(Some(f)) => {
                let i = &self.g.inlines[f.index as usize];
                (Some(f.index), i.base + i.registers)
            }
        };
        let base = top + req.parameter_count + 1 + HEADER;
        let room = base + req.register_count - self.g.register_count;
        if room > self.req.layout.runtime.inline_room {
            return None;
        }
        // What the caller needs after the call. In a function with handlers a register can be live there only.
        let mut state = self.own_state().ok()?;
        let (all, at) = (!self.req.handlers.is_empty(), self.at + 1);
        state.regs.retain(|&(r, _)| all || self.cfg.is_live(at, r));
        let below = self.around(state).ok()?.regs;
        self.g.room = self.g.room.max(room);
        self.g.inlines.push(Inline {
            function: req.function,
            parent,
            base,
            registers: req.register_count,
            params: req.parameter_count,
            argc: (count as u32).min(req.parameter_count),
            call: self.cfg.insns[self.at].offset,
            next,
        });
        // The other values that a sloppy function does not get as they are have no frame ([`Receiver`]).
        let sloppy = req.flags & req.layout.function.flag_strict == 0;
        let this = match sloppy && self.ty(self.state_form(this)).is(Ty::NULLISH) {
            true => self.op(Op::Realm(RealmCell::Global), &[]),
            false => this,
        };
        Some(Framed {
            index: self.g.inlines.len() as u32 - 1,
            below,
            this,
        })
    }

    fn inline(&self) -> Option<&Inline> {
        let framed = self.body.as_ref()?.framed.as_ref()?;
        self.g.inlines.get(framed.index as usize)
    }

    /// The register `r` of the instruction as one of the graph.
    pub(super) fn named(&self, r: Register) -> Option<Register> {
        match self.inline() {
            None => Some(r),
            Some(f) => f.name(r),
        }
    }

    /// The registers `run` of the instruction as those of the graph.
    pub(super) fn named_run(&self, run: RegRange) -> Option<RegRange> {
        if run.count == 0 {
            return Some(run);
        }
        // A run of more than one is all locals.
        self.named(run.first).map(|first| RegRange { first, ..run })
    }

    /// `state`, one of the function of the body, as a state of the graph: with the frames around it.
    pub(super) fn around(&self, state: FrameState) -> Result<FrameState, Refusal> {
        let Some(framed) = self.body.as_ref().and_then(|b| b.framed.as_ref()) else {
            return Ok(state);
        };
        let bad = Refusal::Bytecode(self.bc());
        let frame = self.g.inlines[framed.index as usize];
        let mut regs = framed.below.clone();
        for (r, v) in state.regs {
            regs.push((frame.name(r).ok_or(bad)?, v));
        }
        let function = self.body.as_ref().and_then(|b| b.function);
        regs.push((frame.callee(), function.ok_or(bad)?));
        let this = frame.name(Register::RECEIVER).ok_or(bad)?;
        if regs.iter().all(|&(r, _)| r != this) {
            regs.push((this, self.state_form(framed.this)));
        }
        let mut all = FrameState::new(state.bc, state.acc, regs);
        all.inline = Some(framed.index);
        Ok(all)
    }

    /// The name of the word `word` of the feedback of this function for a check: in a body it is the one of the
    /// function of the body.
    pub(super) fn word(&mut self, word: u32) -> Result<u32, Refusal> {
        if self.body.is_none() {
            return Ok(word);
        }
        let of = self.req.function;
        self.g.word_in(of, word).ok_or(Refusal::Bytecode(self.bc()))
    }

    /// Builds with `make`. Where that gives no value, the graph is what it was before: every node, every
    /// block and what is known here. The state of the instruction stays; its generic form has the same.
    pub(super) fn attempt<T>(
        &mut self,
        make: impl FnOnce(&mut Self) -> Result<Option<T>, Refusal>,
    ) -> Result<Option<T>, Refusal> {
        self.state()?;
        let (mark, memo) = (self.g.mark(self.block), self.memo.clone());
        let (block, late) = (self.block, self.late.clone());
        let done = make(self)?;
        if done.is_none() {
            self.g.undo(&mark);
            (self.block, self.memo, self.late) = (block, memo, late);
            let (blocks, nodes) = (self.g.blocks.len() as u32, self.g.nodes.len());
            self.after.retain(|a| a.1.end <= blocks);
            while self.ints.pop_if(|v| v.index() >= nodes).is_some() {}
        }
        Ok(done)
    }

    /// `object.at = value` in a body, where the value is no cell: a store that waits, so that a check below
    /// it can still leave (rule T2).
    pub(super) fn store_late(&mut self, op: Op, object: NodeId, value: NodeId) {
        let (block, bc) = (self.block, self.bc());
        let n = self.g.push(block, bc, op, &[object, value]);
        self.memo.store(&self.g, n);
        self.g.kill(n);
        self.late.push(n);
    }

    /// The stores that wait go into the block, if a node of `op` on `object` can see one of them.
    pub(super) fn see(&mut self, op: Op, object: Option<NodeId>) {
        if self.late.iter().any(|&s| !self.g.keeps(s, op, object)) {
            self.settle();
        }
    }

    /// The stores that wait go into the block.
    pub(super) fn settle(&mut self) {
        let late = core::mem::take(&mut self.late);
        self.put_late(self.block, &late);
    }

    /// A copy of each store of `late` at the end of `block`.
    pub(super) fn put_late(&mut self, block: BlockId, late: &[NodeId]) {
        for &s in late {
            let node = self.g.node(s);
            let (bc, op, ins) = (node.bc, node.op, node.ins.clone());
            let n = self.g.push(block, bc, op, &ins);
            self.g.place_at_end(n, block);
        }
    }

    /// Every block of the body. The value below its returns, and the number of blocks before they meet. `state`:
    /// that of the call, for a leaf.
    fn walk(&mut self, state: FrameId) -> Result<(NodeId, u32), Refusal> {
        let leaf = self.in_leaf();
        let mut seen = self.g.nodes.len();
        let mut effects = Effects::default();
        for i in 0..self.cfg.blocks.len() {
            if !self.open(i)? {
                continue;
            }
            for at in self.cfg.blocks[i].insns.clone() {
                if self.ended {
                    break;
                }
                self.at = at;
                self.state = leaf.then_some(state);
                self.instruction()?;
                if !leaf {
                    effects = Effects::default();
                }
                for n in (seen..self.g.nodes.len()).map(NodeId::at) {
                    let (node, above) = (self.g.node(n), effects.take(&self.g, n));
                    let good = match leaf {
                        true => !node.live || may_be_in_body(&self.g, node.op, above),
                        // Rule T13.
                        false => !(above && node.op.is_guard() && self.runs_again(n)),
                    };
                    if !good {
                        return Err(Refusal::Bytecode(self.bc()));
                    }
                }
                seen = self.g.nodes.len();
            }
            if !self.ended {
                self.jump(0)?;
            }
        }
        let blocks = self.g.blocks.len() as u32;
        let body = self.body.as_mut();
        let ends = body.map_or(Vec::new(), |b| core::mem::take(&mut b.ends));
        Ok((self.meet(ends)?, blocks))
    }

    /// True if the exit of the node `n` goes to the start of this instruction of a body with a frame.
    fn runs_again(&self, n: NodeId) -> bool {
        let own = self.body.as_ref().and_then(|b| b.framed.as_ref());
        let state = self.g.frame_of(n);
        state.is_some_and(|s| s.inline == own.map(|f| f.index) && s.bc == self.bc())
    }

    /// The value below the ends: in the block of the only one, or in a new block that all of them go to.
    fn meet(&mut self, mut ends: Vec<End>) -> Result<NodeId, Refusal> {
        let bc = self.bc();
        if ends.len() < 2 {
            let end = ends.pop().ok_or(Refusal::Bytecode(bc))?;
            (self.block, self.memo, self.late) = (end.block, end.memo, end.late);
            return Ok(end.value);
        }
        self.late.clear();
        let to = self.add_block(bc);
        for e in &ends {
            self.put_late(e.block, &e.late);
            self.g.push(e.block, bc, Op::Jump, &[]);
            self.g.add_edge(e.block, to);
        }
        self.block = to;
        let values: Vec<NodeId> = ends.iter().map(|e| e.value).collect();
        let memos: Vec<&Memo> = ends.iter().map(|e| &e.memo).collect();
        let merged = self.merge_value(values, &memos);
        let mut memos = ends.into_iter().map(|e| e.memo);
        self.memo = memos.next().unwrap_or_default();
        memos.for_each(|m| self.memo.join(&m));
        Ok(match merged {
            Merged::Value(v) => v,
            Merged::Const(bits) => self.constant(bits),
        })
    }
}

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
//! | T1 | A leaf has at most [`MOST`] instructions, no loop, no handler, and is no generator, no async function and no class constructor (a call of one throws). Each instruction has a typed form with no safepoint: no call, no step, no poll, no store that can need the barrier. A function of `Math` that is a node is no call, and neither is another leaf (rule T8) |
//! | T2 | **An exit runs the whole call again.** So no guard comes after an effect on any path. A store waits, therefore: it is in no block until its path meets another one, until a load can see it, or until the outermost body ends. The checks below it in the source are above it in the graph, and an exit there drops it. Rule V3 of `ir::verify` sees a guard that is below an effect, because all nodes have the offset of the call |
//! | T3 | **A leaf can not throw, and nothing can look at its frame.** An exception needs a call of the runtime, and a node with no safepoint makes none (rule V10). Where the function would throw, a guard leaves before it, and T0 makes the call: the stack of the error has the frame of the callee. The only other thing that T0 does and the graph does not is the check of the stack depth at the call |
//! | T4 | The words of the frame are those of the caller. So a leaf does not read its own function, `new.target`, the constants of its unit (strings and BigInts) or its arguments object. Its context is the one that its function was made in, which is in the cell that the check of the callee knows: [`Op::ContextOf`]. A getter and a setter have no such row |
//! | T5 | **`this` is the receiver as it is.** That is what a strict function gets, and what a sloppy one gets if the receiver is an object. So a sloppy body that reads `this` has an object: one that a check above says to be one, or one below a new [`Op::CheckObject`]. A sloppy function makes a new object of a number, a boolean or a string, and takes the global object of its realm for `undefined` and `null`: with such a receiver the call is a call. In a getter and in a setter `this` is the object below the check of its shape |
//! | T6 | A missing argument is `undefined`; one more is not read |
//! | T7 | A body that breaks a rule leaves no node: `Builder::attempt` takes all of them out, and the call is a call |
//! | T8 | A leaf may call leaves: their bodies go into its body, with its offset, its slot and its state. At most [`DEEP`] bodies are in each other, and no function is in itself, so a function that calls itself is no leaf. If the outer body is no leaf, the inner ones go out with it |
//! | T9 | The feedback is that of the callee (its facts, its rows, its exited slots); an exit counts at the slot of the call. Two exits there end the whole speculation at the call |
//! | T10 | All bodies of one function have at most [`MOST_IN_ALL`] instructions together, the first ones of the walk. The bodies that turn out to be no leaf have a bound of the same size, and a callee that is no leaf [`TRIES`] times is not tried again. Each call after a bound stays a call. What the bytecode of a callee says is read once. So the graph, and the time for it, grow by a bound and not with the number of the calls |
//! | T11 | **A `throw` is an exit.** It ends its path with [`Op::Exit`], and T0 makes the call. The exits count at the slot of the call, so an error that is common ends the speculation there (rule T9). No other instruction is an exit, also none whose site has no record: that does not say that T0 never ran it. A named property of a number and a global that is not there have none after any number of runs (`facts_export.rs` of the VM), and an exit for them leaves in every run |

use core::ops::Range;

use ep9_bytecode::{Instructions, Opcode};
use ep9_facts::FunctionRef;

use super::Builder;
use super::env::Env;
use super::flow::{Flow, Merged};
use super::memo::Memo;
use crate::cfg::{self, Cfg};
use crate::effects;
use crate::ir::{BlockId, FrameId, Graph, Guard, NodeId, Op, Safepoint, Ty};
use crate::request::{CompileRequest, FunctionFacts, Inlinee, Refusal, TestControls};

/// The most instructions of a leaf.
pub const MOST: usize = 48;
/// The most instructions of all bodies of a function, and of all those that turned out to be no leaf.
pub const MOST_IN_ALL: usize = 600;
/// A callee that was no leaf this often is not tried again. Once is not enough: the values at that one call
/// can be the reason.
pub const TRIES: u32 = 2;
/// The most bodies in each other.
pub const DEEP: usize = 3;

/// The place of a body: the call that it stands for.
#[derive(Debug)]
pub(super) struct Body {
    /// The offset of the call.
    pub bc: u32,
    /// The feedback slot of the call.
    pub slot: u32,
    /// The function, an index of [`LiveIds::holders`](crate::request::LiveIds::holders); `None` if no row
    /// names it.
    pub callee: Option<u32>,
    /// The receiver; `None` if the body may not read it (rule T5).
    pub this: Option<NodeId>,
    /// The arguments.
    pub args: Vec<NodeId>,
    /// Each `return`.
    pub ends: Vec<End>,
    /// The inlinees of this body and of the bodies around it (rule T8).
    pub inside: Vec<usize>,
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
    /// By inlinee: what is known about it.
    known: Vec<Known>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Known {
    /// `None`: nobody asked.
    look: Option<Look>,
    /// How often it was no leaf.
    lost: u32,
}

/// What the bytecode of a function says without its blocks.
#[derive(Clone, Copy, Debug)]
struct Look {
    /// Its instructions; `None` for a function that is no leaf (rule T1).
    length: Option<usize>,
    /// An instruction reads the receiver.
    this: bool,
}

/// Reads at most [`MOST`] instructions of `leaf` and one more.
fn look(f: &FunctionFacts, leaf: &Inlinee<'_>) -> Look {
    let never = f.flag_generator | f.flag_async | f.flag_async_generator | f.flag_class_constructor;
    let mut look = Look {
        length: None,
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
            Ok(insn) if length <= MOST && insn.opcode != Opcode::JumpLoop => {
                effects::for_each_read(&insn, |r| look.this |= r.is_receiver());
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
    /// Another value, that only the call makes.
    Other,
}

/// How the body of inlinee `index` can have `this`, the receiver of the call of `b`; `None` if it is no leaf
/// here for certain.
pub(super) fn receiver(b: &mut Builder<'_>, index: u32, this: NodeId) -> Option<Receiver> {
    let look = can(b, index)?;
    let flags = b.req.inlinees.get(index as usize)?.flags;
    let strict = flags & b.req.layout.function.flag_strict != 0;
    let ty = b.ty(b.state_form(this));
    Some(if !look.this {
        Receiver::Unread
    } else if strict || ty.is(Ty::RECEIVER) {
        Receiver::Same
    } else if ty.disjoint(Ty::RECEIVER) {
        Receiver::Other
    } else {
        Receiver::Checked
    })
}

/// What the bytecode of inlinee `index` says; `None` if it is no leaf here for certain. It reads at most
/// [`MOST`] instructions, once.
fn can(b: &mut Builder<'_>, index: u32) -> Option<Look> {
    let (all, index) = (b.req.inlinees, index as usize);
    let inside = b.body.as_ref().map_or(&[][..], |body| &body.inside);
    let leaf = all.get(index)?;
    // A function in itself is no leaf by the rule of the depth too. This one keeps the time for it low.
    if inside.len() == DEEP || inside.contains(&index) {
        return None;
    }
    let work = &mut b.work;
    work.known.resize(all.len(), Known::default());
    let known = &mut work.known[index];
    let look = *known
        .look
        .get_or_insert_with(|| look(&b.req.layout.function, leaf));
    let most = MOST_IN_ALL - look.length?;
    (known.lost < TRIES && work.taken <= most && work.lost <= most).then_some(look)
}

/// The plan for inlinee `index`. `None` with no node built, so the caller asks this before its checks.
pub(super) fn plan<'r>(b: &mut Builder<'r>, index: u32) -> Option<Plan<'r>> {
    let look = can(b, index)?;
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
        live: Some(leaf.live),
        osr: None,
        tests: TestControls::OFF,
        ..*b.req
    };
    let Ok(cfg) = cfg::build(&req) else {
        b.work.lose(index, look.length.unwrap_or(MOST));
        return None;
    };
    let name = name(leaf);
    Some(Plan {
        index,
        req,
        cfg,
        name,
        this: look.this,
    })
}

impl Work {
    /// Inlinee `index` was no leaf.
    fn lose(&mut self, index: usize, length: usize) {
        self.lost += length;
        self.known[index].lost += 1;
    }
}

/// The body of `plan` in place of the instruction of `b`: the value that it returns. `None`: it is no leaf,
/// and [`Builder::attempt`] around this takes out what is built.
pub(super) fn build(
    b: &mut Builder<'_>,
    plan: &Plan<'_>,
    callee: Option<u32>,
    (this, args): (Option<NodeId>, &[NodeId]),
    slot: u32,
) -> Result<Option<NodeId>, Refusal> {
    let (req, cfg) = (&plan.req, &plan.cfg);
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
    let values = b.g.values;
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
            callee,
            this,
            args: args.to_vec(),
            ends: Vec::new(),
            inside,
        }),
        after: Vec::new(),
        work: core::mem::take(&mut b.work),
        late: core::mem::take(&mut b.late),
        ints: core::mem::take(&mut b.ints),
    };
    let done = body.leaf(state);
    (b.g, b.memo, b.block, b.work) = (body.g, body.memo, body.block, body.work);
    (b.late, b.ints) = (body.late, body.ints);
    // Each refusal of the body says the same: it is no leaf.
    let Ok((v, last)) = done else {
        // The bodies in it go out with it.
        b.work.lost += b.work.taken - taken;
        b.work.taken = taken;
        b.work.lose(plan.index, cfg.insns.len());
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
    if b.body.is_none() {
        b.settle();
    }
    b.work.taken += cfg.insns.len();
    let copy = b.g.block(block).copy;
    b.g.bodies.push((bc, copy, plan.name));
    b.g.asked.calls += 1;
    Ok(Some(v))
}

/// The body of the one of `arms` that `callee` is, each with the cell of its function (rule L7 of `call.rs`).
/// Another function leaves at the check for the last one.
pub(super) fn switch(
    b: &mut Builder<'_>,
    callee: NodeId,
    arms: &[(u32, Plan<'_>)],
    (this, args): (NodeId, &[NodeId]),
    slot: u32,
    guard: Guard,
) -> Result<Option<NodeId>, Refusal> {
    let (from, bc) = (b.block, b.bc());
    let mut ends = Vec::with_capacity(arms.len());
    for (i, (cell, plan)) in arms.iter().enumerate() {
        let mut rest = None;
        if i + 1 == arms.len() {
            b.check(Op::CheckIs(*cell), &[callee], guard)?;
        } else {
            let test = b.op(Op::Is(*cell), &[callee]);
            let (yes, no) = (b.add_block(bc), b.add_block(bc));
            b.g.push(b.block, bc, Op::Branch, &[test]);
            b.g.add_edge(b.block, yes);
            b.g.add_edge(b.block, no);
            b.after.push((b.block, yes.0..no.0 + 1));
            b.block = yes;
            rest = Some((no, b.memo.clone(), b.late.clone()));
        }
        let this = plan.this.then_some(this);
        let Some(value) = build(b, plan, Some(*cell), (this, args), slot)? else {
            return Ok(None);
        };
        ends.push(End {
            block: b.block,
            value,
            memo: core::mem::take(&mut b.memo),
            late: core::mem::take(&mut b.late),
        });
        if let Some(rest) = rest {
            (b.block, b.memo, b.late) = rest;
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

/// True if a node of this op can be in a body (rules T1 to T4). `stored`: an effect came before it.
pub(crate) fn may_be_in_body(op: Op, stored: bool) -> bool {
    let frame = matches!(
        op,
        Op::SlotLoad(_) | Op::FrameWord(_) | Op::UnitConst(_) | Op::CheckShape { .. }
    );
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
    /// Takes the node `n`, the next one that was made. False if it can not be in a body at its place.
    fn take(&mut self, g: &Graph, n: NodeId) -> bool {
        let node = g.node(n);
        if !node.live {
            return true;
        }
        if self.block != Some(node.block) {
            self.done.extend(self.block.filter(|_| self.above));
            let done = |b: &BlockId| self.done.contains(b);
            self.above = done(&node.block) || g.block(node.block).preds.iter().any(done);
            self.block = Some(node.block);
        }
        let good = may_be_in_body(node.op, self.above);
        self.above |= node.op.is_effect();
        good
    }
}

impl Builder<'_> {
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

    /// Every block of the body. The value below its returns, and the number of blocks before they meet.
    fn leaf(&mut self, state: FrameId) -> Result<(NodeId, u32), Refusal> {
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
                self.state = Some(state);
                self.instruction()?;
                for n in seen..self.g.nodes.len() {
                    if !effects.take(&self.g, NodeId::at(n)) {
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

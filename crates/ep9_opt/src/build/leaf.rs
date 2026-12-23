//! The body of a small function in the place of its call: a function that a call site always calls, a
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
//! | T1 | A leaf has at most [`MOST`] instructions, no loop, no handler, and is no generator, no async function and no class constructor (a call of one throws). Each instruction has a typed form with no safepoint: no call, no step, no poll, no store that can need the barrier. A function of `Math` that is a node is no call |
//! | T2 | **An exit runs the whole call again.** So no guard comes after an effect: every check of the body is above its first store on each path. Rule V3 of `ir::verify` sees it, because all nodes have the offset of the call |
//! | T3 | **A leaf can not throw, and nothing can look at its frame.** An exception needs a call of the runtime, and a node with no safepoint makes none (rule V10). Where the function would throw, a guard leaves before it, and T0 makes the call: the stack of the error has the frame of the callee. The only other thing that T0 does and the graph does not is the check of the stack depth at the call |
//! | T4 | The words of the frame are those of the caller. So a leaf does not read its own function, `new.target`, its context, the constants of its unit (strings and BigInts) or its arguments object |
//! | T5 | `this` is not read in a call: a sloppy function makes an object of its receiver. In a getter and in a setter it is the object below the check of its shape, and an object stays what it is |
//! | T6 | A missing argument is `undefined`; one more is not read |
//! | T7 | A body that breaks a rule leaves no node: `Builder::attempt` takes all of them out, and the call is a call |
//! | T8 | No leaf goes into a leaf. So a function that calls itself is no leaf, and the size is bounded |
//! | T9 | The feedback is that of the callee (its facts, its rows, its exited slots); an exit counts at the slot of the call. Two exits there end the whole speculation at the call |
//! | T10 | All bodies of one function have at most [`MOST_IN_ALL`] instructions together, the first ones of the walk. The bodies that turn out to be no leaf have a bound of the same size, and a callee that is no leaf [`TRIES`] times is not tried again. Each call after a bound stays a call. What the bytecode of a callee says is read once. So the graph, and the time for it, grow by a bound and not with the number of the calls |

use core::ops::Range;

use ep9_bytecode::{Instructions, Opcode};
use ep9_facts::FunctionRef;

use super::Builder;
use super::env::Env;
use super::flow::{Flow, Merged};
use super::memo::Memo;
use crate::cfg::{self, Cfg};
use crate::effects;
use crate::ir::{BlockId, FrameId, Graph, NodeId, Op, Safepoint};
use crate::request::{CompileRequest, FunctionFacts, Inlinee, Refusal, TestControls};

/// The most instructions of a leaf.
pub const MOST: usize = 30;
/// The most instructions of all bodies of a function, and of all those that turned out to be no leaf.
pub const MOST_IN_ALL: usize = 600;
/// A callee that was no leaf this often is not tried again. Once is not enough: the values at that one call
/// can be the reason.
pub const TRIES: u32 = 2;

/// The place of a body: the call that it stands for.
#[derive(Debug)]
pub(super) struct Body {
    /// The offset of the call.
    pub bc: u32,
    /// The feedback slot of the call.
    pub slot: u32,
    /// The receiver; `None` if the body may not read it (rule T5).
    pub this: Option<NodeId>,
    /// The arguments.
    pub args: Vec<NodeId>,
    /// Each `return`.
    pub ends: Vec<End>,
}

/// A `return` of a body.
#[derive(Debug)]
pub(super) struct End {
    pub block: BlockId,
    pub value: NodeId,
    pub memo: Memo,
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
}

/// The plan for inlinee `index`. `this`: the body may read its receiver. `None` with no node built, so the
/// caller asks this before its checks.
pub(super) fn plan<'r>(b: &mut Builder<'r>, index: u32, this: bool) -> Option<Plan<'r>> {
    if b.body.is_some() {
        return None;
    }
    let (all, index) = (b.req.inlinees, index as usize);
    let leaf = all.get(index)?;
    let work = &mut b.work;
    work.known.resize(all.len(), Known::default());
    let known = &mut work.known[index];
    let look = *known
        .look
        .get_or_insert_with(|| look(&b.req.layout.function, leaf));
    let length = look.length?;
    let most = MOST_IN_ALL - length;
    if look.this && !this || known.lost == TRIES || work.taken > most || work.lost > most {
        return None;
    }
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
        tests: TestControls::OFF,
        ..*b.req
    };
    let Ok(cfg) = cfg::build(&req) else {
        b.work.lose(index, length);
        return None;
    };
    let name = name(leaf);
    Some(Plan {
        index,
        req,
        cfg,
        name,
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
    this: Option<NodeId>,
    args: &[NodeId],
    slot: u32,
) -> Result<Option<NodeId>, Refusal> {
    let (req, cfg) = (&plan.req, &plan.cfg);
    let (block, bc, state) = (b.block, b.bc(), b.state()?);
    let first = b.g.blocks.len() as u32;
    let flow = Flow::new(req, cfg, &mut b.g, Some((block, bc)))?;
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
            this,
            args: args.to_vec(),
            ends: Vec::new(),
        }),
        after: Vec::new(),
        work: Work::default(),
    };
    let done = body.leaf(state);
    (b.g, b.memo, b.block) = (body.g, body.memo, body.block);
    // Each refusal of the body says the same: it is no leaf.
    let Ok(v) = done else {
        b.work.lose(plan.index, cfg.insns.len());
        return Ok(None);
    };
    let end = b.g.blocks.len() as u32;
    if end > first {
        b.after.push((block, first..end));
    }
    b.work.taken += cfg.insns.len();
    b.g.bodies.push((bc, plan.name));
    b.g.asked.calls += 1;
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

impl Builder<'_> {
    /// Builds with `make`. Where that gives no value, the graph is what it was before: every node, every
    /// block and what is known here. The state of the instruction stays; its generic form has the same.
    pub(super) fn attempt<T>(
        &mut self,
        make: impl FnOnce(&mut Self) -> Result<Option<T>, Refusal>,
    ) -> Result<Option<T>, Refusal> {
        self.state()?;
        let (mark, memo) = (self.g.mark(self.block), self.memo.clone());
        let block = self.block;
        let done = make(self)?;
        if done.is_none() {
            self.g.undo(&mark);
            (self.block, self.memo) = (block, memo);
            let blocks = self.g.blocks.len() as u32;
            self.after.retain(|a| a.1.end <= blocks);
        }
        Ok(done)
    }

    /// Every block of the body, and the value below its returns.
    fn leaf(&mut self, state: FrameId) -> Result<NodeId, Refusal> {
        let mut seen = self.g.nodes.len();
        let mut stored = false;
        for i in 0..self.cfg.blocks.len() {
            if !self.open(i)? {
                continue;
            }
            for at in self.cfg.blocks[i].insns.clone() {
                self.at = at;
                self.state = Some(state);
                self.instruction()?;
                // The nodes come in the order of the blocks, so a node below a store comes after it.
                for n in &self.g.nodes[seen..] {
                    if !may_be_in_body(n.op, stored) {
                        return Err(Refusal::Bytecode(self.bc()));
                    }
                    stored |= n.op.is_effect();
                }
                seen = self.g.nodes.len();
            }
            if !self.ended {
                self.jump(0)?;
            }
        }
        self.returned()
    }

    /// The value below the returns: in the block of the only one, or in a new block that all of them go to.
    fn returned(&mut self) -> Result<NodeId, Refusal> {
        let bc = self.bc();
        let body = self.body.as_mut().ok_or(Refusal::Bytecode(bc))?;
        let mut ends = core::mem::take(&mut body.ends);
        if ends.len() < 2 {
            let end = ends.pop().ok_or(Refusal::Bytecode(bc))?;
            (self.block, self.memo) = (end.block, end.memo);
            return Ok(end.value);
        }
        let to = self.g.add_block(bc);
        for e in &ends {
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

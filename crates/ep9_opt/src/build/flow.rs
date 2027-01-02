//! The blocks of the graph: which there are, how they join, and the loops.
//!
//! ```text
//!  bytecode                    graph, in the order of the code
//!
//!  P ──┬─> T                   P ──> split ──┐
//!  Q ──┘   (a loop header)     Q ────────────┴─> door ──> T <── back edges
//!
//!  split   for an edge from a block with 2 successors to a block with 2 predecessors
//!  door    the pre-header: only if T is a loop header and has no predecessor that can be it
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | W1 | All blocks are made first, so their index order is the order of the code. A block that no path reaches (a conditional jump on a constant) stays empty and goes away at the end |
//! | W2 | The order of the edges into a block is the order of the phi inputs. The pre-header is the first predecessor of a loop header |
//! | W3 | A merge makes a phi only where two edges have different JS values. A loop header gets a phi for each live register that an instruction between the header and its last back edge writes |
//! | W4 | A phi takes the narrowest form of the value that the edge knows. The phi of a merge gets the form that holds all of them ([`repr::join`]) |
//! | W6 | The blocks of a body (`leaf.rs`) are made in the middle of the work, so they come after all others. At the end each of them gets its place right after the block of its call: every edge but a back edge goes to a later block again. A body in a body has its blocks between the first ones and the last one of the outer body, so a call can have more than one range |
//! | W7 | A `SwitchOnSmi` (each `finally`, and so each `for..of`) on an int32 is a chain of compares, in the order of its cases. On a constant it is a jump, and a case that no path reaches has no code: this is the way out of a `for..of` that has no `break` and no `return` |
//! | W8 | The stores of a body that wait (rule T2 of `leaf.rs`) go over an edge with the memo. Where another path comes in too, they go into the block of the edge |
//! | W5 | The form and the type of a loop phi are not known before the body is built: it is `Tagged`, and until [`Graph::settle`] its type is `TOP`. `learn.rs` can give it a form for a second round, with a check of its first value above the loop |

use crate::cfg::Cfg;
use crate::effects::{self, Fallback};
use crate::ir::{BlockId, Cond, FrameState, Graph, JsValue, NodeId, Op, RegRange, Repr, Trust, Ty};
use crate::pass::{forms, repr};
use crate::request::{CompileRequest, Refusal};

use super::env::Env;
use super::learn::Hint;
use super::memo::Memo;
use super::{Builder, Done};

/// An edge into a block: what holds at its end.
#[derive(Debug)]
struct Edge {
    env: Env,
    memo: Memo,
    /// The stores of a body that wait ([`Builder::settle`]).
    late: Vec<NodeId>,
}

/// A phi of a loop header.
#[derive(Debug)]
struct LoopPhi {
    /// The dense index of its register.
    register: usize,
    phi: NodeId,
    /// One input for each edge that is built.
    ins: Vec<NodeId>,
}

/// The graph blocks of one bytecode block.
#[derive(Debug, Default)]
struct Place {
    /// The block; `None` if the bytecode block is not compiled.
    block: Option<BlockId>,
    /// The pre-header, if it is a block of its own.
    door: Option<BlockId>,
    /// The blocks of the split edges: predecessor, its successor number, the block.
    splits: Vec<(usize, usize, BlockId)>,
    /// The edges from above, into the door or the block.
    edges: Vec<Edge>,
    phis: Vec<LoopPhi>,
    /// The end of the last block that goes back here: an index of [`Cfg::insns`]. 0 for no loop.
    last: usize,
}

/// What a register holds below a merge.
pub(super) enum Merged {
    /// This node, which may be a new phi.
    Value(NodeId),
    /// This constant: a node of it comes below the phis of the block.
    Const(u64),
}

/// The state of the control flow.
#[derive(Debug, Default)]
pub struct Flow {
    /// By bytecode block.
    places: Vec<Place>,
    /// The bytecode block that is built.
    pub(super) at: usize,
    /// What each instruction writes.
    writes: Vec<RegRange>,
}

/// The narrowest form of `v` that `memo` knows: its int32, its double, its boolean, or `v`.
pub fn form(g: &Graph, memo: &Memo, v: NodeId) -> NodeId {
    if g.node(v).repr != Repr::Tagged || g.const_value(v).is_some() {
        return v;
    }
    [Op::CheckInt32, Op::CheckNumber, Op::CheckBool]
        .into_iter()
        .find_map(|op| memo.find(g, op, &[v]))
        .or_else(|| {
            let v = memo.find(g, Op::CheckNotHole, &[v])?;
            Some(form(g, memo, v))
        })
        .unwrap_or(v)
}

impl Flow {
    /// The blocks of `cfg` in `g`. `inside`: they are the blocks of a body; its first block is this one,
    /// which is there, and the others have this offset.
    pub(super) fn new(
        req: &CompileRequest<'_>,
        cfg: &Cfg,
        g: &mut Graph,
        inside: Option<(BlockId, u32)>,
    ) -> Result<Flow, Refusal> {
        let mut flow = Flow {
            places: Vec::with_capacity(cfg.blocks.len()),
            at: 0,
            writes: Vec::with_capacity(cfg.insns.len()),
        };
        for x in &cfg.insns {
            let insn = crate::cfg::decode(req, x.offset)?;
            flow.writes.push(effects::writes(&insn));
        }
        // A body is in the copy that its call is in.
        let copy = inside.map(|(first, _)| g.block(first).copy);
        for (t, block) in cfg.blocks.iter().enumerate() {
            let mut place = Place::default();
            let bc = inside.map_or(block.start, |i| i.1);
            if !block.compiled {
                flow.places.push(place);
                continue;
            }
            // The edges from above, in the order in which they are built.
            let mut above = Vec::new();
            let mut last = t;
            for &p in block.preds.iter().filter(|&&p| p < t) {
                // A jump to the next instruction gives two edges from one block.
                if core::mem::replace(&mut last, p) == p {
                    continue;
                }
                let succs = &cfg.blocks[p].succs;
                for k in (0..succs.len()).filter(|&k| succs[k] == t) {
                    above.push((p, k, succs.len() > 1));
                }
            }
            if above.len() > 1 {
                for &(p, k, two) in &above {
                    if two {
                        place.splits.push((p, k, g.add_block(bc)));
                    }
                }
            }
            if block.loop_header && !matches!(above[..], [(_, _, false)]) {
                place.door = Some(g.add_block(bc));
            }
            let own = match inside {
                Some((first, _)) if t == 0 => first,
                _ => g.add_block(bc),
            };
            g.blocks[own.index()].copy = copy.unwrap_or(block.copy);
            place.block = Some(own);
            let back = block.preds.iter().filter(|&&p| p >= t);
            place.last = back.map(|&p| cfg.blocks[p].insns.end).max().unwrap_or(0);
            flow.places.push(place);
        }
        Ok(flow)
    }
}

impl<'a> Builder<'a> {
    /// The builder with every block and no node.
    pub(super) fn start(
        req: &'a CompileRequest<'a>,
        cfg: &'a Cfg,
        hints: &'a [Hint],
    ) -> Result<Self, Refusal> {
        let mut g = Graph::new(
            req.function,
            req.parameter_count,
            req.register_count,
            req.layout.values,
        );
        g.osr = req.osr.is_some();
        let flow = Flow::new(req, cfg, &mut g, None)?;
        Ok(Builder {
            req,
            cfg,
            env: Env::new(cfg),
            block: BlockId(0),
            at: 0,
            state: None,
            memo: Memo::default(),
            ended: false,
            shapes: Vec::new(),
            hints,
            g,
            flow,
            body: None,
            after: Vec::new(),
            work: Default::default(),
            late: Vec::new(),
            ints: Vec::new(),
            iter: None,
            made: None,
            sure: true,
        })
    }

    /// Starts the bytecode block `t`. False if no path reaches it.
    pub(super) fn open(&mut self, t: usize) -> Result<bool, Refusal> {
        self.flow.at = t;
        self.at = self.cfg.blocks[t].insns.start;
        self.state = None;
        self.ended = false;
        let place = &mut self.flow.places[t];
        let Some(block) = place.block else {
            return Ok(false);
        };
        let (door, last) = (place.door, place.last);
        let edges = core::mem::take(&mut place.edges);
        if t > 0 && edges.is_empty() {
            return Ok(false);
        }
        self.block = door.unwrap_or(block);
        if t == 0 {
            self.enter_function();
        } else {
            self.merge(edges)?;
        }
        if door.is_some() {
            let bc = self.bc();
            self.g.push(self.block, bc, Op::Jump, &[]);
            self.g.add_edge(self.block, block);
            self.block = block;
        }
        if self.cfg.blocks[t].loop_header {
            self.enter_loop(last)?;
        }
        Ok(true)
    }

    /// A new block beside the one that is built, in the same copy of it.
    pub(super) fn add_block(&mut self, bc: u32) -> BlockId {
        let copy = self.g.block(self.block).copy;
        let to = self.g.add_block(bc);
        self.g.blocks[to.index()].copy = copy;
        to
    }

    /// The frame that the VM made: the arguments, and `undefined` in each local. For a body the arguments
    /// are values of the caller (rules T5 and T6 of `leaf.rs`). For a frame that is in a loop: the live
    /// registers, which have any value.
    fn enter_function(&mut self) {
        let undefined = self.g.values.undefined;
        if let Some(body) = &self.body {
            let (this, args) = (body.this, body.args.clone());
            let none = self.constant(undefined);
            for x in 0..self.cfg.acc() {
                let v = match self.cfg.register(x) {
                    Some(r) if r.is_receiver() => this,
                    Some(r) => {
                        let k = r.parameter_index();
                        let given = k.and_then(|k| args.get(k as usize).copied());
                        Some(given.unwrap_or(none))
                    }
                    None => None,
                };
                self.env.put(x, v);
            }
            return;
        }
        for x in 0..self.cfg.acc() {
            let Some(r) = self.cfg.register(x) else {
                continue;
            };
            if self.g.osr {
                let live = self.cfg.is_live(self.at, r);
                let v = live.then(|| self.op(Op::SlotLoad(r), &[]));
                self.env.put(x, v);
                continue;
            }
            let op = match r.local_index() {
                Some(_) => Op::Const(undefined),
                None => Op::Param(r),
            };
            let v = self.op(op, &[]);
            self.env.put(x, Some(v));
        }
    }

    /// The values and the memo below `edges` (rule W3).
    fn merge(&mut self, mut edges: Vec<Edge>) -> Result<(), Refusal> {
        if edges.len() == 1
            && let Some(e) = edges.pop()
        {
            (self.env, self.memo, self.late) = (e.env, e.memo, e.late);
            return Ok(());
        }
        let bad = Refusal::Bytecode(self.bc());
        self.late.clear();
        let mut env = Env::new(self.cfg);
        let mut later = Vec::new();
        for x in self.live() {
            let mut ins = Vec::with_capacity(edges.len());
            for e in &edges {
                ins.push(e.env.at(x).ok_or(bad)?);
            }
            let memos: Vec<&Memo> = edges.iter().map(|e| &e.memo).collect();
            match self.merge_value(ins, &memos) {
                Merged::Value(v) => env.put(x, Some(v)),
                // Phis are the first nodes of the block, so a constant comes after them.
                Merged::Const(bits) => later.push((x, bits)),
            }
        }
        let mut edges = edges.into_iter();
        let mut memo = edges.next().map(|e| e.memo).unwrap_or_default();
        edges.for_each(|e| memo.join(&e.memo));
        (self.env, self.memo) = (env, memo);
        for (x, bits) in later {
            let v = self.constant(bits);
            self.env.put(x, Some(v));
        }
        Ok(())
    }

    /// The value below a merge that is `ins` on its edges, and `memos` what each edge knows (rules W3 and
    /// W4).
    pub(super) fn merge_value(&mut self, mut ins: Vec<NodeId>, memos: &[&Memo]) -> Merged {
        let first = ins[0];
        if ins.iter().all(|&v| v == first) {
            return Merged::Value(first);
        }
        let js = self.g.js(first);
        if ins.iter().all(|&v| self.g.js(v) == js) {
            match js {
                JsValue::Node(n) => return Merged::Value(n),
                JsValue::Const(bits) => return Merged::Const(bits),
                // No node of this number is on each way in.
                JsValue::Uint32(_) => {}
            }
        }
        for (v, memo) in ins.iter_mut().zip(memos) {
            *v = form(&self.g, memo, *v);
        }
        let form = ins
            .iter()
            .fold(None, |f, &v| repr::join(f, repr::form_of(&self.g, &[], v)));
        let bc = self.bc();
        let phi = self.g.push(self.block, bc, Op::Phi, &ins);
        self.g.node_mut(phi).repr = form.unwrap_or(Repr::Tagged);
        Merged::Value(phi)
    }

    /// The dense indexes that are live before the instruction.
    fn live(&self) -> Vec<usize> {
        let acc = self.cfg.acc();
        let regs = (0..acc).filter(|&x| {
            let r = self.cfg.register(x);
            r.is_some_and(|r| self.cfg.is_live(self.at, r))
        });
        let last = self.cfg.acc_is_live(self.at).then_some(acc);
        regs.chain(last).collect()
    }

    /// The phis of a loop header, and its entry state. The loop ends before instruction `last`.
    fn enter_loop(&mut self, last: usize) -> Result<(), Refusal> {
        let (cfg, bc) = (self.cfg, self.bc());
        let bad = Refusal::Bytecode(bc);
        let mut written = vec![false; cfg.acc()];
        for w in &self.flow.writes[self.at..last] {
            for x in w.iter().filter_map(|r| cfg.index(r)) {
                written[x] = true;
            }
        }
        let calls = cfg.insns[self.at..last]
            .iter()
            .any(|x| x.fallback == Fallback::Call);
        let before = self.current_state()?;
        let at = (bc, self.g.block(self.block).copy);
        let mut phis = Vec::new();
        for x in self.live() {
            // A back edge leaves no accumulator, so no loop starts with one.
            if !*written.get(x).ok_or(bad)? {
                continue;
            }
            let v = self.env.at(x).ok_or(bad)?;
            let mut v = form(&self.g, &self.memo, v);
            let hints = self.hints;
            let hint = hints
                .iter()
                .find(|h| (h.header, h.copy) == at && Some(h.register) == cfg.register(x));
            if let Some(h) = hint {
                v = self.first_value(v, h, &before);
            }
            let phi = self.g.push(self.block, bc, Op::Phi, &[]);
            let form = hint.map_or(Repr::Tagged, |h| h.form);
            let node = self.g.node_mut(phi);
            node.repr = form;
            node.trust = Trust::Unknown;
            node.ty = match form {
                Repr::Int32 => Ty::INT32,
                Repr::Float64 => Ty::NUMBER,
                Repr::Bool => Ty::BOOL,
                _ => Ty::TOP,
            };
            self.env.put(x, Some(phi));
            phis.push(LoopPhi {
                register: x,
                phi,
                ins: vec![v],
            });
        }
        self.flow.places[self.flow.at].phis = phis;
        self.memo.enter_loop(&self.g, calls);
        let entry: FrameState = self.env.state(cfg, self.at)?;
        let entry = self.g.add_frame(entry);
        self.g.blocks[self.block.index()].entry = Some(entry);
        Ok(())
    }

    /// The first value `v` of a loop phi with a hint: a check of it at the end of the pre-header, if it
    /// does not have the form for certain. `before` is the state at the entry of the loop.
    fn first_value(&mut self, v: NodeId, hint: &Hint, before: &FrameState) -> NodeId {
        if forms::has_form(&self.g, v, hint.form) {
            return v;
        }
        let op = match hint.form {
            Repr::Int32 => Op::CheckInt32,
            _ => Op::CheckNumber,
        };
        let (Some(guard), Repr::Tagged) = (hint.guard, self.g.node(v).repr) else {
            // It has no change of form: the round breaks (rule N3 of `learn.rs`).
            return v;
        };
        let header = self.block;
        let pre = self.g.block(header).preds[0];
        let bc = self.g.block(header).bc;
        let state = self.g.add_frame(before.clone());
        let n = self.g.push_guard(pre, bc, op, &[v], state, guard);
        self.g.place_at_end(n, pre);
        self.memo.add(&self.g, op, &[v], n);
        n
    }

    /// Ends the block with a jump to successor `k` of the bytecode block.
    pub fn jump(&mut self, k: usize) -> Result<(), Refusal> {
        let bc = self.bc();
        self.g.push(self.block, bc, Op::Jump, &[]);
        self.ended = true;
        self.link(k)
    }

    /// Ends the block with a branch on the boolean `c`: to successor `yes` of the bytecode block if it
    /// is true, else to `no`.
    pub fn branch(&mut self, c: NodeId, yes: usize, no: usize) -> Result<(), Refusal> {
        let bc = self.bc();
        self.g.push(self.block, bc, Op::Branch, &[c]);
        self.ended = true;
        self.link(yes)?;
        self.link(no)
    }

    /// Rule W7: the switch of the bytecode block on the accumulator. Successor 0 is the next instruction, and
    /// the others are the cases.
    pub(super) fn switch(&mut self) -> Result<Done, Refusal> {
        let insn = self.insn()?;
        let cases = self.cfg.blocks[self.flow.at].succs.len().saturating_sub(1);
        let v = self.acc()?;
        let Some(v) = self.known_int32(v) else {
            return Ok(Done::Generic);
        };
        let base = i64::from(insn.signed(1));
        if let Some(bits) = self.g.const_value(v) {
            let k = usize::try_from(i64::from(bits as u32 as i32) - base).ok();
            let k = k.filter(|&k| k < cases);
            self.jump(k.map_or(0, |k| k + 1))?;
            return Ok(Done::Typed);
        }
        let (from, first) = (self.block, self.g.blocks.len() as u32);
        let bc = self.bc();
        for k in 0..cases {
            let Ok(case) = i32::try_from(base + k as i64) else {
                break;
            };
            let case = self.int(case);
            let is = self.op(Op::CompareInt32(Cond::Eq), &[v, case]);
            self.g.push(self.block, bc, Op::Branch, &[is]);
            self.link(k + 1)?;
            let next = self.add_block(bc);
            self.g.add_edge(self.block, next);
            self.block = next;
        }
        self.jump(0)?;
        self.after.push((from, first..self.g.blocks.len() as u32));
        Ok(Done::Typed)
    }

    /// The edge from the block, which has its terminator, to successor `k` of the bytecode block.
    pub(super) fn link(&mut self, k: usize) -> Result<(), Refusal> {
        let bad = Refusal::Bytecode(self.bc());
        let p = self.flow.at;
        let t = *self.cfg.blocks[p].succs.get(k).ok_or(bad)?;
        let place = &mut self.flow.places[t];
        let block = place.block.ok_or(bad)?;
        if t <= p {
            self.g.add_edge(self.block, block);
            for phi in &mut place.phis {
                let v = self.env.at(phi.register).ok_or(bad)?;
                phi.ins.push(form(&self.g, &self.memo, v));
            }
            return Ok(());
        }
        let mut from = self.block;
        if let Some(&(_, _, split)) = place.splits.iter().find(|s| (s.0, s.1) == (p, k)) {
            self.g.add_edge(from, split);
            let bc = self.g.block(split).bc;
            self.g.push(split, bc, Op::Jump, &[]);
            from = split;
        }
        self.g.add_edge(from, place.door.unwrap_or(block));
        // A path that meets another one has its stores above that.
        let mut late = self.late.clone();
        if self.cfg.blocks[t].preds.len() > 1 {
            self.put_late(from, &core::mem::take(&mut late));
        }
        self.flow.places[t].edges.push(Edge {
            env: self.env.clone(),
            memo: self.memo.clone(),
            late,
        });
        Ok(())
    }

    /// The phi inputs of the loops, then the forms and the types.
    pub(super) fn finish(mut self) -> Result<Graph, Refusal> {
        for place in &self.flow.places {
            for phi in &place.phis {
                self.g.set_ins(phi.phi, &phi.ins);
            }
            // The body never came back: it is no loop.
            if let Some(b) = place.block
                && self.g.block(b).preds.len() < 2
            {
                self.g.blocks[b.index()].entry = None;
            }
        }
        let mut g = self.g;
        // Rule W6.
        forms::insert_blocks(&mut g, &self.after);
        forms::drop_empty_blocks(&mut g);
        forms::drop_phis(&mut g);
        forms::fold(&mut g);
        forms::convert(&mut g)?;
        g.settle();
        Ok(g)
    }
}

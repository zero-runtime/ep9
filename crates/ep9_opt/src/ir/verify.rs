//! The rules of a good graph. `compile` runs them after `build` and after the passes. A broken rule
//! is `Refusal::Verify`, never a panic: the function stays in its lower tier.
//!
//! | Rule | Text |
//! |---|---|
//! | V1 | A value is made on every path to its use: the maker is above the use in the block, or its block dominates the block of the use. For a phi the use is at the end of the predecessor; for a frame value it is at the guard or the safepoint |
//! | V2 | A phi has one input for each predecessor, and phis come first in a block |
//! | V3 | A guard runs before the first effect of its instruction. After an effect of the instruction at `e`, no state may send T0 to an instruction at or before `e`, until a back edge starts the next round of a loop. A state is never after its node. An exit in a body with a frame goes on in the body, which the builder looks at (rule T13 of `build/leaf.rs`). A new object has its state for a collection only: its cold part runs no JS and comes back, so T0 never goes on there, and the rule does not ask it |
//! | V4 | No cell in the graph: a [`Op::Const`] is an immediate Value, and so is a handler |
//! | V5 | A value that is live across a JS call is a constant node or is in the registers of the frame state of the call. The result of a guard of a constant is no constant node |
//! | V6 | No [`Repr::Raw`] value is live across a safepoint |
//! | V7 | A type is narrow only for a reason: `ty` holds each type that the op and its inputs give, `trust` is not stronger, and each guard has the policy `Deopt` |
//! | V8 | A guard at the end of a pre-header with the state of the loop header has the values of the loop entry ([`Graph::entry_from`]): for each register, the input that the phi of the header takes from the pre-header |
//! | V9 | A field is read or written only below a check that its object has it, with no node between that ends the check ([`Graph::keeps`]): [`Op::CheckShape`], [`Op::CheckShapes`], [`Op::CheckValid`] for a holder, or the [`Op::AddField`] or the [`Op::NewObject`] that gave the object its shape. An [`Op::InitField`] comes below its [`Op::NewObject`] with no safepoint between. The object of the op is the node of that check. An [`Op::AddField`] needs the check of exactly its shape, and that shape is in [`Graph::loose`] |
//! | V10 | A node of a body ([`Graph::bodies`], in the same copy of its block) is no safepoint and reads no word of the frame, of the FunctionInfo or of the feedback: an exit is the only way out of it, and the frame there is that of the caller before the call |
//! | V11 | The claim of a loop phi ([`Graph::claims`]) holds: each input is inside it, with all claims taken as true (rule R2 of `ir/range.rs`) |
//! | V12 | An int32 operation without a check ([`super::Int32Op::AddIn`] and the others) can not fail that check, by the ranges of its inputs. A product with no test for -0 can not be -0, or no use of it can tell -0 from 0 ([`super::range::sees_zero`]) |
//! | V13 | An element op that is `inside` has an index that is not negative and that a compare above it puts below the length of the same array. No node on a way between that length and the op can change the length of an array |
//! | V14 | A view op reads the [`Op::ViewData`] of a view below the [`Op::CheckView`] of its type, and its index is a [`Op::CheckIndex`] by the [`Op::ViewLength`] of the same view, or it is `inside` (rule V13). No node between the address or that length and the op can change them ([`Graph::keeps`]) |
//! | V15 | A budget in a register is the phi of a loop header: the [`Op::BudgetLoad`] of the way in and the [`Op::BudgetPoll`] of the one back edge. The loop has no other safepoint but the slow arm of a store. Each guard in it has the phi in its state, and each way out starts with the [`Op::BudgetStore`] of the phi. No other node reads one of the 3 |
//! | V16 | An int32 operation that gives the low 32 bits only ([`super::Int32Op::low`]) follows the rules L1 to L3 of `ir/low.rs`: no use and no state reads more of it, and the exact result has a size of at most 2^53 |
//! | shape | Rules G2 to G5 of the graph, edges that agree at both ends, one terminator at the end |
//! | form | The number and the forms of the inputs, and the form of the result, are those of the op |
//! | state | A guard and a safepoint have a state; no other node has. A loop header may have one too ([`super::Block::entry`]): its values are the phis of the header, or are made above it. The state follows rules F1 to F3. The accumulator that a safepoint takes is the one of its state |
//! | slot | A `SlotLoad(r)` is below the step that wrote `r`, in its block, with no safepoint between; or it is in the entry block of code for a frame that is in a loop, above each safepoint |
//! | alloc | The result of `regalloc` (checked by `regalloc::verify`, not here) |

use core::fmt;

use super::analysis::{Analysis, Liveness};
use super::frame::{FrameState, frame_order};
use super::low::{not_exact, not_low};
use super::range::{Ranges, sees_zero};
use super::ty::Ty;
use super::{BlockId, Graph, IdSet, Int32Op, JsValue, NodeId, Op, Repr, Safepoint, Stores, Takes};
use crate::request::Policy;

/// A rule of the graph or of the allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Rule {
    /// V1.
    Dominance,
    /// V2.
    Phi,
    /// V3.
    GuardPlace,
    /// V4.
    CellConst,
    /// V5.
    CallHome,
    /// V6.
    RawLive,
    /// V7.
    Narrow,
    /// V8.
    Hoist,
    /// V9.
    Known,
    /// V10.
    Body,
    /// V11.
    Claim,
    /// V12.
    Inside,
    /// V13.
    Bounds,
    /// V14.
    View,
    /// V15.
    Budget,
    /// V16.
    Low,
    /// The control flow.
    Shape,
    /// The inputs and the result of an op.
    Form,
    /// The frame states.
    State,
    /// The slot loads.
    Slot,
    /// The registers and the slots of the allocation.
    Alloc,
}

/// One broken rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Broken {
    /// The rule.
    pub rule: Rule,
    /// The block.
    pub block: BlockId,
    /// The node, if the rule is about one.
    pub node: Option<NodeId>,
    /// What is wrong.
    pub text: String,
}

impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} at {}", self.rule, self.block)?;
        if let Some(n) = self.node {
            write!(f, " {n}")?;
        }
        write!(f, ": {}", self.text)
    }
}

/// The first broken rule of `g`.
pub fn verify(g: &Graph) -> Result<(), Broken> {
    match verify_all(g).into_iter().next() {
        Some(b) => Err(b),
        None => Ok(()),
    }
}

/// Every broken rule of `g`. The checks that need good edges, or good inputs, run only when those
/// are good.
pub fn verify_all(g: &Graph) -> Vec<Broken> {
    let mut v = Verifier {
        g,
        out: Vec::new(),
        at: Vec::new(),
    };
    v.ids();
    if !v.out.is_empty() {
        return v.out;
    }
    v.edges();
    if !v.out.is_empty() {
        return v.out;
    }
    let a = Analysis::new(g);
    v.order(&a);
    if !v.out.is_empty() {
        return v.out;
    }
    v.nodes();
    v.states();
    v.entries(&a);
    v.dominance(&a);
    v.slots();
    if v.out.is_empty() {
        v.effects(&a);
        v.hoisted(&a);
        v.known(&a);
        v.ranges(&a);
        v.budgets(&a);
    }
    let l = Liveness::new(g);
    v.liveness(&l);
    v.out
}

struct Verifier<'a> {
    g: &'a Graph,
    out: Vec<Broken>,
    /// The place of each node in its block; `usize::MAX` for a node in no block.
    at: Vec<usize>,
}

impl Verifier<'_> {
    /// The store `n` can write into the cell of its [`Op::Elements`]: a cell of Values of any kind takes only an
    /// int32 as it is.
    fn takes_cell(&self, n: NodeId) -> bool {
        let g = self.g;
        let node = g.node(n);
        let (Some(&value), Some(&cell)) = (node.ins.get(2), node.ins.get(3)) else {
            return false;
        };
        let Op::Elements { kinds } = g.node(cell).op else {
            return false;
        };
        match Stores::of(kinds) {
            Some(Stores::Doubles) => true,
            Some(Stores::Values) => g.node(value).repr == Repr::Int32,
            _ => false,
        }
    }

    fn bad(&mut self, rule: Rule, block: BlockId, node: Option<NodeId>, text: impl Into<String>) {
        self.out.push(Broken {
            rule,
            block,
            node,
            text: text.into(),
        });
    }

    /// Every id is in its table, and each live node is in its block once.
    fn ids(&mut self) {
        let g = self.g;
        self.at = vec![usize::MAX; g.nodes.len()];
        if g.blocks.is_empty() {
            self.bad(Rule::Shape, BlockId(0), None, "no block");
            return;
        }
        for b in g.block_ids() {
            for e in g.block(b).preds.iter().chain(&g.block(b).succs) {
                if e.index() >= g.blocks.len() {
                    self.bad(Rule::Shape, b, None, format!("an edge with {e}"));
                }
            }
            for (i, &n) in g.block(b).nodes.iter().enumerate() {
                if n.index() >= g.nodes.len() {
                    self.bad(Rule::Shape, b, Some(n), "not in the arena");
                    continue;
                }
                if g.node(n).block != b || !g.node(n).live || self.at[n.index()] != usize::MAX {
                    self.bad(Rule::Shape, b, Some(n), "in a block that is not its own");
                }
                self.at[n.index()] = i;
            }
        }
        for b in g.block_ids() {
            if let Some(f) = g.block(b).entry {
                match g.frames.get(f.index()) {
                    None => self.bad(Rule::State, b, None, format!("no state {f}")),
                    Some(s) => {
                        for v in s.values() {
                            if self.at.get(v.index()).is_none_or(|&i| i == usize::MAX) {
                                self.bad(Rule::State, b, None, format!("{f} has dead {v}"));
                            }
                        }
                    }
                }
            }
            for &n in &g.block(b).nodes {
                let Some(node) = g.nodes.get(n.index()) else {
                    continue;
                };
                if let Some(f) = node.frame
                    && f.index() >= g.frames.len()
                {
                    self.bad(Rule::State, b, Some(n), format!("no state {f}"));
                    continue;
                }
                for v in g.uses(n) {
                    if self.at.get(v.index()).is_none_or(|&i| i == usize::MAX) {
                        self.bad(Rule::Dominance, b, Some(n), format!("uses dead {v}"));
                    }
                }
            }
        }
    }

    /// The edges agree at both ends, and each block has one terminator with its successors.
    fn edges(&mut self) {
        let g = self.g;
        for b in g.block_ids() {
            let block = g.block(b);
            for &s in &block.succs {
                let there = g.block(s).preds.iter().filter(|&&p| p == b).count();
                let here = block.succs.iter().filter(|&&t| t == s).count();
                if there != here {
                    self.bad(Rule::Shape, b, None, format!("{s} does not have the edge"));
                }
            }
            for &p in &block.preds {
                if !g.block(p).succs.contains(&b) {
                    self.bad(Rule::Shape, b, None, format!("{p} does not have the edge"));
                }
            }
            let last = block.nodes.last().map(|&n| g.node(n).op);
            match last.and_then(|op| op.successors()) {
                Some(n) if n == block.succs.len() => {}
                Some(_) => self.bad(Rule::Shape, b, None, "a wrong number of successors"),
                None => self.bad(Rule::Shape, b, None, "no terminator at the end"),
            }
            for &n in block.nodes.iter().rev().skip(1) {
                if g.node(n).op.is_terminator() {
                    self.bad(Rule::Shape, b, Some(n), "a terminator inside the block");
                }
            }
        }
        if !g.block(BlockId(0)).preds.is_empty() {
            self.bad(Rule::Shape, BlockId(0), None, "an edge to the entry");
        }
    }

    /// Rules G2 to G5.
    fn order(&mut self, a: &Analysis) {
        let g = self.g;
        for b in g.block_ids() {
            let block = g.block(b);
            if !a.reached(b) {
                self.bad(Rule::Shape, b, None, "no path from the entry");
                continue;
            }
            for &s in &block.succs {
                if s <= b && !a.is_back_edge(b, s) {
                    self.bad(Rule::Shape, b, None, format!("{s} is not a later block"));
                }
                if block.succs.len() > 1 && g.block(s).preds.len() > 1 {
                    self.bad(Rule::Shape, b, None, format!("a critical edge to {s}"));
                }
            }
            let phis = block
                .nodes
                .first()
                .is_some_and(|&n| g.node(n).op == Op::Phi);
            for &p in &block.preds {
                let last = g.block(p).nodes.last().map(|&n| g.node(n).op);
                if phis && last != Some(Op::Jump) {
                    self.bad(Rule::Shape, b, None, format!("{p} does not end in Jump"));
                }
            }
        }
        for l in &a.loops {
            if l.preheader.is_none() {
                self.bad(Rule::Shape, l.header, None, "a loop with no pre-header");
            }
        }
    }

    /// V2, V4, V7 and the form of each node.
    fn nodes(&mut self) {
        let g = self.g;
        for b in g.block_ids() {
            let mut phis = true;
            for &n in &g.block(b).nodes {
                let node = g.node(n);
                if node.op == Op::Phi {
                    if !phis {
                        self.bad(Rule::Phi, b, Some(n), "a phi below another node");
                    }
                    if node.ins.len() != g.block(b).preds.len() {
                        self.bad(Rule::Phi, b, Some(n), "not one input for each predecessor");
                    }
                } else {
                    phis = false;
                }
                let (min, max) = node.op.arity();
                if node.ins.len() < min || node.ins.len() > max {
                    self.bad(Rule::Form, b, Some(n), "a wrong number of inputs");
                }
                if !node.op.gives(node.repr) {
                    self.bad(
                        Rule::Form,
                        b,
                        Some(n),
                        format!("gives {}", node.repr.name()),
                    );
                }
                for (i, &v) in node.ins.iter().enumerate() {
                    let r = g.node(v).repr;
                    let ok = match node.op.takes(i) {
                        Takes::Is(want) => r == want,
                        Takes::Number => {
                            matches!(r, Repr::Tagged | Repr::Int32 | Repr::Float64)
                        }
                        Takes::Same => r == node.repr,
                    };
                    if !ok {
                        let text = format!("input {i} ({v}) is {}", r.name());
                        self.bad(Rule::Form, b, Some(n), text);
                    }
                    if matches!(
                        node.op,
                        Op::StoreField { barrier: false, .. }
                            | Op::StoreCases { barrier: false, .. }
                            | Op::StoreContextSlot { barrier: false, .. }
                    ) && i == 1
                        && r == Repr::Tagged
                        && !g.node(v).ty.disjoint(Ty::CELL)
                    {
                        self.bad(Rule::Form, b, Some(n), format!("{v} needs the barrier"));
                    }
                    let elements = matches!(node.op, Op::LoadElement { .. }) && i == 2
                        || matches!(node.op, Op::StoreElement { .. } | Op::StorePackedDouble)
                            && i == 3;
                    let store = matches!(node.op, Op::StoreElement { .. });
                    if matches!(g.node(v).op, Op::Elements { .. }) != elements
                        || store && elements && !self.takes_cell(n)
                    {
                        self.bad(Rule::Form, b, Some(n), format!("input {i} ({v})"));
                    }
                    if matches!(node.op, Op::StorePackedDouble)
                        && i == 3
                        && !matches!(
                            g.node(v).op,
                            Op::Elements { kinds }
                                if kinds == ep9_facts::ElementsKindSet::of(ep9_facts::ElementsKind::PackedDouble)
                        )
                    {
                        self.bad(Rule::Form, b, Some(n), format!("input {i} ({v})"));
                    }
                    let data = matches!(node.op, Op::LoadView { .. } | Op::StoreView { .. })
                        && i == 0
                        || matches!(node.op, Op::ViewSlice { .. }) && i == 0;
                    let is_data = matches!(g.node(v).op, Op::ViewData)
                        || (matches!(node.op, Op::LoadView { .. } | Op::StoreView { .. })
                            && matches!(g.node(v).op, Op::ViewSlice { .. }));
                    if is_data != data {
                        self.bad(Rule::Form, b, Some(n), format!("input {i} ({v})"));
                    }
                    if matches!(node.op, Op::ModMagic) && i == 2 && g.node(v).op != Op::DivMagic {
                        self.bad(Rule::Form, b, Some(n), format!("input {i} ({v})"));
                    }
                    if g.node(v).op == Op::DivMagic && !(matches!(node.op, Op::ModMagic) && i == 2)
                    {
                        self.bad(Rule::Form, b, Some(n), format!("input {i} ({v})"));
                    }
                    if matches!(node.op, Op::GrowElement { .. })
                        && i == 0
                        && g.node(v).op != Op::CheckGrows
                    {
                        self.bad(Rule::Form, b, Some(n), format!("{v} may not grow"));
                    }
                    if matches!(node.op, Op::ViewLength | Op::ViewData)
                        && !matches!(g.node(v).op, Op::CheckView(_))
                    {
                        self.bad(Rule::View, b, Some(n), format!("{v} is no view"));
                    }
                }
                // A call at the offset of a body is the one behind the bodies (rule L7 of `build/call.rs`).
                // The loads of a loop entry have the offset of the header, whose first instruction can have a body.
                let entry = g.osr && b == BlockId(0);
                let at = (node.bc, g.block(b).copy);
                if !entry
                    && g.bodies.iter().any(|&(bc, copy, _)| (bc, copy) == at)
                    && !(node.op == Op::CallAny && self.is_behind_bodies(b))
                    && !self.has_own_frame(n)
                    && !crate::build::leaf::may_be_in_body(g, node.op, false)
                {
                    self.bad(Rule::Body, b, Some(n), "not in a body");
                }
                match node.op {
                    Op::Const(v) if g.values.is_cell(v) => {
                        self.bad(Rule::CellConst, b, Some(n), format!("{v:#x} is a cell"));
                    }
                    Op::CheckGetter { cell, .. } if cell.index() >= g.cells.len() => {
                        self.bad(Rule::Form, b, Some(n), "a cell not in its table");
                    }
                    Op::CheckShape {
                        cell,
                        shapes,
                        handler,
                    } => {
                        if !g.values.is_int32(handler) {
                            self.bad(Rule::CellConst, b, Some(n), "a handler that is a cell");
                        }
                        let end = shapes.first as usize + shapes.len as usize;
                        if cell.index() >= g.cells.len() || shapes.len == 0 || end > g.shapes.len()
                        {
                            self.bad(Rule::Form, b, Some(n), "a cell or a shape not in its table");
                        }
                    }
                    _ => {
                        if let Some(text) = tables(g, node.op) {
                            self.bad(Rule::Form, b, Some(n), text);
                        }
                    }
                }
                match (node.op.is_guard(), &node.guard) {
                    (true, Some(gd)) if gd.policy == Policy::Deopt => {}
                    (false, None) => {}
                    (true, Some(_)) => {
                        self.bad(Rule::Narrow, b, Some(n), "a check that does not leave");
                    }
                    _ => self.bad(
                        Rule::Narrow,
                        b,
                        Some(n),
                        "a guard with no reason, or no guard",
                    ),
                }
                if !g.ty_of(n).is(node.ty) {
                    let text = format!("type {} but the inputs give {}", node.ty, g.ty_of(n));
                    self.bad(Rule::Narrow, b, Some(n), text);
                }
                if node.trust.rank() < g.trust_of(n).rank() {
                    let text = format!(
                        "{} but the inputs give {}",
                        node.trust.name(),
                        g.trust_of(n).name()
                    );
                    self.bad(Rule::Narrow, b, Some(n), text);
                }
            }
        }
    }

    /// The states: F1 to F3, and the accumulator of a safepoint.
    fn states(&mut self) {
        let g = self.g;
        for b in g.block_ids() {
            for &n in &g.block(b).nodes {
                let op = g.node(n).op;
                let wants = op.is_guard() || op.safepoint() != Safepoint::None;
                let Some(state) = g.frame_of(n) else {
                    if wants {
                        self.bad(Rule::State, b, Some(n), "no state");
                    }
                    continue;
                };
                if !wants {
                    self.bad(Rule::State, b, Some(n), "a state that nothing reads");
                }
                let sorted = state
                    .regs
                    .windows(2)
                    .all(|w| frame_order(w[0].0) < frame_order(w[1].0));
                let inside = state.regs.iter().all(|&(r, _)| {
                    r.is_receiver()
                        || r.local_index()
                            .is_some_and(|i| i < g.register_count + g.room)
                        || r.parameter_index().is_some_and(|k| k < g.parameter_count)
                });
                if !sorted || !inside {
                    self.bad(Rule::State, b, Some(n), "registers out of order or range");
                }
                if !state.objects.is_empty() {
                    let quiet = crate::pass::sink::is_quiet(op);
                    let all = || state.objects.iter().flat_map(|o| &o.to);
                    let once = |to: &Option<ep9_bytecode::Register>| {
                        let free = match *to {
                            Some(r) => state.get(r).is_none(),
                            None => state.acc.is_none(),
                        };
                        free && all().filter(|t| *t == to).count() == 1
                    };
                    if !quiet || !all().all(once) || state.objects.iter().any(|o| o.to.is_empty()) {
                        self.bad(Rule::State, b, Some(n), "an object that no exit can make");
                    }
                }
                if state.inline.is_some_and(|i| i as usize >= g.inlines.len()) {
                    self.bad(Rule::State, b, Some(n), "an inline frame not in its table");
                }
                for v in state.values() {
                    if !g.may_be_in_state(v) {
                        self.bad(Rule::State, b, Some(n), format!("{v} is no JS value"));
                    }
                }
                if matches!(
                    op,
                    Op::Step { .. } | Op::StepBranch { .. } | Op::LeaveT0 | Op::CallAny
                ) {
                    let input = g.node(n).ins.first().map(|&v| g.js(v));
                    if input != state.acc.map(|v| g.js(v)) {
                        self.bad(
                            Rule::State,
                            b,
                            Some(n),
                            "the accumulator is not the state's",
                        );
                    }
                    if g.root_bc(state) != g.node(n).bc {
                        self.bad(Rule::State, b, Some(n), "the state of another instruction");
                    }
                }
            }
        }
    }

    /// The entry states of the loop headers.
    fn entries(&mut self, a: &Analysis) {
        let g = self.g;
        for b in g.block_ids() {
            let Some(f) = g.block(b).entry else { continue };
            let state = g.frame(f);
            if a.loop_at(b).is_none() || state.bc != g.block(b).bc {
                self.bad(Rule::State, b, None, format!("{f} is no state of a loop"));
            }
            for v in state.values() {
                let node = g.node(v);
                let ok = if node.block == b {
                    node.op == Op::Phi
                } else {
                    a.dominates(node.block, b)
                };
                if !ok || !g.may_be_in_state(v) {
                    self.bad(
                        Rule::State,
                        b,
                        None,
                        format!("{v} is no value of the entry"),
                    );
                }
            }
        }
    }

    /// V1.
    fn dominance(&mut self, a: &Analysis) {
        let g = self.g;
        for b in g.block_ids() {
            for &n in &g.block(b).nodes {
                let node = g.node(n);
                if node.op == Op::Phi {
                    for (&p, &v) in g.block(b).preds.iter().zip(node.ins.iter()) {
                        if !a.dominates(g.node(v).block, p) {
                            let text = format!("{v} is not made on the path from {p}");
                            self.bad(Rule::Dominance, b, Some(n), text);
                        }
                    }
                    continue;
                }
                for v in g.uses(n) {
                    let from = g.node(v).block;
                    let ok = if from == b {
                        self.at[v.index()] < self.at[n.index()]
                    } else {
                        a.dominates(from, b)
                    };
                    if !ok {
                        let text = format!("{v} is not made on every path");
                        self.bad(Rule::Dominance, b, Some(n), text);
                    }
                }
            }
        }
    }

    /// The slot rule.
    fn slots(&mut self) {
        let g = self.g;
        for b in g.block_ids() {
            let mut step = None;
            // The entry of a graph for a frame that is in a loop reads the slots as they are.
            let mut entry = g.osr && b.index() == 0;
            for &n in &g.block(b).nodes {
                entry &= g.node(n).op.safepoint() == Safepoint::None;
                match g.node(n).op {
                    Op::Step { writes, .. } => step = Some(writes),
                    Op::SlotLoad(_) if entry => {}
                    Op::SlotLoad(r) => {
                        if !step.is_some_and(|w| w.contains(r)) {
                            let text = format!("no step above it wrote {r}");
                            self.bad(Rule::Slot, b, Some(n), text);
                        }
                    }
                    op if op.safepoint() != Safepoint::None => step = None,
                    _ => {}
                }
            }
        }
    }

    /// V3. `floor` is one past the offset of the last effect on any path to a point: no state there
    /// may be before it. A back edge starts again at the header.
    fn effects(&mut self, a: &Analysis) {
        let g = self.g;
        let mut out = vec![0u32; g.blocks.len()];
        for b in g.block_ids() {
            let mut floor = 0;
            for &p in &g.block(b).preds {
                // The next round of a loop, whose header can be a copy (rule L2 of `cfg.rs`).
                let again = a.is_back_edge(p, b) || g.osr && g.block(b).bc < g.block(p).bc;
                if !again {
                    floor = floor.max(out[p.index()]);
                }
            }
            // A check above a loop has the state of its header. In the code for a frame that is in a loop the
            // block can be the end of a round, and the header starts the next one: no effect comes after the
            // check, and those before it are done in T0 too.
            let last = g
                .block(b)
                .nodes
                .iter()
                .rposition(|&n| g.node(n).op.is_effect());
            let next = a.preheader_of(b).map(|l| g.block(l.header).bc);
            let next = next.filter(|&bc| g.osr && bc < g.block(b).bc);
            for (i, &n) in g.block(b).nodes.iter().enumerate() {
                let node = g.node(n);
                // The exit of a body with a frame does not run the call again. A new object has no exit.
                let leaves = !matches!(node.op, Op::NewObject { .. });
                let state = g.frame_of(n).filter(|s| s.inline.is_none() && leaves);
                if let Some(state) = state {
                    let round = next == Some(state.bc) && last.is_none_or(|e| e < i);
                    if state.bc < floor && !round {
                        let text = format!(
                            "T0 would go on at {}, but an effect of {} is done",
                            state.bc,
                            floor - 1
                        );
                        self.bad(Rule::GuardPlace, b, Some(n), text);
                    }
                    let ahead = a
                        .preheader_of(b)
                        .is_some_and(|l| g.block(l.header).bc == state.bc);
                    if state.bc > node.bc && !ahead {
                        self.bad(Rule::GuardPlace, b, Some(n), "a state after its node");
                    }
                }
                if node.op.is_effect() {
                    floor = floor.max(node.bc + 1);
                }
            }
            out[b.index()] = floor;
        }
    }

    /// V8.
    fn hoisted(&mut self, a: &Analysis) {
        let g = self.g;
        for l in &a.loops {
            let Some(pre) = l.preheader else { continue };
            let header = g.block(l.header);
            let want = g.entry_from(l.header, pre);
            for &n in &g.block(pre).nodes {
                // The offset in the state of a body with a frame is one of another function. No body has a loop.
                let here = |s: &&FrameState| s.inline.is_none() && s.bc == header.bc;
                let Some(state) = g.frame_of(n).filter(here) else {
                    continue;
                };
                let Some(want) = &want else {
                    self.bad(Rule::Hoist, pre, Some(n), "the loop has no entry state");
                    continue;
                };
                for &(r, v) in &state.regs {
                    let Some(w) = want.get(r) else { continue };
                    if g.js(w) != g.js(v) {
                        let text = format!("{r} is {v}, but the loop starts with {w}");
                        self.bad(Rule::Hoist, pre, Some(n), text);
                    }
                }
                for &(r, _) in &want.regs {
                    if state.get(r).is_none() {
                        let text = format!("{r} is live at the loop, but not in the state");
                        self.bad(Rule::Hoist, pre, Some(n), text);
                    }
                }
            }
        }
    }

    /// The node is of a body with a frame: another function of the same call can have a leaf.
    fn has_own_frame(&self, n: NodeId) -> bool {
        let g = self.g;
        match g.node(n).op {
            Op::SlotLoad(r) => {
                let at = r.local_index();
                (g.inlines.iter()).any(|i| at.is_some_and(|at| at >= i.words().start))
            }
            _ => g.frame_of(n).is_some_and(|s| s.inline.is_some()),
        }
    }

    /// The way to `b` is that of a callee that is none of the functions with a body.
    fn is_behind_bodies(&self, b: BlockId) -> bool {
        let g = self.g;
        let [p] = g.block(b).preds[..] else {
            return false;
        };
        let test = g.block(p).nodes.last().map(|&n| g.node(n));
        test.filter(|t| t.op == Op::Branch)
            .and_then(|t| t.ins.first())
            .is_some_and(|&v| matches!(g.node(v).op, Op::Is(_) | Op::IsTarget(_)))
    }

    /// V9 and V14. The walk is that of [`super::Known`], but with every check and by its node.
    fn known(&mut self, a: &Analysis) {
        let g = self.g;
        let uses = |op: Op| {
            matches!(
                op,
                Op::LoadField { .. }
                    | Op::LoadSlotsField { .. }
                    | Op::StoreField { .. }
                    | Op::InitField { .. }
                    | Op::AddField { .. }
                    | Op::LoadView { .. }
                    | Op::StoreView { .. }
                    | Op::ViewSlice { .. }
            )
        };
        if !g.order().any(|n| uses(g.node(n).op)) {
            return;
        }
        let writers = g.loop_writers(a);
        let mut out: Vec<Vec<(NodeId, Op)>> = vec![Vec::new(); g.blocks.len()];
        for b in g.block_ids() {
            let mut above = g.block(b).preds.iter().filter(|&&p| !a.is_back_edge(p, b));
            let mut held = above.next().map_or(Vec::new(), |p| out[p.index()].clone());
            for p in above {
                held.retain(|h| out[p.index()].contains(h));
            }
            if let Some((_, w)) = writers.iter().find(|w| w.0 == b) {
                held.retain(|h| w.iter().all(|&by| g.keeps(by, h.1, None)));
            }
            // The object whose fields can get their first values.
            let mut new = None;
            for &n in &g.block(b).nodes {
                let node = g.node(n);
                let object = node.ins.first().copied();
                match node.op {
                    Op::NewObject { .. } => new = Some(n),
                    Op::InitField { .. } if object != new => {
                        self.bad(Rule::Known, b, Some(n), "the object is not new");
                    }
                    op if op.safepoint() != Safepoint::None => new = None,
                    _ => {}
                }
                if uses(node.op) {
                    let mut checks = held.iter().filter(|h| Some(h.0) == object);
                    let good = match node.op {
                        Op::AddField { from, .. } => {
                            let loose = |id: &u32| g.loose.contains(id);
                            checks.any(|h| h.1 == Op::CheckShapes(from))
                                && g.ids_of(from).iter().all(loose)
                        }
                        _ => checks.next().is_some(),
                    };
                    match node.op {
                        Op::ViewSlice { ty } => {
                            let ok = object.is_some_and(|d| {
                                g.node(d).op == Op::ViewData
                                    && g.node(d)
                                        .ins
                                        .first()
                                        .is_some_and(|&v| g.node(v).op == Op::CheckView(Some(ty)))
                            });
                            if !good || !ok {
                                self.bad(Rule::View, b, Some(n), "bad view slice");
                            }
                        }
                        Op::LoadView { ty, inside } | Op::StoreView { ty, inside } => {
                            let holds = |n: NodeId| held.iter().any(|h| h.0 == n);
                            if !good || !is_view(g, n, ty, inside, holds) {
                                let text = "nothing says that the element is in the bytes";
                                self.bad(Rule::View, b, Some(n), text);
                            }
                        }
                        _ if !good => {
                            let text = "no check says that the object has the field";
                            self.bad(Rule::Known, b, Some(n), text);
                        }
                        _ => {}
                    }
                }
                if node.op.is_effect() {
                    held.retain(|h| g.keeps(n, h.1, None));
                }
                match (node.op, object) {
                    (
                        Op::CheckShape { .. }
                        | Op::CheckShapes(_)
                        | Op::CheckValid { .. }
                        | Op::CheckIter
                        | Op::ViewData
                        | Op::ViewSlice { .. }
                        | Op::ViewLength,
                        _,
                    ) => {
                        held.push((n, node.op));
                    }
                    (Op::AddField { to, .. }, Some(o)) => held.push((o, Op::CheckShapes(to))),
                    (Op::NewObject { shape, .. }, _) => held.push((n, Op::CheckShapes(shape))),
                    _ => {}
                }
            }
            out[b.index()] = held;
        }
    }

    /// V15.
    fn budgets(&mut self, a: &Analysis) {
        let g = self.g;
        let budget_val = |n: NodeId| {
            matches!(
                g.node(n).op,
                Op::BudgetLoad
                    | Op::BudgetPoll { .. }
                    | Op::ChunkBudget
                    | Op::ChunkPoll { .. }
                    | Op::ChunkBase
            )
        };
        let budget_op = |n: NodeId| {
            budget_val(n)
                || matches!(
                    g.node(n).op,
                    Op::BudgetStore | Op::ChunkEnd | Op::ChunkStore
                )
        };
        if !g.order().any(budget_op) && !g.frames.iter().any(|f| f.budget.is_some()) {
            return;
        }
        // The budget nodes and the states that belong to a good loop.
        let mut good = vec![false; g.nodes.len()];
        for l in &a.loops {
            let phis = g.block(l.header).nodes.iter().copied();
            let polls = |n: NodeId| {
                let mut ins = g.node(n).ins.iter();
                g.node(n).op == Op::Phi
                    && ins.any(|&v| {
                        matches!(g.node(v).op, Op::BudgetPoll { .. } | Op::ChunkPoll { .. })
                    })
            };
            let Some(phi) = phis.clone().find(|&n| polls(n)) else {
                continue;
            };
            let is_chunk = g
                .node(phi)
                .ins
                .iter()
                .any(|&v| matches!(g.node(v).op, Op::ChunkPoll { .. }));
            if is_chunk {
                let from = |(&v, &p): (&NodeId, &BlockId)| match g.node(v).op {
                    Op::BudgetLoad => !l.blocks.contains(&p) && g.node(v).block == p,
                    Op::ChunkPoll { .. } => {
                        l.back_edges == [p]
                            && g.node(v).block == p
                            && g.node(v)
                                .ins
                                .first()
                                .is_some_and(|&cb| g.node(cb).op == Op::ChunkBudget)
                    }
                    _ => false,
                };
                let ins = g.node(phi).ins.iter();
                let mut fine = ins.clone().zip(&g.block(l.header).preds).all(from);
                for &v in ins.chain([&phi]) {
                    good[v.index()] = true;
                }
                for &b in &l.blocks {
                    for &n in &g.block(b).nodes {
                        let op = g.node(n).op;
                        if matches!(
                            op,
                            Op::ChunkEnd | Op::ChunkBudget | Op::ChunkPoll { .. } | Op::ChunkBase
                        ) {
                            good[n.index()] = true;
                        }
                        fine &= matches!(op, Op::ChunkPoll { .. } | Op::StoreElement { .. })
                            || op.safepoint() == Safepoint::None;
                        let guard_ok = !op.is_guard()
                            || g.frame_of(n)
                                .is_some_and(|f| match (f.budget, f.budget_iv) {
                                    (Some(b), Some(iv)) => {
                                        g.node(b).op == Op::ChunkBase
                                            && g.node(b).ins.get(1) == Some(&phi)
                                            && g.node(iv).repr == Repr::Int32
                                    }
                                    (Some(b), None) => b == phi,
                                    _ => false,
                                });
                        fine &= guard_ok;
                        good[n.index()] |= op.is_guard() && guard_ok;
                    }
                    for &to in g.block(b).succs.iter().filter(|t| !l.blocks.contains(t)) {
                        let mut nodes = g.block(to).nodes.iter().copied();
                        let store = nodes.find(|&n| g.node(n).op != Op::Phi);
                        let ok = store.filter(|&n| match g.node(n).op {
                            Op::BudgetStore => g.node(n).ins[..] == [phi],
                            Op::ChunkStore => g.node(n).ins.first().is_some_and(|&base| {
                                g.node(base).op == Op::ChunkBase
                                    && g.node(base).ins.get(1) == Some(&phi)
                            }),
                            _ => false,
                        });
                        fine &= ok.is_some() && g.block(to).preds.len() == 1;
                        if let Some(n) = ok {
                            good[n.index()] = true;
                        }
                    }
                }
                if !fine {
                    self.bad(Rule::Budget, l.header, Some(phi), "a way that loses units");
                }
                continue;
            }
            let from = |(&v, &p): (&NodeId, &BlockId)| match g.node(v).op {
                Op::BudgetLoad => !l.blocks.contains(&p) && g.node(v).block == p,
                Op::BudgetPoll { .. } => {
                    l.back_edges == [p] && g.node(v).block == p && g.node(v).ins[..] == [phi]
                }
                _ => false,
            };
            let ins = g.node(phi).ins.iter();
            let mut fine = ins.clone().zip(&g.block(l.header).preds).all(from);
            for &v in ins.chain([&phi]) {
                good[v.index()] = true;
            }
            for &b in &l.blocks {
                for &n in &g.block(b).nodes {
                    let op = g.node(n).op;
                    fine &= matches!(
                        op,
                        Op::BudgetPoll { .. } | Op::StoreElement { .. } | Op::GrowElement { .. }
                    ) || op.safepoint() == Safepoint::None;
                    fine &= !op.is_guard() || g.frame_of(n).is_some_and(|f| f.budget == Some(phi));
                    good[n.index()] |= op.is_guard();
                }
                for &to in g.block(b).succs.iter().filter(|t| !l.blocks.contains(t)) {
                    let mut nodes = g.block(to).nodes.iter().copied();
                    let store = nodes.find(|&n| g.node(n).op != Op::Phi);
                    let store = store
                        .filter(|&n| g.node(n).op == Op::BudgetStore && g.node(n).ins[..] == [phi]);
                    fine &= store.is_some() && g.block(to).preds.len() == 1;
                    if let Some(n) = store {
                        good[n.index()] = true;
                    }
                }
            }
            if !fine {
                self.bad(Rule::Budget, l.header, Some(phi), "a way that loses units");
            }
        }
        for b in g.block_ids() {
            for &n in &g.block(b).nodes {
                let of = |v: &NodeId| {
                    budget_val(*v)
                        || g.node(*v).op == Op::Phi && g.node(*v).ins.iter().any(|&v| budget_val(v))
                };
                let reads = budget_op(n) || g.uses(n).any(|v| of(&v));
                if reads && !good[n.index()] {
                    self.bad(Rule::Budget, b, Some(n), "not in a loop with the budget");
                }
            }
        }
    }

    /// V11 to V13, and V16.
    fn ranges(&mut self, a: &Analysis) {
        let g = self.g;
        let asks = |op: Op| match op {
            Op::Int32(op) => op != op.checked(),
            Op::DivMagic | Op::ModMagic => true,
            Op::LoadElement { inside, .. } | Op::StoreElement { inside, .. } => inside,
            Op::StorePackedDouble => true,
            Op::LoadView { inside, .. } | Op::StoreView { inside, .. } => inside,
            _ => false,
        };
        let work: Vec<NodeId> = g.order().filter(|&n| asks(g.node(n).op)).collect();
        if work.is_empty() && g.claims.is_empty() {
            return;
        }
        let mut claims = vec![None; g.nodes.len()];
        for &(n, r) in &g.claims {
            match claims.get_mut(n.index()) {
                Some(c) => *c = Some(r),
                None => self.bad(Rule::Claim, BlockId(0), Some(n), "not in the arena"),
            }
        }
        let mut ranges = Ranges::new(g, a).with_all_walks();
        ranges.walk(g, |n| claims[n.index()]);
        for n in ranges.headers(g) {
            let (have, all) = (claims[n.index()], ranges.inputs(g, n, |_| true));
            if let Some(have) = have
                && !all.is_some_and(|all| all.is(have))
            {
                self.bad(Rule::Claim, g.node(n).block, Some(n), "not in every round");
            }
        }
        if let Some((n, v)) = not_low(g) {
            let text = format!("{v} gives the low bits only");
            self.bad(Rule::Low, g.node(n).block, Some(n), text);
        }
        for n in not_exact(g, &ranges) {
            let text = "the exact result can be above 2^53";
            self.bad(Rule::Low, g.node(n).block, Some(n), text);
        }
        let mut sees = None;
        for n in work {
            let node = g.node(n);
            match node.op {
                Op::DivMagic => {
                    let ok = node
                        .ins
                        .first()
                        .is_some_and(|&u| ranges.input(g, u, n).lo >= 1);
                    if !ok {
                        self.bad(Rule::Inside, node.block, Some(n), "divisor may be <= 0");
                    }
                    continue;
                }
                Op::ModMagic => {
                    let ok = match node.ins[..] {
                        [j, u, m] => {
                            ranges.input(g, j, n).lo >= 0
                                && ranges.input(g, u, n).lo >= 1
                                && g.node(m).op == Op::DivMagic
                                && g.node(m).ins.first() == Some(&u)
                        }
                        _ => false,
                    };
                    if !ok {
                        self.bad(Rule::Inside, node.block, Some(n), "bad mod magic inputs");
                    }
                    continue;
                }
                Op::Int32(_) => {}
                _ => {
                    if !ranges.is_inside(g, n) {
                        let text = "nothing says that the index is inside";
                        self.bad(Rule::Bounds, node.block, Some(n), text);
                    }
                    continue;
                }
            }
            let Op::Int32(op) = node.op else {
                continue;
            };
            let Some(l) = ranges.leaves(g, n).filter(|_| !op.is_low()) else {
                continue;
            };
            let blind =
                |sees: &mut Option<Vec<bool>>| !sees.get_or_insert_with(|| sees_zero(g))[n.index()];
            let good = match op {
                Int32Op::MulZero => !l.outside,
                Int32Op::MulWide => !l.zero || blind(&mut sees),
                Int32Op::MulIn => !l.outside && (!l.zero || blind(&mut sees)),
                _ => !l.outside && !l.zero,
            };
            if !good {
                let text = "a value of the inputs needs the check that is gone";
                self.bad(Rule::Inside, node.block, Some(n), text);
            }
        }
    }

    /// V5 and V6.
    fn liveness(&mut self, l: &Liveness) {
        let g = self.g;
        for b in g.block_ids() {
            let mut bad = Vec::new();
            l.live_after(g, b, |n, live| {
                let op = g.node(n).op;
                if op.safepoint() == Safepoint::None {
                    return;
                }
                let homes: Vec<JsValue> = match g.frame_of(n) {
                    Some(s) if op.is_js_call() => s.regs.iter().map(|&(_, v)| g.js(v)).collect(),
                    _ => Vec::new(),
                };
                for v in live.iter().map(NodeId::at).filter(|&v| v != n) {
                    if g.node(v).repr == Repr::Raw {
                        bad.push((Rule::RawLive, n, format!("{v} is an inner address")));
                    }
                    let js = g.js(v);
                    if op.is_js_call() && !g.const_node(v) && !homes.contains(&js) {
                        bad.push((Rule::CallHome, n, format!("{v} has no home")));
                    }
                }
            });
            for (rule, n, text) in bad.into_iter().rev() {
                self.bad(rule, b, Some(n), text);
            }
        }
    }
}

/// Rule V14 for the view op `n`, but for its address; `holds` says if a length is still the same.
fn is_view(
    g: &Graph,
    n: NodeId,
    ty: super::ViewType,
    inside: bool,
    holds: impl Fn(NodeId) -> bool,
) -> bool {
    let input = |n: NodeId, i: usize| g.node(n).ins.get(i).copied();
    let view = |of: NodeId| input(of, 0).filter(|&v| matches!(g.node(v).op, Op::CheckView(_)));
    let data = match input(n, 0) {
        Some(d) if matches!(g.node(d).op, Op::ViewSlice { ty: t } if t == ty) => {
            if !inside {
                return false;
            }
            let Some(raw) = input(d, 0) else {
                return false;
            };
            if g.node(raw).op != Op::ViewData {
                return false;
            }
            raw
        }
        Some(d) => d,
        None => return false,
    };
    let Some((view_of_data, index)) = view(data).zip(input(n, 1)) else {
        return false;
    };
    if g.node(view_of_data).op != Op::CheckView(Some(ty)) {
        return false;
    }
    let Some(length) = input(index, 1).filter(|_| g.node(index).op == Op::CheckIndex) else {
        return inside;
    };
    inside
        || g.node(length).op == Op::ViewLength
            && holds(length)
            && view(length).is_some_and(|v| g.js(v) == g.js(view_of_data))
}

/// What is wrong with the sets and the lists that `op` names.
fn tables(g: &Graph, op: Op) -> Option<&'static str> {
    let ids = |set: IdSet| !g.ids_of(set).is_empty();
    let good = match op {
        Op::CheckShapes(set) => ids(set),
        Op::NewObject { shape, .. } => g.ids_of(shape).len() == 1,
        Op::LoadCases(list) => {
            let cases = g.cases_of(list);
            !cases.is_empty() && cases.iter().all(|c| ids(c.ids))
        }
        Op::StoreCases { cases, .. } => {
            let cases = g.cases_of(cases);
            let own = |c: &super::Case| matches!(c.get, super::Get::Own(_));
            !cases.is_empty() && cases.iter().all(|c| ids(c.ids) && own(c))
        }
        Op::AddField { from, to, .. } => g.ids_of(from).len() == 1 && g.ids_of(to).len() == 1,
        _ => true,
    };
    (!good).then_some("a set of shapes or a list of cases that is not good")
}

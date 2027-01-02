//! Moves the checks of a loop, and what depends only on them, to its pre-header, so that an element
//! access in the loop is the bounds test and the load.
//!
//! ```text
//!  before   pre -> header: a = phi-free value ; body: CheckArray a ; LoadElement
//!  after    pre: CheckArray a ; Elements a -> header ; body: LoadElement a, i, cell
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | H1 | Only in a loop with no `Step`, no `StepBranch` and no `CallAny`. A node moves if each node of the loop that writes memory keeps it ([`Graph::keeps`]) |
//! | H2 | Only a node whose inputs are made outside the loop, and only one that runs in every round: its block dominates each back edge. Else a round that never ran the check would leave. A loop with no round can leave for a check of its body; that costs one exit |
//! | H3 | The state of a moved check is the state at the entry of the loop (rule V8): [`Graph::entry_from`]. A loop whose header has no entry state moves nothing |
//! | H4 | The guard keeps its source and its slot, so an exit counts at the site it came from |
//! | H5 | [`Op::Elements`] goes below the moved `CheckArray`, for an array whose element ops in the loop have a form of the cell that each of them takes, and of which one runs in every round. An element op with it still tests the bounds and the hole. If the sites saw PACKED kinds only, it asks for one, and then no op tests the hole: no node of such a loop makes a hole. In the same way it asks for an int32 kind. With both forms the loads look at the lowest bit of the address, and the stores do the full test |
//! | H6 | The slow arm of a store can change the kind and the cell of its array, and two names can be one array. So the elements of a cell of doubles move only if each stored value of the loop is an int32 or a double, and those of a cell of Values only if each store takes doubles only or stores an int32; none moves in a loop with an [`Op::GrowElement`] |
//! | H7 | Loads of fields, of the length and of context slots, and arithmetic move by the same rules, but for H3 if they are no guard. A compare stays next to its `Branch`. A constant moves only with a node that reads it |
//! | H8 | Inner loops first: what is in the pre-header of an inner loop can then leave the outer loop too |
//! | H9 | Two checks of one array in a pre-header are one check: it takes the kinds of both, and it is `writable` if one of them is. An element op tests the cell itself |
//! | H10 | At most [`MOST`] nodes move in one function, the first ones of this walk. A value that moved can live over the whole loop, and a function that needs more than [`MAX_SPILLS`](crate::regalloc::MAX_SPILLS) native slots has no code |

use std::collections::BTreeSet;

use ep9_facts::{ElementsKind, ElementsKindSet};

use crate::ir::analysis::{Analysis, BitSet, Loop};
use crate::ir::{
    BlockId, Cond, FrameId, FrameState, Graph, Int32Op, NodeId, Op, Repr, Stores, ViewType,
};
use crate::pass::forms::Subst;
use crate::request::Refusal;

/// The most nodes that move (rule H10): with them half of the native slots is left for the rest.
pub const MOST: usize = 128;

/// Moves the checks.
pub fn run(g: &mut Graph) -> Result<(), Refusal> {
    let a = Analysis::new(g);
    let mut moved = BTreeSet::new();
    let mut loops: Vec<&Loop> = a.loops.iter().collect();
    // Rule H8. The order of two loops of one depth is that of their headers.
    loops.sort_by_key(|l| core::cmp::Reverse(l.depth));
    for l in loops {
        if let Some(pre) = l.preheader {
            Hoist::new(g, l, pre, &mut moved).run(&a);
        }
    }
    Ok(())
}

/// The work on one loop.
struct Hoist<'a> {
    g: &'a mut Graph,
    l: &'a Loop,
    pre: BlockId,
    /// The blocks of the loop.
    inside: BitSet,
    /// The state of the moved checks, when there is one.
    state: Option<FrameId>,
    subst: Subst,
    /// The nodes that moved, out of this loop or out of one in it.
    moved: &'a mut BTreeSet<NodeId>,
}

impl<'a> Hoist<'a> {
    fn new(
        g: &'a mut Graph,
        l: &'a Loop,
        pre: BlockId,
        moved: &'a mut BTreeSet<NodeId>,
    ) -> Hoist<'a> {
        let mut inside = BitSet::new(g.blocks.len());
        for b in &l.blocks {
            inside.insert(b.index());
        }
        let subst = Subst::new(g);
        Hoist {
            g,
            l,
            pre,
            inside,
            state: None,
            subst,
            moved,
        }
    }

    fn run(mut self, a: &Analysis) {
        let g = &*self.g;
        let nodes: Vec<NodeId> = self
            .l
            .blocks
            .iter()
            .flat_map(|b| g.block(*b).nodes.iter().copied())
            .collect();
        let ops = || nodes.iter().map(|&n| g.node(n).op);
        let runs_js = |op| matches!(op, Op::Step { .. } | Op::StepBranch { .. } | Op::CallAny);
        if ops().any(runs_js) {
            return;
        }
        let writers = g.writers(nodes.iter().copied());
        let keeps = Keeps::of(g, &nodes);
        let Some(entry) = g.entry_from(self.l.header, self.pre) else {
            return;
        };
        let every_round = |b: BlockId| self.l.back_edges.iter().all(|&e| a.dominates(b, e));
        let always: Vec<bool> = nodes
            .iter()
            .map(|&n| every_round(g.node(n).block))
            .collect();
        for (&n, &always) in nodes.iter().zip(&always) {
            for i in 0..self.g.node(n).ins.len() {
                let v = self.subst.get(self.g.node(n).ins[i]);
                self.g.node_mut(n).ins[i] = v;
            }
            if !always || !self.may_move(n, &writers, keeps) {
                continue;
            }
            if let Some(same) = self.same_in_pre(n) {
                self.subst.set(n, same);
                continue;
            }
            // Rule H10.
            if self.moved.len() >= MOST && !self.moved.contains(&n) {
                continue;
            }
            self.moved.insert(n);
            for i in 0..self.g.node(n).ins.len() {
                let v = self.g.node(n).ins[i];
                if self.is_inside(v) {
                    self.g.place_at_end(v, self.pre);
                }
            }
            self.g.place_at_end(n, self.pre);
            if self.g.node(n).op.is_guard() {
                let state = self.state(&entry);
                self.g.node_mut(n).frame = Some(state);
            }
        }
        if keeps.doubles || keeps.values {
            self.elements(&nodes, &always, keeps, &entry);
        }
        self.subst.apply(self.g);
        // Re-collect loop nodes after `subst.apply` so `hoist_bounds` sees canonical inputs.
        let nodes: Vec<NodeId> = self
            .l
            .blocks
            .iter()
            .flat_map(|b| self.g.block(*b).nodes.iter().copied())
            .collect();
        let always: Vec<bool> = nodes
            .iter()
            .map(|&n| every_round(self.g.node(n).block))
            .collect();
        let writers = self.g.writers(nodes.iter().copied());
        self.hoist_bounds(&nodes, &always, &writers, &entry, a);
        self.g.settle();
    }

    /// The state of the checks in the pre-header (rule H3).
    fn state(&mut self, entry: &FrameState) -> FrameId {
        let state = self
            .state
            .unwrap_or_else(|| self.g.add_frame(entry.clone()));
        self.state = Some(state);
        state
    }

    fn is_inside(&self, v: NodeId) -> bool {
        self.inside.contains(self.g.node(v).block.index())
    }

    /// Rules H1, H2, H6 and H7, but for the place in the loop.
    fn may_move(&self, n: NodeId, writers: &[NodeId], keeps: Keeps) -> bool {
        let node = self.g.node(n);
        let kept = match node.op {
            Op::CheckInt32
            | Op::CheckNumber
            | Op::CheckBool
            | Op::CheckNotHole
            | Op::TruncateInt32
            | Op::TruncateFloat64
            | Op::Int32(_)
            | Op::Float64(_)
            | Op::Float64Neg
            | Op::Float64Fn(_)
            | Op::Float64Call(_)
            | Op::Float64ToInt32
            | Op::Clz32
            | Op::Int32ToFloat64
            | Op::BoxInt32
            | Op::BoxFloat64
            | Op::BoxBool
            | Op::UnitConst(_)
            | Op::FrameWord(_)
            | Op::Realm(_)
            | Op::ContextOf(_)
            | Op::FunctionContext
            | Op::ConstOf(_)
            | Op::CheckTarget(_)
            | Op::CheckIter
            | Op::IsTarget(_)
            | Op::CheckString
            | Op::CheckObject
            | Op::CheckTag(_)
            | Op::CheckIs(_)
            | Op::Is(_)
            | Op::Truthy
            | Op::StringLength
            | Op::CheckShapes(_)
            | Op::CheckValid { .. }
            | Op::CheckKnown(_)
            | Op::CheckPrototype { .. }
            | Op::CheckShape { .. }
            | Op::CheckArray { .. }
            | Op::CheckGrows
            | Op::LoadCases(_)
            | Op::LoadField { .. }
            | Op::LoadSlotsField { .. }
            | Op::ArrayLength
            | Op::LoadElement { .. }
            // typed arrays (build/view.rs)
            | Op::CheckView(_)
            | Op::CheckIndex
            | Op::CheckUint32
            | Op::CheckGetter { .. }
            | Op::Uint32ToFloat64
            | Op::ClampToUint8
            | Op::ViewLength
            | Op::ViewData
            | Op::ViewSlice { .. }
            | Op::LoadView { .. }
            | Op::LoadContextSlot { .. } => {
                let object = node.ins.first().copied();
                writers.iter().all(|&w| self.g.keeps(w, node.op, object))
            }
            Op::Elements { kinds } => Stores::of(kinds).is_some_and(|form| keeps.has(form)),
            _ => false,
        };
        let constant = |v: NodeId| {
            matches!(
                self.g.node(v).op,
                Op::Const(_) | Op::ConstInt32(_) | Op::ConstFloat64(_)
            )
        };
        kept && node.ins.iter().all(|&v| !self.is_inside(v) || constant(v))
    }

    /// The node in the pre-header that does the work of `n`: the same op on the same inputs, with
    /// nothing below it that changes what it reads (rule H9).
    fn same_in_pre(&mut self, n: NodeId) -> Option<NodeId> {
        let node = self.g.node(n);
        let (op, ins, form) = (node.op, node.ins.clone(), node.repr);
        for &m in self.g.block(self.pre).nodes.iter().rev() {
            let have = self.g.node(m);
            // A value from above a call has no home in the loop (rule V5).
            let object = ins.first().copied();
            if !self.g.keeps(m, op, object) || have.op.is_js_call() {
                return None;
            }
            if have.ins != ins || have.repr != form {
                continue;
            }
            if have.op == op {
                return Some(m);
            }
            if let (
                Op::CheckArray {
                    kinds: k,
                    writable: w,
                },
                Op::CheckArray { kinds, writable },
            ) = (have.op, op)
            {
                self.g.node_mut(m).op = Op::CheckArray {
                    kinds: k.union(kinds),
                    writable: w || writable,
                };
                return Some(m);
            }
        }
        None
    }

    /// Rule H5: the element ops of the loop get the elements of their array.
    fn elements(&mut self, nodes: &[NodeId], always: &[bool], keeps: Keeps, entry: &FrameState) {
        let mut arrays: Vec<Elements> = Vec::new();
        for (&n, &always) in nodes.iter().zip(always) {
            let node = self.g.node(n);
            let (stores, at, kinds) = match node.op {
                Op::LoadElement { stores, kinds, .. } => (stores, 2, kinds),
                Op::StoreElement { stores, kinds, .. } => (stores, 3, kinds),
                _ => continue,
            };
            let array = self.subst.get(node.ins[0]);
            if !self.is_inside(n) || self.is_inside(array) {
                continue;
            }
            let fresh = node.ins.len() == at;
            let x = match arrays.iter().position(|x| x.array == array) {
                Some(i) => &mut arrays[i],
                None => {
                    arrays.push(Elements {
                        array,
                        form: Some(stores),
                        kinds: ElementsKindSet::EMPTY,
                        always: None,
                        users: Vec::new(),
                    });
                    arrays.last_mut().expect("just pushed")
                }
            };
            x.form = x.form.and_then(|f| f.intersect(stores));
            x.kinds = x.kinds.union(kinds);
            if fresh {
                x.users.push(n);
                if always && x.always.is_none() {
                    x.always = Some(n);
                }
            }
        }
        for mut x in arrays {
            let (Some(first), Some(form)) = (x.always, x.form) else {
                continue;
            };
            if form == Stores::Both {
                let load = |&n: &NodeId| matches!(self.g.node(n).op, Op::LoadElement { .. });
                x.users.retain(load);
            }
            if !keeps.has(form) || x.users.is_empty() {
                continue;
            }
            let op = Op::Elements {
                kinds: guess(form, x.kinds),
            };
            let state = self.state(entry);
            let from = self.g.node(first);
            let (bc, guard) = (from.bc, from.guard);
            let cell = self.g.push(self.pre, bc, op, &[x.array]);
            let node = self.g.node_mut(cell);
            (node.guard, node.frame) = (guard, Some(state));
            self.g.place_at_end(cell, self.pre);
            for n in x.users {
                let mut ins = self.g.node(n).ins.to_vec();
                ins[0] = x.array;
                ins.push(cell);
                self.g.set_ins(n, &ins);
            }
        }
    }

    /// Preheader hoisting of loop-wide bounds (`CheckBound`), affine typed-array slices (`CheckSlice`),
    /// and positive loop-invariant modulo divisors (`CheckBound(1, u)`).
    fn hoist_bounds(
        &mut self,
        nodes: &[NodeId],
        always: &[bool],
        writers: &[NodeId],
        entry: &FrameState,
        a: &Analysis,
    ) {
        let view_len_ok = writers
            .iter()
            .all(|&w| self.g.keeps(w, Op::ViewLength, None));
        let arr_len_ok = writers
            .iter()
            .all(|&w| self.g.keeps(w, Op::ArrayLength, None));
        // Find simple counted induction variables: header Phi starting >= 0, stepped by +1 on the single
        // back edge, and bounded by `iv < limit` with loop-invariant `limit`.
        let ivs = self.find_ivs();
        for (&n, &runs_always) in nodes.iter().zip(always) {
            if !runs_always || !self.is_inside(n) {
                continue;
            }
            let node = self.g.node(n);
            let (bc, guard, blk) = (node.bc, node.guard, node.block);
            match node.op {
                Op::CheckIndex => {
                    let [idx, view_len] = node.ins[..] else {
                        continue;
                    };
                    if !view_len_ok
                        || self.is_inside(view_len)
                        || self.g.node(view_len).op != Op::ViewLength
                    {
                        continue;
                    }
                    // Case 1: direct counted IV `iv < limit` on another view.
                    if let Some(&(_, limit, _)) = ivs
                        .iter()
                        .find(|&&(iv, _, gb)| iv == idx && a.dominates(gb, blk))
                    {
                        if limit != view_len {
                            self.emit_bound(limit, view_len, bc, guard, entry);
                        }
                        continue;
                    }
                    // Case 2: bounded uint8 index `[0, 255]` into a loop-invariant view.
                    let is_u8 = matches!(
                        self.g.node(idx).op,
                        Op::LoadView {
                            ty: ViewType::Uint8 | ViewType::Uint8Clamped,
                            ..
                        } | Op::ClampToUint8
                    );
                    if is_u8 {
                        let k = self.pre_const_i32(256, bc);
                        self.emit_bound(k, view_len, bc, guard, entry);
                        continue;
                    }
                    // Case 3: affine `base + iv` where `base` is loop-invariant and `0 <= iv < limit`.
                    if let Op::Int32(Int32Op::Add | Int32Op::AddIn) = self.g.node(idx).op
                        && let [x, y] = self.g.node(idx).ins[..]
                    {
                        let pair = [(x, y), (y, x)].into_iter().find_map(|(base, iv)| {
                            if self.is_inside(base) {
                                return None;
                            }
                            let &(_, limit, _) = ivs
                                .iter()
                                .find(|&&(v, _, gb)| v == iv && a.dominates(gb, blk))?;
                            Some((base, limit))
                        });
                        if let Some((base, limit)) = pair {
                            self.emit_slice(base, limit, view_len, bc, guard, entry);
                        }
                    }
                }
                Op::LoadElement { inside: false, .. } | Op::StoreElement { inside: false, .. } => {
                    if !arr_len_ok || node.ins.len() < 2 {
                        continue;
                    }
                    let (array, idx) = (node.ins[0], node.ins[1]);
                    if self.is_inside(array) {
                        continue;
                    }
                    if !matches!(self.g.node(array).op, Op::CheckArray { .. }) {
                        continue;
                    }
                    if let Some(&(_, limit, _)) = ivs
                        .iter()
                        .find(|&&(iv, _, gb)| iv == idx && a.dominates(gb, blk))
                    {
                        let already = self.g.node(limit).op == Op::ArrayLength
                            && self
                                .g
                                .node(limit)
                                .ins
                                .first()
                                .is_some_and(|&a0| self.g.js(a0) == self.g.js(array));
                        if !already
                            && let Some(checked) = self.pre_dense_array(array, bc, guard, entry)
                        {
                            let len = self.pre_array_len(checked, bc);
                            self.emit_bound(limit, len, bc, guard, entry);
                        }
                    } else if !self.is_inside(idx)
                        && self.g.node(idx).repr == Repr::Int32
                        && self.g.node(idx).op != Op::CheckIndex
                        && let Some(checked) = self.pre_dense_array(array, bc, guard, entry)
                    {
                        let len = self.pre_array_len(checked, bc);
                        if let Some(chk) = self.emit_check_index(idx, len, bc, guard, entry) {
                            self.g.node_mut(n).ins[1] = chk;
                        }
                    }
                }
                Op::Int32(Int32Op::Mod) => {
                    let [lhs, rhs] = node.ins[..] else {
                        continue;
                    };
                    if self.is_inside(rhs) {
                        continue;
                    }
                    if matches!(self.g.node(rhs).op, Op::ConstInt32(_)) {
                        continue;
                    }
                    let non_neg = ivs
                        .iter()
                        .any(|&(iv, _, gb)| iv == lhs && a.dominates(gb, blk));
                    if non_neg {
                        let one = self.pre_const_i32(1, bc);
                        self.emit_bound(one, rhs, bc, guard, entry);
                    }
                }
                _ => {}
            }
        }
    }

    /// Finds simple counted induction variables `(iv, limit, true_succ)` of this loop.
    fn find_ivs(&self) -> Vec<(NodeId, NodeId, BlockId)> {
        let mut out = Vec::new();
        let [latch] = self.l.back_edges[..] else {
            return out;
        };
        let header = self.g.block(self.l.header);
        let Some(pre_pos) = header.preds.iter().position(|&p| p == self.pre) else {
            return out;
        };
        let Some(latch_pos) = header.preds.iter().position(|&p| p == latch) else {
            return out;
        };
        // Header branch condition: `CompareInt32(Lt, iv, limit)` or `CompareInt32(Gt, limit, iv)`.
        let Some(&last) = header.nodes.last() else {
            return out;
        };
        if self.g.node(last).op != Op::Branch || header.succs.len() != 2 {
            return out;
        }
        let Some(&cond_node) = self.g.node(last).ins.first() else {
            return out;
        };
        let (mut test, mut same) = (cond_node, true);
        while self.g.node(test).op == Op::BoolNot {
            let Some(&inner) = self.g.node(test).ins.first() else {
                return out;
            };
            (test, same) = (inner, !same);
        }
        let (Op::CompareInt32(c), &[x, y]) = (self.g.node(test).op, &self.g.node(test).ins[..])
        else {
            return out;
        };
        let c = if same { c } else { c.negate_int32() };
        let (cand_iv, limit, guard_block) = match c {
            Cond::Lt => (x, y, header.succs[0]),
            Cond::Gt => (y, x, header.succs[0]),
            Cond::Ge => (x, y, header.succs[1]),
            Cond::Le => (y, x, header.succs[1]),
            _ => return out,
        };
        if self.is_inside(limit) || !self.inside.contains(guard_block.index()) {
            return out;
        }
        let phi = self.g.node(cand_iv);
        if phi.op != Op::Phi || phi.block != self.l.header || phi.repr != Repr::Int32 {
            return out;
        }
        let (init, step) = (phi.ins[pre_pos], phi.ins[latch_pos]);
        let init_non_neg = match self.g.node(init).op {
            Op::ConstInt32(v) => v >= 0,
            Op::ArrayLength
            | Op::ViewLength
            | Op::StringLength
            | Op::Clz32
            | Op::CodeUnit
            | Op::ClampToUint8
            | Op::CheckIndex
            | Op::CheckUint32 => true,
            _ => false,
        };
        if !init_non_neg {
            return out;
        }
        let is_one = |v: NodeId| matches!(self.g.node(v).op, Op::ConstInt32(1));
        let steps_by_one = match (self.g.node(step).op, &self.g.node(step).ins[..]) {
            (Op::Int32(Int32Op::Add | Int32Op::AddIn), &[a, b]) => {
                (a == cand_iv && is_one(b)) || (b == cand_iv && is_one(a))
            }
            _ => false,
        };
        if steps_by_one {
            out.push((cand_iv, limit, guard_block));
        }
        out
    }

    fn pre_const_i32(&mut self, v: i32, bc: u32) -> NodeId {
        for &m in &self.g.block(self.pre).nodes {
            if self.g.node(m).op == Op::ConstInt32(v) {
                return m;
            }
        }
        let k = self.g.push(self.pre, bc, Op::ConstInt32(v), &[]);
        self.g.place_at_end(k, self.pre);
        k
    }

    /// Ensures `array` is checked to be a non-dictionary Array (so `ArrayLength` is guaranteed to
    /// be an Int32, rule M8 of `build/elem.rs`), emitting a preheader `CheckArray` when needed.
    fn pre_dense_array(
        &mut self,
        array: NodeId,
        bc: u32,
        guard: Option<crate::ir::Guard>,
        entry: &FrameState,
    ) -> Option<NodeId> {
        let is_dense = |op: Op| {
            matches!(
                op,
                Op::CheckArray { kinds, .. }
                    if !kinds.is_empty() && !kinds.contains(ElementsKind::Dictionary)
            )
        };
        if is_dense(self.g.node(array).op) {
            return Some(array);
        }
        if !matches!(self.g.node(array).op, Op::CheckArray { .. }) {
            return None;
        }
        for &m in self.g.block(self.pre).nodes.iter().rev() {
            let have = self.g.node(m);
            if !self.g.keeps(m, Op::ArrayLength, Some(array)) || have.op.is_js_call() {
                break;
            }
            if is_dense(have.op) && self.g.js(m) == self.g.js(array) {
                return Some(m);
            }
        }
        let guard = guard?;
        if self.moved.len() >= MOST {
            return None;
        }
        let state = self.state(entry);
        let op = Op::CheckArray {
            kinds: Stores::Both.kinds(),
            writable: false,
        };
        let checked = self.g.push_guard(self.pre, bc, op, &[array], state, guard);
        self.g.place_at_end(checked, self.pre);
        self.moved.insert(checked);
        Some(checked)
    }

    fn pre_array_len(&mut self, array: NodeId, bc: u32) -> NodeId {
        for &m in self.g.block(self.pre).nodes.iter().rev() {
            let have = self.g.node(m);
            if !self.g.keeps(m, Op::ArrayLength, Some(array)) || have.op.is_js_call() {
                break;
            }
            if have.op == Op::ArrayLength
                && have
                    .ins
                    .first()
                    .is_some_and(|&a0| self.g.js(a0) == self.g.js(array))
            {
                return m;
            }
        }
        let len = self.g.push(self.pre, bc, Op::ArrayLength, &[array]);
        self.g.place_at_end(len, self.pre);
        len
    }

    fn emit_bound(
        &mut self,
        limit: NodeId,
        len: NodeId,
        bc: u32,
        guard: Option<crate::ir::Guard>,
        entry: &FrameState,
    ) {
        let Some(guard) = guard else {
            return;
        };
        for &m in &self.g.block(self.pre).nodes {
            let have = self.g.node(m);
            if have.op == Op::CheckBound && have.ins[..] == [limit, len] {
                return;
            }
        }
        if self.moved.len() >= MOST {
            return;
        }
        let state = self.state(entry);
        let n = self
            .g
            .push_guard(self.pre, bc, Op::CheckBound, &[limit, len], state, guard);
        self.g.place_at_end(n, self.pre);
        self.moved.insert(n);
    }

    fn emit_check_index(
        &mut self,
        idx: NodeId,
        len: NodeId,
        bc: u32,
        guard: Option<crate::ir::Guard>,
        entry: &FrameState,
    ) -> Option<NodeId> {
        let guard = guard?;
        for &m in &self.g.block(self.pre).nodes {
            let have = self.g.node(m);
            if have.op == Op::CheckIndex && have.ins[..] == [idx, len] {
                return Some(m);
            }
        }
        if self.moved.len() >= MOST {
            return None;
        }
        let state = self.state(entry);
        let n = self
            .g
            .push_guard(self.pre, bc, Op::CheckIndex, &[idx, len], state, guard);
        self.g.place_at_end(n, self.pre);
        self.moved.insert(n);
        Some(n)
    }

    fn emit_slice(
        &mut self,
        base: NodeId,
        limit: NodeId,
        len: NodeId,
        bc: u32,
        guard: Option<crate::ir::Guard>,
        entry: &FrameState,
    ) {
        let Some(guard) = guard else {
            return;
        };
        for &m in &self.g.block(self.pre).nodes {
            let have = self.g.node(m);
            if have.op == Op::CheckSlice && have.ins[..] == [base, limit, len] {
                return;
            }
        }
        if self.moved.len() >= MOST {
            return;
        }
        let state = self.state(entry);
        let n = self.g.push_guard(
            self.pre,
            bc,
            Op::CheckSlice,
            &[base, limit, len],
            state,
            guard,
        );
        self.g.place_at_end(n, self.pre);
        self.moved.insert(n);
    }
}

/// An array of rule H5.
struct Elements {
    array: NodeId,
    /// The forms of the cell that all its element ops in the loop take.
    form: Option<Stores>,
    /// The kinds that their sites saw.
    kinds: ElementsKindSet,
    /// An element op that runs in every round (rule H2).
    always: Option<NodeId>,
    /// The ops that take the elements.
    users: Vec<NodeId>,
}

/// The kinds that [`Op::Elements`] asks for, for a cell of the form `form` and the kinds `seen`: those with no
/// hole or of int32 only, if the sites saw no other of this form.
fn guess(form: Stores, seen: ElementsKindSet) -> ElementsKindSet {
    use ElementsKind::{HoleyInt32, PackedDouble, PackedElements, PackedInt32};
    let all = form.kinds();
    let seen = all.intersect(seen);
    let set = |kinds: &[ElementsKind]| {
        let sets = kinds.iter().map(|&k| ElementsKindSet::of(k));
        all.intersect(sets.fold(ElementsKindSet::EMPTY, ElementsKindSet::union))
    };
    let sets = [
        set(&[PackedInt32]),
        set(&[PackedInt32, HoleyInt32]),
        set(&[PackedInt32, PackedDouble, PackedElements]),
    ];
    let mut sets = sets.into_iter().filter(|s| {
        // A set with one form of two would leave for the other.
        !seen.is_empty() && seen.union(*s) == *s && Stores::of(*s) == Some(form)
    });
    sets.next().unwrap_or(all)
}

/// Rule H6: which elements cells no store of a loop replaces, by their form.
#[derive(Clone, Copy, Debug)]
struct Keeps {
    doubles: bool,
    values: bool,
}

impl Keeps {
    fn of(g: &Graph, nodes: &[NodeId]) -> Keeps {
        let mut keeps = Keeps {
            doubles: true,
            values: true,
        };
        for n in nodes.iter().map(|&n| g.node(n)) {
            match n.op {
                Op::StoreElement { stores, .. } => {
                    let form = g.node(n.ins[2]).repr;
                    keeps.doubles &= matches!(form, Repr::Int32 | Repr::Float64);
                    keeps.values &= stores == Stores::Doubles || form == Repr::Int32;
                }
                Op::GrowElement { .. } => {
                    keeps = Keeps {
                        doubles: false,
                        values: false,
                    }
                }
                _ => {}
            }
        }
        keeps
    }

    fn has(self, form: Stores) -> bool {
        match form {
            Stores::Doubles => self.doubles,
            Stores::Values => self.values,
            Stores::Both => self.doubles && self.values,
        }
    }
}

//! The int32 values that a node can have, and what follows from them: an add that can not leave int32, a
//! product that is not -0, an index inside the array.
//!
//! ```text
//!    i = Phi 0, j        0..=max            the claim of the phi, checked by both inputs
//!    c = i < n           ----------->  in the block below:  i is 0..=max - 1
//!    LoadElement a, i                  0 <= i < n = ArrayLength a, and nothing changed the length
//!    j = i + 1           1..=max            no check
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | R1 | The range of a node follows from its op and the ranges of its inputs ([`Range::of`]). Only a phi of a loop header needs a claim ([`Graph::claims`]): its range would depend on itself |
//! | R2 | The claims are good if each input of each such phi is inside the claim **with the claims taken as true**. That is a proof by induction over the rounds of the loop: the first value is inside, and each round keeps it inside |
//! | R3 | In a block below one edge of a `Branch` on a compare of two int32, the compare holds (or its opposite). [`Ranges::at`] goes up the dominators to the block that makes the value. It stops after `FAR` blocks, so its work has a bound |
//! | R4 | A leave, a throw and a dead path take values away and give none. So a range holds for each run that is still in the graph |
//! | R5 | The claims hold for a run that comes in at the top. An entry from T0 at a loop header (step S5) has to compare the values of its phis with the claims first |
//! | R6 | A length still holds at an element op if no node on any way between them can change it. The walks over those ways visit at most `WALKS` blocks for one graph. The elements after that keep their checks. The verifier has no such bound: it asks only for the ops that passed here |
//! | R7 | A view op reads the view of its [`Op::ViewData`]; the length is a [`Op::ViewLength`] of that view. Its index may be a [`Op::CheckIndex`], and then the question is that of the index below the check |
//! | R8 | Below an element op or a [`Op::CheckIndex`] its index is not negative and is below 2^31 - 1: the op leaves for any other one |
//! | R9 | The low 32 bits of a sum, of a difference or of a product ([`Int32Op::low`]) have the range of the exact result if that is an int32, and can be any int32 if not |

use core::cell::Cell;

use super::analysis::{Analysis, BitSet};
use super::{BlockId, Cond, Graph, Int32Op, NodeId, Op, Repr, ViewType};

/// How many blocks [`Ranges::at`] goes up.
const FAR: usize = 24;
/// The most blocks of a walk between a length and an element op.
const WALK: usize = 256;
/// The most blocks of all these walks in one graph (rule R6).
const WALKS: usize = 4096;

/// The values from `lo` to `hi`, both of them too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Range {
    /// The smallest value.
    pub lo: i32,
    /// The largest value.
    pub hi: i32,
}

/// Why an operation can leave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Leaves {
    /// The result can be no int32.
    pub outside: bool,
    /// The result can be -0.
    pub zero: bool,
}

const MIN: i64 = i32::MIN as i64;
const MAX: i64 = i32::MAX as i64;

impl Range {
    /// Every int32.
    pub const FULL: Range = Range {
        lo: i32::MIN,
        hi: i32::MAX,
    };
    /// A length.
    pub const LENGTH: Range = Range {
        lo: 0,
        ..Self::FULL
    };

    /// The values from `lo` to `hi`.
    pub const fn new(lo: i32, hi: i32) -> Range {
        Range { lo, hi }
    }

    /// One value.
    pub const fn one(v: i32) -> Range {
        Range { lo: v, hi: v }
    }

    /// The elements of a typed array that is no array of doubles.
    fn element(ty: ViewType) -> Range {
        match ty {
            ViewType::Int8 => Range::new(-128, 127),
            ViewType::Uint8 | ViewType::Uint8Clamped => Range::new(0, 255),
            ViewType::Int16 => Range::new(-0x8000, 0x7fff),
            ViewType::Uint16 => Range::new(0, 0xffff),
            _ => Self::FULL,
        }
    }

    /// Those values of `lo..=hi` that are an int32. A range with none is at the next end: no run has it.
    fn clamp((lo, hi): (i64, i64)) -> Range {
        Range {
            lo: lo.clamp(MIN, MAX) as i32,
            hi: hi.clamp(MIN, MAX) as i32,
        }
    }

    /// The values of both.
    pub fn join(self, o: Range) -> Range {
        Range {
            lo: self.lo.min(o.lo),
            hi: self.hi.max(o.hi),
        }
    }

    /// The values that are in both, or `self` if there is none: then no run comes here.
    fn both(self, o: Range) -> Range {
        let r = Range::new(self.lo.max(o.lo), self.hi.min(o.hi));
        if r.lo <= r.hi { r } else { self }
    }

    /// True if each value is in `o`.
    pub fn is(self, o: Range) -> bool {
        self.lo >= o.lo && self.hi <= o.hi
    }

    /// True if `v` is one of the values.
    pub fn has(self, v: i32) -> bool {
        self.lo <= v && v <= self.hi
    }

    /// The one value.
    fn single(self) -> Option<i32> {
        (self.lo == self.hi).then_some(self.lo)
    }

    /// The largest size of a value.
    fn size(self) -> i64 {
        i64::from(self.lo).abs().max(i64::from(self.hi).abs())
    }

    fn can_be_negative(self) -> bool {
        self.lo < 0
    }

    /// The exact results of an add, a subtract or a product.
    fn exact(op: Int32Op, a: Range, b: Range) -> Option<(i64, i64)> {
        let [al, ah, bl, bh] = [a.lo, a.hi, b.lo, b.hi].map(i64::from);
        Some(match op.checked() {
            Int32Op::Add => (al + bl, ah + bh),
            Int32Op::Sub => (al - bh, ah - bl),
            Int32Op::Mul => {
                let all = [al * bl, al * bh, ah * bl, ah * bh];
                let lo = all.iter().fold(i64::MAX, |x, &y| x.min(y));
                (lo, all.iter().fold(i64::MIN, |x, &y| x.max(y)))
            }
            _ => return None,
        })
    }

    /// The results of `op` on a value of `a` and one of `b`, where the op does not leave.
    pub fn of(op: Int32Op, a: Range, b: Range) -> Range {
        // Rule R9.
        if op.is_low() {
            return match Self::exact(op, a, b) {
                Some((lo, hi)) if lo >= MIN && hi <= MAX => Self::clamp((lo, hi)),
                _ => Self::FULL,
            };
        }
        let count = b.single().map(|s| s as u32 & 31);
        let positive = Range { lo: 0, hi: a.hi };
        match op.checked() {
            Int32Op::Add | Int32Op::Sub | Int32Op::Mul => {
                Self::exact(op, a, b).map_or(Self::FULL, Self::clamp)
            }
            Int32Op::Imul => match Self::exact(Int32Op::Mul, a, b) {
                Some((lo, hi)) if lo >= MIN && hi <= MAX => Self::clamp((lo, hi)),
                _ => Self::FULL,
            },
            // A bit of the result is in both, so the result is not above one that is not negative.
            Int32Op::And => match (a.can_be_negative(), b.can_be_negative()) {
                (false, false) => Range::new(0, a.hi.min(b.hi)),
                (false, true) => positive,
                (true, false) => Range::new(0, b.hi),
                _ => Self::FULL,
            },
            Int32Op::Or | Int32Op::Xor => {
                if a.can_be_negative() || b.can_be_negative() {
                    return Self::FULL;
                }
                // Every bit up to the highest one of both.
                let top = 32 - (a.hi.max(b.hi) as u32).leading_zeros();
                let lo = if op == Int32Op::Or { a.lo.max(b.lo) } else { 0 };
                Range::new(lo, ((1u64 << top) - 1) as i32)
            }
            Int32Op::Shl => match count {
                Some(s) if i64::from(a.lo) << s >= MIN && i64::from(a.hi) << s <= MAX => {
                    Range::new(a.lo << s, a.hi << s)
                }
                _ => Self::FULL,
            },
            Int32Op::Sar => match count {
                Some(s) => Range::new(a.lo >> s, a.hi >> s),
                None => Range::new(a.lo.min(0), a.hi.max(-1)),
            },
            Int32Op::Shr => match count {
                Some(s) if !a.can_be_negative() => Range::new(a.lo >> s, a.hi >> s),
                Some(s) if s > 0 => Range::new(0, (u32::MAX >> s) as i32),
                None if !a.can_be_negative() => positive,
                _ => Self::LENGTH,
            },
            Int32Op::Div => {
                let lo = if a.can_be_negative() || b.can_be_negative() {
                    -a.size()
                } else {
                    0
                };
                Self::clamp((lo, a.size()))
            }
            Int32Op::Mod => {
                let most = a.size().min(b.size() - 1).max(0);
                let lo = if a.can_be_negative() { -most } else { 0 };
                Self::clamp((lo, if a.hi > 0 { most } else { 0 }))
            }
            Int32Op::Min => Range::new(a.lo.min(b.lo), a.hi.min(b.hi)),
            Int32Op::Max => Range::new(a.lo.max(b.lo), a.hi.max(b.hi)),
            _ => Self::FULL,
        }
    }

    /// The values `x` with `x cond y` for some `y` of `o`. Where there is none, no run comes to the block.
    fn below(self, cond: Cond, o: Range) -> Range {
        let mut r = self;
        match cond {
            Cond::Lt => r.hi = r.hi.min(o.hi.saturating_sub(1)),
            Cond::Le => r.hi = r.hi.min(o.hi),
            Cond::Gt => r.lo = r.lo.max(o.lo.saturating_add(1)),
            Cond::Ge => r.lo = r.lo.max(o.lo),
            Cond::Eq => (r.lo, r.hi) = (r.lo.max(o.lo), r.hi.min(o.hi)),
            Cond::Ne => match o.single() {
                Some(v) if v == r.lo => r.lo = r.lo.saturating_add(1),
                Some(v) if v == r.hi => r.hi = r.hi.saturating_sub(1),
                _ => {}
            },
        }
        if r.lo <= r.hi { r } else { self }
    }
}

impl Leaves {
    /// What of `op` can fail for a value of `a` and one of `b`.
    pub fn of(op: Int32Op, a: Range, b: Range) -> Leaves {
        let (outside, zero) = match op.checked() {
            Int32Op::Mul => {
                let (lo, hi) = Range::exact(op, a, b).unwrap_or((i64::MIN, i64::MAX));
                let zero = a.has(0) && b.can_be_negative() || b.has(0) && a.can_be_negative();
                (lo < MIN || hi > MAX, zero)
            }
            Int32Op::Add | Int32Op::Sub => {
                let (lo, hi) = Range::exact(op, a, b).unwrap_or((i64::MIN, i64::MAX));
                (lo < MIN || hi > MAX, false)
            }
            // Only a count of 0 keeps the sign bit.
            Int32Op::Shr => {
                let count = b.single().is_some_and(|s| s & 31 != 0);
                (a.can_be_negative() && !count, false)
            }
            Int32Op::Mod => (b.has(0), a.can_be_negative()),
            Int32Op::Div => (true, true),
            _ => (false, false),
        };
        Leaves { outside, zero }
    }
}

/// The nodes that can change the length of an array or of a typed array.
#[derive(Debug)]
struct Changes {
    /// By node: its place in its block.
    place: Vec<u32>,
    /// By block: the places of the nodes that can, from top to bottom.
    at: Vec<Vec<u32>>,
}

impl Changes {
    fn new(g: &Graph) -> Changes {
        let mut place = vec![0; g.nodes.len()];
        let mut at = vec![Vec::new(); g.blocks.len()];
        for b in g.block_ids() {
            for (i, &n) in (0u32..).zip(&g.block(b).nodes) {
                place[n.index()] = i;
                let keeps = |length: Op| g.keeps(n, length, None);
                if !keeps(Op::ArrayLength) || !keeps(Op::ViewLength) {
                    at[b.index()].push(i);
                }
            }
        }
        Changes { place, at }
    }

    /// True if there is none in block `b` from the place `from` on and above the place `to`.
    fn none(&self, b: BlockId, from: u32, to: u32) -> bool {
        let all = &self.at[b.index()];
        let next = all.partition_point(|&p| p < from);
        all.get(next).is_none_or(|&p| p >= to)
    }
}

/// The ranges of the nodes of a graph, for its claims.
#[derive(Debug)]
pub struct Ranges<'a> {
    a: &'a Analysis,
    /// By node.
    of: Vec<Range>,
    /// By block: what holds below the one edge to it.
    edge: Vec<Option<(Cond, NodeId, NodeId)>>,
    /// The int32 nodes with another range than [`Range::FULL`], or with one that depends on others, in the
    /// order of the blocks.
    list: Vec<NodeId>,
    /// The index and the op of each element op and of each check of an index, sorted (rule R8).
    indexes: Vec<(NodeId, NodeId)>,
    /// All `Op::CheckBound` nodes in the graph.
    bounds: Vec<NodeId>,
    /// All `Op::CheckSlice` nodes in the graph.
    slices: Vec<NodeId>,
    /// By node: its place in its block, for a graph with one of them.
    place: Vec<u32>,
    /// `None` for a graph that reads no length of an array or of a typed array.
    changes: Option<Changes>,
    /// The blocks that the walks of [`Ranges::length_holds`] may still visit.
    walks: Cell<usize>,
}

impl<'a> Ranges<'a> {
    /// The ranges, with no claim taken as true.
    pub fn new(g: &Graph, a: &'a Analysis) -> Ranges<'a> {
        let mut edge = vec![None; g.blocks.len()];
        let mut list = Vec::new();
        let mut indexes = Vec::new();
        let mut bounds = Vec::new();
        let mut slices = Vec::new();
        for b in g.block_ids() {
            let block = g.block(b);
            for &n in &block.nodes {
                let ins = &g.node(n).ins;
                let index = match g.node(n).op {
                    Op::CheckIndex => ins.first(),
                    Op::LoadElement { .. } | Op::StoreElement { .. } | Op::GrowElement { .. } => {
                        ins.get(1)
                    }
                    Op::CheckBound => {
                        bounds.push(n);
                        None
                    }
                    Op::CheckSlice => {
                        slices.push(n);
                        None
                    }
                    _ => None,
                };
                indexes.extend(index.map(|&i| (i, n)));
                let int = g.node(n).repr == Repr::Int32;
                let has = matches!(
                    g.node(n).op,
                    Op::Phi
                        | Op::Int32(_)
                        | Op::ModMagic
                        | Op::ChunkEnd
                        | Op::ConstInt32(_)
                        | Op::ArrayLength
                        | Op::StringLength
                        | Op::CodeUnit
                        | Op::Clz32
                        | Op::CheckIndex
                        | Op::CheckUint32
                        | Op::ClampToUint8
                        | Op::ViewLength
                        | Op::LoadView { .. }
                );
                if int && has {
                    list.push(n);
                }
            }
            if let &[yes, no] = &block.succs[..]
                && yes != no
                && let Some(c) = condition(g, b)
            {
                // Rule G2: a block after one with 2 successors has no other way in.
                edge[yes.index()] = Some(c);
                edge[no.index()] = Some((c.0.negate_int32(), c.1, c.2));
            }
        }
        let is_length = |n: &NodeId| matches!(g.node(*n).op, Op::ArrayLength | Op::ViewLength);
        let length = list.iter().any(is_length);
        indexes.sort_unstable();
        let mut place = Vec::new();
        if !indexes.is_empty() || !bounds.is_empty() || !slices.is_empty() {
            place = vec![0; g.nodes.len()];
            for b in g.block_ids() {
                for (i, &n) in (0u32..).zip(&g.block(b).nodes) {
                    place[n.index()] = i;
                }
            }
        }
        Ranges {
            a,
            indexes,
            bounds,
            slices,
            place,
            changes: length.then(|| Changes::new(g)),
            of: vec![Range::FULL; g.nodes.len()],
            edge,
            list,
            walks: Cell::new(WALKS),
        }
    }

    /// The same with no bound for the walks: for the verifier (rule R6).
    pub fn with_all_walks(mut self) -> Self {
        self.walks = Cell::new(usize::MAX);
        self
    }

    /// True if no node has a range that says something.
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The range of each node, for these claims about the phis of the loop headers (rule R1). A phi with no
    /// claim can have every value.
    pub fn walk(&mut self, g: &Graph, claim: impl Fn(NodeId) -> Option<Range>) {
        self.each(g, |_, n| claim(n));
    }

    /// The same with a guess for each phi of a loop header: the values that come in from above the loop.
    pub fn guess(&mut self, g: &Graph, claims: &mut [Option<Range>]) {
        let a = self.a;
        self.each(g, |r, n| {
            let b = g.node(n).block;
            let first = r.inputs(g, n, |p| !a.is_back_edge(p, b));
            claims[n.index()] = first;
            first
        });
    }

    fn each(&mut self, g: &Graph, mut claim: impl FnMut(&Self, NodeId) -> Option<Range>) {
        for i in 0..self.list.len() {
            let n = self.list[i];
            let node = g.node(n);
            let one = |r: &Self, i: usize| {
                let v = node.ins.get(i);
                v.map_or(Range::FULL, |&v| r.input(g, v, n))
            };
            self.of[n.index()] = match node.op {
                Op::Phi if self.is_header(node.block) => claim(self, n).unwrap_or(Range::FULL),
                Op::Phi => self.inputs(g, n, |_| true).unwrap_or(Range::FULL),
                Op::ConstInt32(v) => Range::one(v),
                Op::ArrayLength | Op::StringLength | Op::ViewLength => Range::LENGTH,
                Op::CheckIndex => one(self, 0)
                    .below(Cond::Ge, Range::one(0))
                    .below(Cond::Lt, one(self, 1)),
                Op::CheckUint32 => one(self, 0).below(Cond::Ge, Range::one(0)),
                Op::ClampToUint8 => Range::new(0, 255),
                Op::LoadView { ty, .. } => Range::element(ty),
                Op::Clz32 => Range::new(0, 32),
                Op::CodeUnit => Range::new(0, 0xffff),
                Op::ModMagic => Range::of(Int32Op::ModIn, one(self, 0), one(self, 1)),
                Op::ChunkEnd => one(self, 0).join(one(self, 1)),
                Op::Int32(op) => Range::of(op, one(self, 0), one(self, 1)),
                _ => Range::FULL,
            };
        }
    }

    /// True if a back edge goes to `b`.
    pub fn is_header(&self, b: BlockId) -> bool {
        self.a.loop_at(b).is_some()
    }

    /// The int32 phis of the loop headers.
    pub fn headers(&self, g: &Graph) -> Vec<NodeId> {
        let header = |n: &NodeId| g.node(*n).op == Op::Phi && self.is_header(g.node(*n).block);
        self.list.iter().copied().filter(header).collect()
    }

    /// The values of the phi `n` from the edges that `take` takes.
    pub fn inputs(&self, g: &Graph, n: NodeId, take: impl Fn(BlockId) -> bool) -> Option<Range> {
        let node = g.node(n);
        let preds = g.block(node.block).preds.iter();
        preds
            .zip(node.ins.iter())
            .filter(|(p, _)| take(**p))
            .map(|(&p, &v)| {
                let r = self.at(g, v, p);
                self.below_index(g, v, p, None).map_or(r, |o| r.both(o))
            })
            .reduce(Range::join)
    }

    /// The range of the input `v` where the node `n` reads it.
    pub fn input(&self, g: &Graph, v: NodeId, n: NodeId) -> Range {
        let b = g.node(n).block;
        let mut r = self.at(g, v, b);
        for &m in &self.bounds {
            let bound = g.node(m);
            if bound.block == b
                && bound.ins.get(1) == Some(&v)
                && self.place[m.index()] < self.place[n.index()]
                && let Some(&lo_node) = bound.ins.first()
                && let Op::ConstInt32(k) = g.node(lo_node).op
            {
                r = r.below(Cond::Ge, Range::one(k));
            }
        }
        self.below_index(g, v, b, Some(n)).map_or(r, |o| r.both(o))
    }

    /// Rule R8 for `v` in the block `b`, above `n` or at the end.
    fn below_index(&self, g: &Graph, v: NodeId, b: BlockId, n: Option<NodeId>) -> Option<Range> {
        let first = self.indexes.partition_point(|&(i, _)| i < v);
        let mut all = self.indexes[first..].iter().take_while(|&&(i, _)| i == v);
        let above = |m: NodeId| match g.node(m).block {
            at if at == b => n.is_none_or(|n| self.place[m.index()] < self.place[n.index()]),
            at => self.a.dominates(at, b),
        };
        (all.any(|&(_, m)| above(m))).then_some(Range::new(0, i32::MAX - 1))
    }

    /// The range of `v` where block `b` reads it (rule R3).
    pub fn at(&self, g: &Graph, v: NodeId, b: BlockId) -> Range {
        let mut r = self.of[v.index()];
        self.conditions(g, v, b, |c, o| {
            r = r.below(c, self.of[o.index()]);
            false
        });
        for &m in &self.bounds {
            let bound = g.node(m);
            if bound.ins.get(1) == Some(&v)
                && bound.block != b
                && self.a.dominates(bound.block, b)
                && let Some(&lo_node) = bound.ins.first()
                && let Op::ConstInt32(k) = g.node(lo_node).op
            {
                r = r.below(Cond::Ge, Range::one(k));
            }
        }
        r
    }

    /// Calls `f` with each compare `v cond other` that holds in `b`, until it says that this was the one.
    fn conditions(
        &self,
        g: &Graph,
        v: NodeId,
        b: BlockId,
        mut f: impl FnMut(Cond, NodeId) -> bool,
    ) -> bool {
        let (home, mut b) = (g.node(v).block, b);
        for _ in 0..FAR {
            if b == home {
                return false;
            }
            if let Some((c, x, y)) = self.edge[b.index()]
                && (x == v && f(c, y) || y == v && f(c.swap(), x))
            {
                return true;
            }
            let Some(up) = self.a.idom(b) else {
                return false;
            };
            b = up;
        }
        false
    }

    /// True if guard `m` strictly dominates node `n`.
    fn dominates_node(&self, g: &Graph, m: NodeId, n: NodeId) -> bool {
        let (mb, nb) = (g.node(m).block, g.node(n).block);
        if mb == nb {
            self.place[m.index()] < self.place[n.index()]
        } else {
            self.a.dominates(mb, nb)
        }
    }

    /// True if a dominating `CheckBound(limit, len)` proves `limit <= array.length` at `n`.
    fn has_bound(&self, g: &Graph, limit: NodeId, array: NodeId, length: Op, n: NodeId) -> bool {
        self.bounds.iter().any(|&m| {
            let bound = g.node(m);
            bound.ins.first() == Some(&limit)
                && self.dominates_node(g, m, n)
                && bound.ins.get(1).is_some_and(|&len| {
                    let l = g.node(len);
                    l.op == length
                        && l.ins.first().is_some_and(|&a| g.js(a) == g.js(array))
                        && self.length_holds(g, len, n)
                })
        })
    }

    /// True if a dominating `CheckBound(ConstInt32(k), len)` proves `k <= array.length` with `k > hi`.
    fn has_const_bound(&self, g: &Graph, hi: i32, array: NodeId, length: Op, n: NodeId) -> bool {
        self.bounds.iter().any(|&m| {
            let bound = g.node(m);
            self.dominates_node(g, m, n)
                && bound
                    .ins
                    .first()
                    .is_some_and(|&c| matches!(g.node(c).op, Op::ConstInt32(k) if k > hi))
                && bound.ins.get(1).is_some_and(|&len| {
                    let l = g.node(len);
                    l.op == length
                        && l.ins.first().is_some_and(|&a| g.js(a) == g.js(array))
                        && self.length_holds(g, len, n)
                })
        })
    }

    /// True if a dominating `CheckSlice(base, limit, len)` proves `0 <= base + idx < view.length` at `n`.
    pub fn has_slice(
        &self,
        g: &Graph,
        base: NodeId,
        limit: NodeId,
        array: NodeId,
        n: NodeId,
    ) -> bool {
        self.slices.iter().any(|&m| {
            let s = g.node(m);
            s.ins.first() == Some(&base)
                && s.ins.get(1) == Some(&limit)
                && self.dominates_node(g, m, n)
                && s.ins.get(2).is_some_and(|&len| {
                    let l = g.node(len);
                    l.op == Op::ViewLength
                        && l.ins.first().is_some_and(|&a| g.js(a) == g.js(array))
                        && self.length_holds(g, len, n)
                })
        })
    }

    /// The dominating `CheckSlice` `(base, limit, slice_node)` matching `(base, iv, view)` at `n`.
    pub fn matching_slice(
        &self,
        g: &Graph,
        base: NodeId,
        iv: NodeId,
        array: NodeId,
        n: NodeId,
    ) -> Option<NodeId> {
        let block = g.node(n).block;
        if self.at(g, iv, block).can_be_negative() {
            return None;
        }
        let mut found = None;
        self.conditions(g, iv, block, |c, limit| {
            if c != Cond::Lt {
                return false;
            }
            for &m in &self.slices {
                let s = g.node(m);
                if s.ins.first() == Some(&base)
                    && s.ins.get(1) == Some(&limit)
                    && self.dominates_node(g, m, n)
                    && s.ins.get(2).is_some_and(|&len| {
                        let l = g.node(len);
                        l.op == Op::ViewLength
                            && l.ins.first().is_some_and(|&a| g.js(a) == g.js(array))
                            && self.length_holds(g, len, n)
                    })
                {
                    found = Some(m);
                    return true;
                }
            }
            false
        });
        found
    }

    /// True if the element op or the view op `n` reads inside its array: the index is not negative, a compare above it says
    /// that the index is below the length of this array (or below a preheader-checked limit), and the length is still the same.
    pub fn is_inside(&self, g: &Graph, n: NodeId) -> bool {
        let node = g.node(n);
        let unwrap_limit = |lim: NodeId| -> NodeId {
            match g.node(lim).op {
                Op::ChunkEnd => g.node(lim).ins.get(1).copied().unwrap_or(lim),
                _ => lim,
            }
        };
        if matches!(node.op, Op::LoadView { .. } | Op::StoreView { .. })
            && let Some(&first) = node.ins.first()
            && let Op::ViewSlice { .. } = g.node(first).op
            && let Some(&index) = node.ins.get(1)
            && let [data, base] = g.node(first).ins[..]
            && g.node(data).op == Op::ViewData
            && let Some(&view) = g.node(data).ins.first()
        {
            if self.at(g, index, node.block).can_be_negative() {
                return false;
            }
            return self.conditions(g, index, node.block, |c, limit| {
                let lim = unwrap_limit(limit);
                c == Cond::Lt
                    && (self.has_slice(g, base, limit, view, n)
                        || (lim != limit && self.has_slice(g, base, lim, view, n)))
            });
        }
        let Some((array, index, length)) = place(g, n) else {
            return false;
        };
        if length == Op::ArrayLength
            && g.node(index).op == Op::CheckIndex
            && let &[_, len] = &g.node(index).ins[..]
            && g.node(len).op == Op::ArrayLength
            && g.node(len)
                .ins
                .first()
                .is_some_and(|&a| g.js(a) == g.js(array))
            && self.length_holds(g, len, n)
        {
            return true;
        }
        let r = self.at(g, index, node.block);
        if r.can_be_negative() {
            return false;
        }
        if r.hi < i32::MAX && self.has_const_bound(g, r.hi, array, length, n) {
            return true;
        }
        self.conditions(g, index, node.block, |c, limit| {
            if c != Cond::Lt {
                return false;
            }
            let check = |lim: NodeId| {
                let l = g.node(lim);
                (l.op == length
                    && l.ins.first().is_some_and(|&a| g.js(a) == g.js(array))
                    && self.length_holds(g, lim, n))
                    || self.has_bound(g, lim, array, length, n)
            };
            let lim = unwrap_limit(limit);
            check(limit) || (lim != limit && check(lim))
        })
    }

    /// True if no node on a way from the length `l` down to `n` can change the length of an array. A way that
    /// comes to `l` again starts there again.
    fn length_holds(&self, g: &Graph, l: NodeId, n: NodeId) -> bool {
        let Some(changes) = &self.changes else {
            return false;
        };
        let (top, block) = (g.node(l).block, g.node(n).block);
        let (first, last) = (changes.place[l.index()], changes.place[n.index()]);
        if top == block && first < last {
            return changes.none(block, first, last);
        }
        if self.walks.get() == 0 || !changes.none(block, 0, last) {
            return false;
        }
        let (mut seen, mut work) = (BitSet::new(g.blocks.len()), vec![block]);
        for _ in 0..WALK.min(self.walks.get()) {
            let Some(b) = work.pop() else {
                return true;
            };
            self.walks.set(self.walks.get() - 1);
            for &p in &g.block(b).preds {
                let from = if p == top { first } else { 0 };
                // The block of `n` too: the part below `n` runs when the way comes around.
                if !changes.none(p, from, u32::MAX) {
                    return false;
                }
                if p != top && seen.insert(p.index()) {
                    work.push(p);
                }
            }
        }
        false
    }

    /// What of the int32 operation `n` can fail.
    pub fn leaves(&self, g: &Graph, n: NodeId) -> Option<Leaves> {
        let node = g.node(n);
        let (Op::Int32(op), &[a, b]) = (node.op, &node.ins[..]) else {
            return None;
        };
        let at = |v| self.input(g, v, n);
        Some(Leaves::of(op, at(a), at(b)))
    }
}

/// The array or the view of an element op, its index, and the op that reads the length (rule R7).
fn place(g: &Graph, n: NodeId) -> Option<(NodeId, NodeId, Op)> {
    let node = g.node(n);
    let (&first, &index) = (node.ins.first()?, node.ins.get(1)?);
    match node.op {
        Op::LoadElement { .. } | Op::StoreElement { .. } | Op::StorePackedDouble => {
            Some((first, index, Op::ArrayLength))
        }
        Op::LoadView { .. } | Op::StoreView { .. } => {
            let data = g.node(first);
            let check = g.node(index);
            let index = match check.op {
                Op::CheckIndex => *check.ins.first()?,
                _ => index,
            };
            (data.op == Op::ViewData).then_some((*data.ins.first()?, index, Op::ViewLength))
        }
        _ => None,
    }
}

/// The compare of two int32 at the end of `b`.
fn condition(g: &Graph, b: BlockId) -> Option<(Cond, NodeId, NodeId)> {
    let last = g.node(*g.block(b).nodes.last()?);
    if last.op != Op::Branch {
        return None;
    }
    let mut test = *last.ins.first()?;
    let mut same = true;
    // A test can be the opposite of another one.
    while g.node(test).op == Op::BoolNot {
        (test, same) = (*g.node(test).ins.first()?, !same);
    }
    let node = g.node(test);
    let (Op::CompareInt32(c), &[x, y]) = (node.op, &node.ins[..]) else {
        return None;
    };
    Some((if same { c } else { c.negate_int32() }, x, y))
}

/// By node: a use of it can tell -0 from 0. The value of a product with [`Int32Op::MulWide`] or
/// [`Int32Op::MulIn`] is 0 for both.
///
/// | The use | Can it tell |
/// |---|---|
/// | a state, a box, a double, a phi | yes: the value goes on |
/// | a bit operation, a shift, a compare of int32, an index, an int32 for a typed array | no |
/// | an add with a value that is no product, the right side of a subtract | no: `x + -0` and `x - -0` are `x`, and an int32 `x` is not -0 |
pub fn sees_zero(g: &Graph) -> Vec<bool> {
    let mut sees = uses_zero(g);
    for b in g.block_ids() {
        if let Some(f) = g.block(b).entry {
            g.frame(f).values().for_each(|v| sees[v.index()] = true);
        }
    }
    for n in g.order() {
        if let Some(f) = g.node(n).frame {
            g.frame(f).values().for_each(|v| sees[v.index()] = true);
        }
    }
    sees
}

/// The same for the uses that are no state.
pub fn uses_zero(g: &Graph) -> Vec<bool> {
    let mut sees = vec![false; g.nodes.len()];
    let product = |v: NodeId| matches!(g.node(v).op, Op::Int32(o) if o.checked() == Int32Op::Mul);
    for n in g.order() {
        let node = g.node(n);
        for (i, &v) in node.ins.iter().enumerate() {
            let other = node.ins.get(1 - i.min(1)).copied();
            let blind = match node.op {
                Op::Int32(o) if o.is_low() => true,
                Op::Int32(o) => match o.checked() {
                    Int32Op::Add => other.is_some_and(|o| !product(o)),
                    Int32Op::Sub => i == 1,
                    Int32Op::Mul | Int32Op::Div | Int32Op::Mod => false,
                    Int32Op::Min | Int32Op::Max => false,
                    _ => true,
                },
                Op::CompareInt32(_) => true,
                Op::LoadElement { .. } | Op::StoreElement { .. } | Op::GrowElement { .. } => i == 1,
                // typed arrays (build/view.rs): 0 and -0 are one index, and an int32 element is 0 for both.
                Op::CheckIndex | Op::CheckUint32 => true,
                Op::LoadView { .. } | Op::StoreView { .. } => i > 0,
                _ => false,
            };
            sees[v.index()] |= !blind;
        }
    }
    sees
}

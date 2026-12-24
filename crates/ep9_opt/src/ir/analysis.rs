//! Facts about a graph that more than one part needs: dominators, loops, liveness.
//!
//! ```text
//!  Analysis::new(&g)   idom of each block, the loops (header, pre-header, back edges, body, depth)
//!  Liveness::new(&g)   the nodes that are live into and out of each block
//!     live_after(&g, b, |n, live| ..)   walks a block from its end to its start
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | A1 | An analysis is a snapshot. A pass that changes edges makes a new [`Analysis`]; one that changes nodes or states makes a new [`Liveness`] |
//! | A2 | A node uses its inputs and the values of its frame state. A phi uses its inputs at the end of the predecessors, so they are live out of those and not live into its block |
//! | A3 | A constant is in the sets as any other node. The allocator may ignore it: it makes a constant again at each use |

use super::{BlockId, Graph, NodeId, Op};

/// A set of small numbers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BitSet(Vec<u64>);

impl BitSet {
    /// The empty set for numbers below `n`.
    pub fn new(n: usize) -> BitSet {
        BitSet(vec![0; n.div_ceil(64)])
    }

    /// Adds `i`; true if it was not there.
    pub fn insert(&mut self, i: usize) -> bool {
        let (w, b) = (i / 64, 1u64 << (i & 63));
        let new = self.0[w] & b == 0;
        self.0[w] |= b;
        new
    }

    /// Takes `i` out.
    pub fn remove(&mut self, i: usize) {
        self.0[i / 64] &= !(1u64 << (i & 63));
    }

    /// True if `i` is in the set.
    pub fn contains(&self, i: usize) -> bool {
        self.0.get(i / 64).is_some_and(|w| w >> (i & 63) & 1 != 0)
    }

    /// Adds each number of `other`; true if one was new.
    pub fn union_with(&mut self, other: &BitSet) -> bool {
        let mut changed = false;
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            changed |= *b & !*a != 0;
            *a |= *b;
        }
        changed
    }

    /// The numbers, from small to large.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(w, &bits)| {
            let mut bits = bits;
            core::iter::from_fn(move || {
                (bits != 0).then(|| {
                    let i = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    64 * w + i
                })
            })
        })
    }
}

/// The immediate dominator of each block; the entry has itself, a block that no path reaches has
/// `None`. Block 0 is the entry. It works for any order of the blocks, and in one round when each
/// forward edge goes to a later block. `cfg` and `ir` share it.
pub fn dominators(preds: &[Vec<usize>]) -> Vec<Option<usize>> {
    let n = preds.len();
    let mut succs = vec![Vec::new(); n];
    for (b, ps) in preds.iter().enumerate() {
        for &p in ps {
            succs[p].push(b);
        }
    }
    // The postorder numbers, without recursion.
    let mut number = vec![usize::MAX; n];
    let mut order = Vec::with_capacity(n);
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut seen = BitSet::new(n);
    if n > 0 {
        seen.insert(0);
        stack.push((0, 0));
    }
    while let Some((b, i)) = stack.pop() {
        if let Some(&s) = succs[b].get(i) {
            stack.push((b, i + 1));
            if seen.insert(s) {
                stack.push((s, 0));
            }
        } else {
            number[b] = order.len();
            order.push(b);
        }
    }
    let mut idom: Vec<Option<usize>> = vec![None; n];
    if n > 0 {
        idom[0] = Some(0);
    }
    // Each round lifts at least one block in the tree, so it ends.
    let mut changed = true;
    while changed {
        changed = false;
        for &b in order.iter().rev() {
            if b == 0 {
                continue;
            }
            let mut new: Option<usize> = None;
            for &p in &preds[b] {
                if idom[p].is_none() {
                    continue;
                }
                new = Some(match new {
                    None => p,
                    Some(mut a) => {
                        let mut c = p;
                        while a != c {
                            while number[a] < number[c] {
                                a = idom[a].unwrap_or(0);
                            }
                            while number[c] < number[a] {
                                c = idom[c].unwrap_or(0);
                            }
                        }
                        a
                    }
                });
            }
            if new.is_some() && idom[b] != new {
                idom[b] = new;
                changed = true;
            }
        }
    }
    idom
}

/// True if `a` dominates `b` in the tree of [`dominators`]. A block dominates itself.
pub fn dominates(idom: &[Option<usize>], a: usize, b: usize) -> bool {
    let mut b = b;
    for _ in 0..=idom.len() {
        if a == b {
            return true;
        }
        match idom[b] {
            Some(d) if d != b => b = d,
            _ => return false,
        }
    }
    false
}

/// One loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loop {
    /// The block that dominates the loop.
    pub header: BlockId,
    /// The one predecessor of the header from outside, if it has the form of rule G4.
    pub preheader: Option<BlockId>,
    /// The blocks that jump back to the header.
    pub back_edges: Vec<BlockId>,
    /// Every block of the loop with those of its inner loops, sorted.
    pub blocks: Vec<BlockId>,
    /// The loop around it: an index of [`Analysis::loops`].
    pub parent: Option<usize>,
    /// 1 for an outer loop.
    pub depth: u32,
}

/// The dominators and the loops of a graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Analysis {
    idom: Vec<Option<usize>>,
    /// The loops, by header.
    pub loops: Vec<Loop>,
    /// The innermost loop of each block.
    pub loop_of: Vec<Option<usize>>,
}

impl Analysis {
    /// The analysis of `g`.
    pub fn new(g: &Graph) -> Analysis {
        let preds: Vec<Vec<usize>> = g
            .blocks
            .iter()
            .map(|b| b.preds.iter().map(|p| p.index()).collect())
            .collect();
        let idom = dominators(&preds);
        let mut loops: Vec<Loop> = Vec::new();
        for (h, ps) in preds.iter().enumerate() {
            let back: Vec<usize> = ps
                .iter()
                .copied()
                .filter(|&p| idom[p].is_some() && dominates(&idom, h, p))
                .collect();
            if back.is_empty() {
                continue;
            }
            let mut body = BitSet::new(preds.len());
            body.insert(h);
            let mut work = back.clone();
            while let Some(b) = work.pop() {
                if body.insert(b) {
                    work.extend(preds[b].iter().copied());
                }
            }
            let outside: Vec<usize> = ps.iter().copied().filter(|p| !back.contains(p)).collect();
            let preheader = match outside[..] {
                [p] if g.blocks[p].succs.len() == 1 => Some(BlockId::at(p)),
                _ => None,
            };
            loops.push(Loop {
                header: BlockId::at(h),
                preheader,
                back_edges: back.into_iter().map(BlockId::at).collect(),
                blocks: body.iter().map(BlockId::at).collect(),
                parent: None,
                depth: 1,
            });
        }
        // The loop around a loop is the smallest other loop with its header in it.
        for i in 0..loops.len() {
            loops[i].parent = (0..loops.len())
                .filter(|&j| j != i && loops[j].blocks.binary_search(&loops[i].header).is_ok())
                .min_by_key(|&j| (loops[j].blocks.len(), j));
        }
        for i in 0..loops.len() {
            let (mut depth, mut at) = (1, loops[i].parent);
            while let Some(p) = at
                && (depth as usize) <= loops.len()
            {
                depth += 1;
                at = loops[p].parent;
            }
            loops[i].depth = depth;
        }
        let mut loop_of: Vec<Option<usize>> = vec![None; preds.len()];
        for (i, l) in loops.iter().enumerate() {
            for b in &l.blocks {
                let at = &mut loop_of[b.index()];
                if at.is_none_or(|j| loops[j].blocks.len() > l.blocks.len()) {
                    *at = Some(i);
                }
            }
        }
        Analysis {
            idom,
            loops,
            loop_of,
        }
    }

    /// True if each path to `b` goes through `a`.
    pub fn dominates(&self, a: BlockId, b: BlockId) -> bool {
        dominates(&self.idom, a.index(), b.index())
    }

    /// True if a path from the entry goes to `b`.
    pub fn reached(&self, b: BlockId) -> bool {
        self.idom[b.index()].is_some()
    }

    /// The next block above `b` that is on every path to it.
    pub fn idom(&self, b: BlockId) -> Option<BlockId> {
        let up = self.idom[b.index()]?;
        (up != b.index()).then(|| BlockId::at(up))
    }

    /// The loops around `b`: 0 for none.
    pub fn depth(&self, b: BlockId) -> u32 {
        self.loop_of[b.index()].map_or(0, |l| self.loops[l].depth)
    }

    /// The loop whose header is `b`.
    pub fn loop_at(&self, b: BlockId) -> Option<&Loop> {
        self.loops.iter().find(|l| l.header == b)
    }

    /// The loop that `b` is the pre-header of.
    pub fn preheader_of(&self, b: BlockId) -> Option<&Loop> {
        self.loops.iter().find(|l| l.preheader == Some(b))
    }

    /// True for the edge from a block of a loop to its header.
    pub fn is_back_edge(&self, from: BlockId, to: BlockId) -> bool {
        self.reached(from) && self.dominates(to, from)
    }
}

/// The nodes that are live at the ends of each block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Liveness {
    /// Live into the block, after its phis: a phi of the block that is used is in it.
    pub live_in: Vec<BitSet>,
    /// Live out of the block, with the inputs that the phis of the successors take from it.
    pub live_out: Vec<BitSet>,
}

impl Liveness {
    /// The liveness of `g`.
    pub fn new(g: &Graph) -> Liveness {
        let (blocks, nodes) = (g.blocks.len(), g.nodes.len());
        let mut l = Liveness {
            live_in: vec![BitSet::new(nodes); blocks],
            live_out: vec![BitSet::new(nodes); blocks],
        };
        // What each phi takes from each predecessor never changes.
        for (b, block) in g.blocks.iter().enumerate() {
            for &n in &block.nodes {
                if g.node(n).op != Op::Phi {
                    break;
                }
                for (&p, &v) in block.preds.iter().zip(g.node(n).ins.iter()) {
                    l.live_out[p.index()].insert(v.index());
                }
            }
            debug_assert!(b < blocks);
        }
        // The sets only grow, so this ends.
        let mut changed = true;
        while changed {
            changed = false;
            for b in (0..blocks).rev() {
                let mut out = l.live_out[b].clone();
                for &s in &g.blocks[b].succs {
                    let mut from = l.live_in[s.index()].clone();
                    for &n in &g.blocks[s.index()].nodes {
                        if g.node(n).op != Op::Phi {
                            break;
                        }
                        from.remove(n.index());
                    }
                    out.union_with(&from);
                }
                let mut live = out.clone();
                l.live_out[b] = out;
                Liveness::walk(g, BlockId::at(b), &mut live, &mut |_, _| {});
                changed |= l.live_in[b].union_with(&live);
            }
        }
        l
    }

    fn walk(g: &Graph, b: BlockId, live: &mut BitSet, f: &mut dyn FnMut(NodeId, &BitSet)) {
        for &n in g.block(b).nodes.iter().rev() {
            if g.node(n).op == Op::Phi {
                break;
            }
            f(n, live);
            live.remove(n.index());
            for v in g.uses(n) {
                live.insert(v.index());
            }
        }
    }

    /// Calls `f` for each node of `b` that is no phi, from the last to the first, with the nodes
    /// that are live after it. The result of the node itself is in the set if it is used.
    pub fn live_after(&self, g: &Graph, b: BlockId, mut f: impl FnMut(NodeId, &BitSet)) {
        let mut live = self.live_out[b.index()].clone();
        Liveness::walk(g, b, &mut live, &mut f);
    }
}

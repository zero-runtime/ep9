//! The numbers of the nodes and the live ranges of the values.
//!
//! ```text
//!  number     block 0: 0 ........ 2n     block 1: ...
//!  node k     2k = its inputs are read ; 2k + 1 = its result is written
//!  range      [from, to): the value must be somewhere
//!  interval   the ranges of one value, sorted, with holes between them, and its uses
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | I1 | A value that is live into a loop header lives to the end of the last back edge |
//! | I2 | A phi starts at the start of its block; its input is used at the end of the predecessor |
//! | I3 | A value of a frame state is used at the node, and to the end of the node for a guard (rule K6) |
//! | I4 | Constants have no interval (rule K3) |

use crate::ir::analysis::Liveness;
use crate::ir::{BlockId, Graph, NodeId, Op};

/// A part of the number line: `from` is in it, `to` is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    /// The first number.
    pub from: u32,
    /// The number after the last one.
    pub to: u32,
}

/// The live ranges of one value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interval {
    /// The value.
    pub value: NodeId,
    /// Its ranges, sorted; two of them never touch.
    pub ranges: Vec<Range>,
    /// The numbers where the value is read, sorted.
    pub uses: Vec<u32>,
}

/// The numbers and the intervals of a graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Intervals {
    /// The number of each node (2k); `u32::MAX` for a dead one.
    pub at: Vec<u32>,
    /// The first and the end number of each block.
    pub blocks: Vec<Range>,
    /// One interval for each value that something reads, sorted by its start.
    pub list: Vec<Interval>,
}

/// The intervals of `g`.
pub fn intervals(g: &Graph, live: &Liveness) -> Intervals {
    let mut at = vec![u32::MAX; g.nodes.len()];
    let mut blocks = Vec::with_capacity(g.blocks.len());
    let mut next = 0;
    for b in &g.blocks {
        let from = next;
        for n in &b.nodes {
            at[n.index()] = next;
            next += 2;
        }
        blocks.push(Range { from, to: next });
    }
    let mut ranges: Vec<Vec<Range>> = vec![Vec::new(); g.nodes.len()];
    let mut uses: Vec<Vec<u32>> = vec![Vec::new(); g.nodes.len()];
    // From the last block to the first, so the ranges of a value come in falling order.
    for b in g.block_ids().rev() {
        let span = blocks[b.index()];
        for v in live.live_out[b.index()].iter() {
            add(&mut ranges[v], span);
        }
        for s in &g.block(b).succs {
            for v in phi_inputs(g, b, *s) {
                uses[v.index()].push(span.to);
            }
        }
        for &n in g.block(b).nodes.iter().rev() {
            let number = at[n.index()];
            // A phi is there from the start of its block.
            let from = if g.node(n).op == Op::Phi {
                span.from
            } else {
                number + 1
            };
            if let Some(r) = ranges[n.index()].last_mut()
                && r.from < from
                && from < r.to
            {
                r.from = from;
            }
            if g.node(n).op == Op::Phi {
                continue;
            }
            let end = if g.node(n).op.is_guard() {
                number + 2
            } else {
                number + 1
            };
            for &v in g.node(n).ins.iter() {
                add(
                    &mut ranges[v.index()],
                    Range {
                        from: span.from,
                        to: number + 1,
                    },
                );
                uses[v.index()].push(number);
            }
            for v in g.frame_of(n).into_iter().flat_map(|s| s.values()) {
                add(
                    &mut ranges[v.index()],
                    Range {
                        from: span.from,
                        to: end,
                    },
                );
                uses[v.index()].push(number);
            }
        }
    }
    let mut list: Vec<Interval> = Vec::new();
    for (i, (mut ranges, mut uses)) in ranges.into_iter().zip(uses).enumerate() {
        let value = NodeId::at(i);
        if uses.is_empty() || g.const_node(value) {
            continue;
        }
        ranges.reverse();
        uses.sort_unstable();
        uses.dedup();
        list.push(Interval {
            value,
            ranges,
            uses,
        });
    }
    list.sort_by_key(|i| (i.ranges.first().map_or(0, |r| r.from), i.value));
    Intervals { at, blocks, list }
}

/// The values that the phis of `to` take from `from`.
fn phi_inputs(g: &Graph, from: BlockId, to: BlockId) -> impl Iterator<Item = NodeId> + '_ {
    let block = g.block(to);
    let edge = block.preds.iter().position(|&p| p == from);
    block
        .nodes
        .iter()
        .take_while(|&&n| g.node(n).op == Op::Phi)
        .filter_map(move |&n| g.node(n).ins.get(edge?).copied())
}

/// Adds a range that starts at or before every range of the list (which is in falling order), and
/// joins it with those that it touches.
fn add(list: &mut Vec<Range>, mut r: Range) {
    while let Some(last) = list.last() {
        if last.from > r.to {
            break;
        }
        r.from = r.from.min(last.from);
        r.to = r.to.max(last.to);
        list.pop();
    }
    list.push(r);
}

impl Graph {
    /// True for a node that [`Loc::Const`](super::Loc::Const) can name: an immediate, with no input.
    pub fn const_node(&self, n: NodeId) -> bool {
        matches!(
            self.node(n).op,
            Op::Const(_) | Op::ConstInt32(_) | Op::ConstFloat64(_)
        )
    }
}

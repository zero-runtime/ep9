//! Takes out the checks of int32 operations whose result only bit operations read ([`crate::ir::low`]).
//!
//! ```text
//!   m = x * y   state A { x, y }        MulLow             the state of a check below names m: then that
//!   l = m + z   state B { m, z }        AddLow             check gets the state of an earlier one, A. T0
//!   h = a[i]    state C { l, i }        state A            does m and l again: nothing has an effect from
//!   k = l & 15                                             A to there
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | T1 | Only operations whose check the ranges leave there. The caller runs this pass before it takes those checks out |
//! | T2 | A check gets the state of one above it, on the one way to it, with no effect and no safepoint between: to run those instructions again gives the same values. The search stops at the header of the loop, whose own state is the last one that it asks |
//! | T3 | Of the states that name no such value, the one with the fewest values that the old state does not name: each of them has to live longer. It keeps its slot, so an exit counts where the check is |
//! | T4 | A product that is an int32 but may be -0 takes part too: with no state that names it, no use may be able to tell -0 from 0 |

use crate::ir::analysis::{Analysis, BitSet};
use crate::ir::low::{not_exact, reads_low};
use crate::ir::range::{Ranges, uses_zero};
use crate::ir::{FrameId, Graph, Guard, NodeId, Op, Safepoint};

/// How many blocks the search of an earlier state goes up.
const FAR: usize = 6;

/// An operation with the check that it had.
pub struct Changed {
    node: NodeId,
    op: Op,
    guard: Option<Guard>,
    frame: Option<FrameId>,
}

/// Changes the operations of `work` that can be of this kind. The ranges of `g` are new after that, and
/// [`exact`] has to ask them.
pub fn run(g: &mut Graph, a: &Analysis, work: &[NodeId], ranges: &Ranges<'_>) -> Vec<Changed> {
    let (mut low, mut zero) = (BitSet::new(g.nodes.len()), BitSet::new(g.nodes.len()));
    let mut list: Vec<NodeId> = Vec::new();
    let mut tells = None;
    for &n in work {
        let Op::Int32(op) = g.node(n).op else {
            continue;
        };
        // Rule T1.
        let Some(l) = ranges.leaves(g, n).filter(|l| l.outside || l.zero) else {
            continue;
        };
        if op.low().is_none() {
            continue;
        }
        low.insert(n.index());
        list.push(n);
        let blind = !tells.get_or_insert_with(|| uses_zero(g))[n.index()];
        if l.zero && blind {
            zero.insert(n.index());
        }
    }
    if list.is_empty() {
        return Vec::new();
    }
    let uses: Vec<(NodeId, usize, NodeId)> = g
        .order()
        .flat_map(|n| {
            let ins = g.node(n).ins.iter().enumerate();
            ins.map(move |(i, &v)| (n, i, v))
        })
        .filter(|u| low.contains(u.2.index()))
        .collect();
    let states: Vec<NodeId> = (g.order())
        .filter(|&n| {
            let named = |f| g.frame(f).values().any(|v| low.contains(v.index()));
            g.node(n).frame.is_some_and(named)
        })
        .collect();
    let entries: Vec<NodeId> = (g.block_ids())
        .filter_map(|b| g.block(b).entry)
        .flat_map(|f| g.frame(f).values())
        .collect();
    for v in entries {
        low.remove(v.index());
        zero.remove(v.index());
    }
    // Each round takes at least one value out, so this ends.
    let mut moved: Vec<(NodeId, FrameId)> = Vec::new();
    loop {
        let mut changed = false;
        for &(n, i, v) in uses.iter().rev() {
            let reads = reads_low(g.node(n).op, i) || low.contains(n.index());
            if !reads && low.contains(v.index()) {
                low.remove(v.index());
                changed = true;
            }
        }
        if changed {
            continue;
        }
        moved.clear();
        for &n in &states {
            let Some(own) = g.node(n).frame.filter(|_| !low.contains(n.index())) else {
                continue;
            };
            let named = |v: &NodeId| low.contains(v.index()) || zero.contains(v.index());
            let bad: Vec<NodeId> = g.frame(own).values().filter(named).collect();
            if bad.is_empty() {
                continue;
            }
            let fine = |f: FrameId| !g.frame(f).values().any(|v| named(&v));
            match earlier(g, a, n, fine) {
                Some(f) => moved.push((n, f)),
                None => {
                    for v in bad {
                        low.remove(v.index());
                        zero.remove(v.index());
                    }
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            break;
        }
    }
    for (n, f) in moved {
        g.node_mut(n).frame = Some(f);
    }
    let mut out = Vec::new();
    for n in list.into_iter().filter(|n| low.contains(n.index())) {
        let node = g.node_mut(n);
        let op = match node.op {
            Op::Int32(op) => op.low(),
            _ => None,
        };
        let Some(op) = op else { continue };
        out.push(Changed {
            node: n,
            op: node.op,
            guard: node.guard.take(),
            frame: node.frame.take(),
        });
        node.op = Op::Int32(op);
    }
    out
}

/// Gives the operations their checks again that the ranges `ranges` of the new graph do not prove to be exact
/// (rule L3), and the inputs that those read.
pub fn exact(g: &mut Graph, ranges: &Ranges<'_>, changed: &[Changed]) {
    loop {
        let mut back = not_exact(g, ranges);
        if back.is_empty() {
            return;
        }
        while let Some(n) = back.pop() {
            let Some(old) = changed.iter().find(|c| c.node == n) else {
                continue;
            };
            let node = g.node_mut(n);
            if node.op == old.op {
                continue;
            }
            (node.op, node.guard, node.frame) = (old.op, old.guard, old.frame);
            let state = old.frame.map(|f| g.frame(f).values().collect::<Vec<_>>());
            back.extend(
                g.node(n)
                    .ins
                    .iter()
                    .copied()
                    .chain(state.into_iter().flatten()),
            );
        }
    }
}

/// Rules T2 and T3: a state above `n` that `fine` takes.
fn earlier(g: &Graph, a: &Analysis, n: NodeId, fine: impl Fn(FrameId) -> bool) -> Option<FrameId> {
    if !g.node(n).op.is_guard() || g.node(n).op.is_effect() {
        return None;
    }
    let own = g.node(n).frame?;
    let old: Vec<NodeId> = g.frame(own).values().collect();
    let mut best: Option<(usize, FrameId)> = None;
    let mut ask = |f: FrameId| {
        if f == own || g.frame(f).bc > g.frame(own).bc || !fine(f) {
            return;
        }
        let new = g.frame(f).values();
        let more = new
            .filter(|v| !old.contains(v) && !g.const_node(*v))
            .count();
        if best.is_none_or(|(m, _)| more < m) {
            best = Some((more, f));
        }
    };
    let mut b = g.node(n).block;
    let mut above = g.block(b).nodes.iter().rposition(|&m| m == n)?;
    for _ in 0..FAR {
        for &m in g.block(b).nodes[..above].iter().rev() {
            let node = g.node(m);
            if node.op.is_effect() || node.op.safepoint() != Safepoint::None {
                return best.map(|b| b.1);
            }
            if let Some(f) = node.frame {
                ask(f);
            }
        }
        if a.loop_at(b).is_some() {
            if let Some(f) = g.block(b).entry {
                ask(f);
            }
            break;
        }
        let &[p] = &g.block(b).preds[..] else { break };
        (b, above) = (p, g.block(p).nodes.len());
    }
    best.map(|b| b.1)
}

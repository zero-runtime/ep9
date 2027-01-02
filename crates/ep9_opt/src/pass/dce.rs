//! Takes away the nodes that nothing uses.
//!
//! ```text
//!  roots: guards, safepoints, terminators, effects ──inputs and states──> marked ; the rest goes
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | D1 | A guard stays, also with no use: the instruction that it stands for can throw or run JS when the check fails ([`crate::ir::Op::removable`]) |
//! | D2 | A state that names a box takes the value in the box: the exit and the sync box it again with no allocation. So a box that only states use goes away |
//! | D3 | The entry state of a loop header keeps nothing alive: it loses the registers whose values go away (rule G7 of the graph) |
//! | D4 | The first value of a field of a new object is there as long as the object is ([`Op::InitField`]). So an object that only they use goes away with them |

use crate::ir::analysis::BitSet;
use crate::ir::{Graph, NodeId, Op};

/// Takes away the unused nodes of `g`. It gives their number.
pub fn run(g: &mut Graph) -> usize {
    for i in 0..g.frames.len() {
        let mut state = core::mem::take(&mut g.frames[i]);
        for (_, v) in &mut state.regs {
            *v = unboxed(g, *v);
        }
        state.acc = state.acc.map(|v| unboxed(g, v));
        for (_, v) in state.objects.iter_mut().flat_map(|o| &mut o.fields) {
            *v = unboxed(g, *v);
        }
        g.frames[i] = state;
    }
    let mut marked = BitSet::new(g.nodes.len());
    let mut work: Vec<NodeId> = g.order().filter(|&n| !g.node(n).op.removable()).collect();
    for n in &work {
        marked.insert(n.index());
    }
    let first = |g: &Graph, n: &NodeId| matches!(g.node(*n).op, Op::InitField { .. });
    let mut fields: Vec<NodeId> = g.order().filter(|n| first(g, n)).collect();
    loop {
        while let Some(n) = work.pop() {
            let uses: Vec<NodeId> = g.uses(n).collect();
            for v in uses {
                if marked.insert(v.index()) {
                    work.push(v);
                }
            }
        }
        // Rule D4.
        fields.retain(|&n| {
            let has = g
                .node(n)
                .ins
                .first()
                .is_some_and(|o| marked.contains(o.index()));
            if has {
                marked.insert(n.index());
                work.push(n);
            }
            !has
        });
        if work.is_empty() {
            break;
        }
    }
    let mut gone = 0;
    for b in 0..g.blocks.len() {
        if let Some(entry) = g.blocks[b].entry {
            let mut state = g.frame(entry).clone();
            state.regs.retain(|(_, v)| marked.contains(v.index()));
            state.acc = state.acc.filter(|v| marked.contains(v.index()));
            state.objects.clear();
            if state != *g.frame(entry) {
                g.blocks[b].entry = Some(g.add_frame(state));
            }
        }
        let nodes = core::mem::take(&mut g.blocks[b].nodes);
        let (keep, drop): (Vec<NodeId>, Vec<NodeId>) =
            nodes.into_iter().partition(|n| marked.contains(n.index()));
        gone += drop.len();
        for n in drop {
            g.node_mut(n).live = false;
        }
        g.blocks[b].nodes = keep;
    }
    gone
}

/// The value in a box.
fn unboxed(g: &Graph, v: NodeId) -> NodeId {
    let n = g.node(v);
    match (n.op, n.ins.first()) {
        (Op::BoxInt32 | Op::BoxFloat64 | Op::BoxBool, Some(&i)) => i,
        _ => v,
    }
}

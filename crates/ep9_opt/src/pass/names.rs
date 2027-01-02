//! Lets the states below a check name the checked value, so that the value from before the check can go.
//!
//! ```text
//!   v = LoadElement a, i            v = ...                    only the check reads v
//!   c = CheckArray v                c = CheckArray v           c takes the register of v: no move, and one
//!   LoadElement c, j ; state v      LoadElement c, j ; state c    value less lives
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | N1 | Only for a value that one check reads and nothing else but states. The two nodes have one JS value (rule F5 of `ir/frame.rs`) |
//! | N2 | Only in the states of the nodes that the check dominates. The state of a safepoint takes a tagged check only: its values are stored as they are |
//! | N3 | The entry state of a loop header stays as it is |

use crate::ir::analysis::Analysis;
use crate::ir::{FrameId, Graph, NodeId, Repr, Safepoint};

/// Changes the states of `g`.
pub fn run(g: &mut Graph) {
    // By value: how often a node reads it, and the check that does.
    let mut reads: Vec<(u32, Option<NodeId>)> = vec![(0, None); g.nodes.len()];
    let mut any = false;
    for n in g.order() {
        let node = g.node(n);
        let check = node.op.is_guard()
            && node.op.same_js_value()
            && node.repr != Repr::None
            && g.may_be_in_state(n);
        for &v in node.ins.iter() {
            reads[v.index()].0 += 1;
            if check {
                reads[v.index()].1 = Some(n);
                any = true;
            }
        }
    }
    if !any {
        return;
    }
    let mut place = vec![0u32; g.nodes.len()];
    for b in g.block_ids() {
        for (i, &n) in (0u32..).zip(&g.block(b).nodes) {
            place[n.index()] = i;
        }
    }
    let a = Analysis::new(g);
    // The states that are there already: the old one, the new one.
    let mut made: Vec<(FrameId, FrameId)> = Vec::new();
    let order: Vec<NodeId> = g.order().filter(|&n| g.node(n).frame.is_some()).collect();
    for n in order {
        let Some(old) = g.node(n).frame else { continue };
        let (block, safe) = (g.node(n).block, g.node(n).op.safepoint() != Safepoint::None);
        let name = |v: NodeId| match reads[v.index()] {
            (1, Some(c)) => {
                let at = g.node(c).block;
                let above = match at == block {
                    true => place[c.index()] < place[n.index()],
                    false => a.dominates(at, block),
                };
                if above && (!safe || g.node(c).repr == Repr::Tagged) {
                    c
                } else {
                    v
                }
            }
            _ => v,
        };
        let mut state = g.frame(old).clone();
        for (_, v) in &mut state.regs {
            *v = name(*v);
        }
        state.acc = state.acc.map(name);
        if state == *g.frame(old) {
            continue;
        }
        let near = made.iter().rev().take(8);
        let same = near
            .copied()
            .find(|&(o, f)| o == old && *g.frame(f) == state);
        let new = match same {
            Some((_, f)) => f,
            None => {
                let f = g.add_frame(state);
                made.push((old, f));
                f
            }
        };
        g.node_mut(n).frame = Some(new);
    }
}

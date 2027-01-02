//! Keeps the budget of the isolate in a register through an innermost loop with no step in it.
//!
//! ```text
//!  before   pre ──> header ──> body ──> latch: Poll                    a load, a store and a compare in each round
//!                     └──> out
//!  after    pre: b0 = BudgetLoad ──> header: b = phi(b0, b1) ──> body ──> latch: b1 = BudgetPoll b      1 compare
//!                                      └──> out: BudgetStore b
//!           a check in the loop fails: its stub writes b first
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | B1 | The poll comes in the same round as before, and each unit is charged once: the register is the budget, not a second counter. Only this thread writes the word. A request to end the program or to pause it is another word, which the poll reads, so it waits no longer than before |
//! | B2 | Only in a loop where no other code reads or writes the budget: no safepoint but the poll and the slow arm of a [`Op::StoreElement`] or a [`Op::GrowElement`]. That arm runs one store into an array with no JS, which takes no unit; it writes the word before the call, since the step can end the frame |
//! | B3 | Each way out of the loop writes the word: the block behind an edge out, which has no other predecessor (rule G3), and the stub of each check ([`FrameState::budget`](crate::ir::FrameState::budget)) |
//! | B4 | Inner loops only. The loop around one pays the load and the store once for each of its rounds, which is what one poll costs |
//! | B5 | The last pass: no other pass has to know the 3 ops |

use crate::ir::analysis::{Analysis, Loop};
use crate::ir::{BlockId, FrameId, Graph, NodeId, Op, Repr, Safepoint, Trust, Ty};

/// Moves the budget of each loop that rule B2 allows.
pub fn run(g: &mut Graph) {
    let a = Analysis::new(g);
    for (i, l) in a.loops.iter().enumerate() {
        let inner = a.loops.iter().all(|m| m.parent != Some(i));
        if let Some(found) = inner.then(|| find(g, l)).flatten() {
            change(g, l, &found);
        }
    }
}

/// What the change of one loop needs.
struct Found {
    pre: BlockId,
    poll: NodeId,
    slot: u32,
    /// The blocks behind the edges out.
    out: Vec<BlockId>,
}

fn find(g: &Graph, l: &Loop) -> Option<Found> {
    let ([latch], pre) = (&l.back_edges[..], l.preheader?) else {
        return None;
    };
    let mut poll = None;
    for &b in &l.blocks {
        for &n in &g.block(b).nodes {
            match g.node(n).op {
                Op::Poll { slot } if poll.is_none() && b == *latch => poll = Some((n, slot)),
                Op::StoreElement { .. } | Op::GrowElement { .. } => {}
                op if op.safepoint() == Safepoint::None => {}
                _ => return None,
            }
        }
    }
    let (poll, slot) = poll?;
    let mut out = Vec::new();
    for &b in &l.blocks {
        for &to in &g.block(b).succs {
            if l.blocks.binary_search(&to).is_err() {
                if b == *latch || g.block(to).preds.len() != 1 {
                    return None;
                }
                out.push(to);
            }
        }
    }
    Some(Found {
        pre,
        poll,
        slot,
        out,
    })
}

fn change(g: &mut Graph, l: &Loop, found: &Found) {
    let bc = g.node(found.poll).bc;
    let load = g.push(found.pre, g.block(found.pre).bc, Op::BudgetLoad, &[]);
    g.place_at_end(load, found.pre);
    let next = g.node_mut(found.poll);
    next.op = Op::BudgetPoll { slot: found.slot };
    (next.repr, next.ty, next.trust) = (Repr::Tagged, Ty::OTHER, Trust::Unknown);
    let ins: Vec<NodeId> = (g.block(l.header).preds.iter())
        .map(|&p| if p == found.pre { load } else { found.poll })
        .collect();
    let now = g.push(l.header, bc, Op::Phi, &ins);
    first(g, now, l.header);
    g.set_ins(found.poll, &[now]);
    // Rule B3.
    for &to in &found.out {
        let store = g.push(to, g.block(to).bc, Op::BudgetStore, &[now]);
        first(g, store, to);
    }
    let mut frames: Vec<(FrameId, FrameId)> = Vec::new();
    for &b in &l.blocks {
        for i in 0..g.block(b).nodes.len() {
            let n = g.block(b).nodes[i];
            let Some(old) = g.node(n).frame.filter(|_| g.node(n).op.is_guard()) else {
                continue;
            };
            let new = match frames.iter().find(|f| f.0 == old) {
                Some(f) => f.1,
                None => {
                    let mut state = g.frame(old).clone();
                    state.budget = Some(now);
                    let new = g.add_frame(state);
                    frames.push((old, new));
                    new
                }
            };
            g.node_mut(n).frame = Some(new);
        }
    }
}

/// Moves the last node of `b` to its start, below the phis if it is none.
fn first(g: &mut Graph, n: NodeId, b: BlockId) {
    let phis = match g.node(n).op {
        Op::Phi => 0,
        _ => {
            let phi = |&m: &NodeId| g.node(m).op == Op::Phi;
            g.block(b).nodes.iter().take_while(|n| phi(n)).count()
        }
    };
    let nodes = &mut g.blocks[b.index()].nodes;
    nodes.retain(|&m| m != n);
    nodes.insert(phis, n);
}

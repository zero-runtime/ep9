//! Uses a node again where the same one holds already: one check of a shape for each object between
//! two effects, one load of a field until a store of that field.
//!
//! ```text
//!  build: a loop starts with nothing          gvn: a loop starts with what its body keeps
//!
//!    c1 = CheckShapes(S) o                      c1 = CheckShapes(S) o
//!    x1 = LoadField(+24) c1                     x1 = LoadField(+24) c1
//!    loop:                                      loop:
//!      c2 = CheckShapes(S) o                      (c1)
//!      x2 = LoadField(+24) c2                     (x1, if no store in the loop is at +24)
//!      StoreField(+32) c2, ..                     StoreField(+32) c1, ..
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | N1 | A node goes away only if the same op on the same inputs is on **every** path to it, with no node between that ends it. [`Graph::keeps`] says which node ends which; for a loop, all nodes of its body say it. The tables are those of `build` ([`Memo`]) |
//! | N2 | The state of a guard that goes away goes with it. The guard above leaves in the cases where this one would, at an earlier instruction, and T0 runs from there |
//! | N3 | The value that takes the place has the same form. A forwarded value with another form (the double that a store put into the field) stays a load |
//! | N4 | A value lives on over a JS call only if its JS value is in the state of the call (rule V5) |
//! | N5 | A compare is not taken from above: it is one instruction with its `Branch` |
//! | N6 | A store whose value is no cell for certain after `repr` needs no barrier, so it is no safepoint |

use crate::ir::analysis::Analysis;
use crate::ir::{BlockId, Graph, JsValue, NodeId, Op, Repr, Safepoint, Ty};
use crate::pass::forms::Subst;

use crate::build::memo::Memo;

/// Takes out the checks and the loads that are there already.
pub fn run(g: &mut Graph) {
    let a = Analysis::new(g);
    let writers = g.loop_writers(&a);
    let mut subst = Subst::new(g);
    let mut out: Vec<Option<Memo>> = vec![None; g.blocks.len()];
    let mut changed = false;
    for b in g.block_ids() {
        // The blocks are in the order of the bytecode: each edge but a back edge comes from above.
        let mut above = g.block(b).preds.iter().filter(|&&p| !a.is_back_edge(p, b));
        let known = |p: &BlockId| out[p.index()].clone().unwrap_or_default();
        let mut memo = above.next().map(known).unwrap_or_default();
        above.for_each(|p| memo.join(&known(p)));
        if let Some((_, w)) = writers.iter().find(|w| w.0 == b) {
            memo.enter_known_loop(g, w);
        }
        for n in g.block(b).nodes.clone() {
            if g.node(n).op != Op::Phi {
                for i in 0..g.node(n).ins.len() {
                    let v = subst.get(g.node(n).ins[i]);
                    g.node_mut(n).ins[i] = v;
                }
            }
            changed |= no_barrier(g, n);
            if let Some(same) = visit(g, &mut memo, n) {
                subst.set(n, same);
                changed = true;
            }
        }
        out[b.index()] = Some(memo);
    }
    if changed {
        subst.apply(g);
        g.settle();
    }
}

/// Rule N6.
fn no_barrier(g: &mut Graph, n: NodeId) -> bool {
    let node = g.node(n);
    let (op, guard) = (node.op, node.op.is_guard());
    let value = |g: &Graph| node.ins.get(1).map(|&v| (g.node(v).repr, g.node(v).ty));
    let new = match op {
        Op::StoreField { at, barrier: true } => Op::StoreField { at, barrier: false },
        Op::StoreContextSlot {
            depth,
            index,
            barrier: true,
        } => Op::StoreContextSlot {
            depth,
            index,
            barrier: false,
        },
        Op::StoreCases {
            cases,
            barrier: true,
        } => Op::StoreCases {
            cases,
            barrier: false,
        },
        _ => return false,
    };
    let cell = value(g).is_none_or(|(r, ty)| r == Repr::Tagged && !ty.disjoint(Ty::CELL));
    if cell {
        return false;
    }
    let node = g.node_mut(n);
    node.op = new;
    if !guard {
        debug_assert_eq!(new.safepoint(), Safepoint::None);
        node.frame = None;
    }
    true
}

/// The node that is `n` already. Else `n` goes into the tables.
fn visit(g: &Graph, memo: &mut Memo, n: NodeId) -> Option<NodeId> {
    let node = g.node(n);
    let op = node.op;
    match op {
        Op::Phi | Op::Param(_) | Op::SlotLoad(_) => return None,
        // Two new objects are two. Each has its shape from the start.
        Op::NewObject { shape, .. } => {
            memo.add_shape(g, n, shape, n);
            return None;
        }
        Op::InitField { at } => {
            if let [object, value] = node.ins[..] {
                memo.add(g, at.load(), &[object], value);
            }
            return None;
        }
        Op::CallAny => {
            let state = g.frame_of(n);
            // The accumulator is no home: `new.target` of a construct is gone after it.
            let homes: Vec<JsValue> = state
                .into_iter()
                .flat_map(|s| s.regs.iter().map(|&(_, v)| g.js(v)))
                .collect();
            // The result of a guard of a constant is no constant node, so it needs a home too.
            memo.call(|v| g.const_node(v) || homes.contains(&g.js(v)));
            return None;
        }
        Op::Step { .. } | Op::StepBranch { .. } | Op::LeaveT0 => {
            memo.step();
            return None;
        }
        Op::CheckShapes(ids) => {
            let object = *node.ins.first()?;
            if let Some(same) = memo.shape(g, object, ids) {
                return Some(same);
            }
            memo.add_shape(g, object, ids, n);
            return None;
        }
        _ if op.is_effect() => {
            memo.store(g, n);
            return None;
        }
        _ => {}
    }
    // Rule N5; a raw word has its place from `hoist`.
    let form = matches!(node.repr, Repr::Tagged | Repr::Int32 | Repr::Float64);
    if !form || op.is_terminator() || g.const_node(n) {
        return None;
    }
    match memo.find(g, op, &node.ins) {
        // Rule N3.
        Some(same) if g.node(same).repr == node.repr => Some(same),
        _ => {
            memo.add(g, op, &node.ins, n);
            None
        }
    }
}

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
use crate::ir::{BlockId, FloatOp, Graph, JsValue, NodeId, Op, Repr, Safepoint, Ty};
use crate::pass::forms::Subst;

use crate::build::memo::Memo;

/// Takes out the checks and the loads that are there already.
pub fn run(g: &mut Graph) {
    let a = Analysis::new(g);
    let writers = g.loop_writers(&a);
    let mut subst = Subst::new(g);
    let mut out: Vec<Option<Memo>> = vec![None; g.blocks.len()];
    let mut changed = false;
    // Same-block unboxed values written to a field whose LoadField was kept as Tagged,
    // so an immediate CheckInt32/CheckNumber/CheckBool on that LoadField can forward directly.
    let mut forwarded: Vec<Option<NodeId>> = vec![None; g.nodes.len()];
    let has_any_call = g.order().any(|m| g.node(m).op.is_js_call());
    for b in g.block_ids() {
        // The blocks are in the order of the bytecode: each edge but a back edge comes from above.
        let mut above = g.block(b).preds.iter().filter(|&&p| !a.is_back_edge(p, b));
        let known = |p: &BlockId| out[p.index()].clone().unwrap_or_default();
        let mut memo = above.next().map(known).unwrap_or_default();
        above.for_each(|p| memo.join(&known(p)));
        if let Some((_, w)) = writers.iter().find(|w| w.0 == b) {
            memo.enter_known_loop(g, w);
        }
        let mut seen_call = false;
        for n in g.block(b).nodes.clone() {
            if g.node(n).op != Op::Phi {
                for i in 0..g.node(n).ins.len() {
                    let v = subst.get(g.node(n).ins[i]);
                    g.node_mut(n).ins[i] = v;
                }
            }
            changed |= no_barrier(g, n);
            changed |= simplify_float(g, n);
            if g.node(n).op.is_js_call() {
                seen_call = true;
            }
            if !seen_call && let Some(fwd) = forward_unboxed(g, &a, &forwarded, n, b, has_any_call)
            {
                subst.set(n, fwd);
                changed = true;
                continue;
            }
            if let Some(same) = visit(g, &mut memo, &mut forwarded, n) {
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

/// Bit-exact IEEE-754 float64 strength reductions:
/// - `2.0 * x` / `x * 2.0` -> `x + x` (exact for all f64 including +-0, NaN, +-Inf, subnormals)
/// - `x / (exact normal power of 2 with normal reciprocal)` -> `x * (1.0 / c)`
fn simplify_float(g: &mut Graph, n: NodeId) -> bool {
    let node = g.node(n);
    match (node.op, &node.ins[..]) {
        (Op::Float64(FloatOp::Mul), &[a, b]) => {
            let two = 2.0f64.to_bits();
            let other = if matches!(g.node(a).op, Op::ConstFloat64(bits) if bits == two) {
                Some(b)
            } else if matches!(g.node(b).op, Op::ConstFloat64(bits) if bits == two) {
                Some(a)
            } else {
                None
            };
            if let Some(x) = other {
                g.node_mut(n).op = Op::Float64(FloatOp::Add);
                g.set_ins(n, &[x, x]);
                return true;
            }
            false
        }
        (Op::Float64(FloatOp::Div), &[a, b]) => {
            let Op::ConstFloat64(bits) = g.node(b).op else {
                return false;
            };
            let c = f64::from_bits(bits);
            if !c.is_normal() || (bits & 0x000f_ffff_ffff_ffff) != 0 {
                return false;
            }
            let inv = 1.0 / c;
            if !inv.is_normal() {
                return false;
            }
            let block = g.node(n).block;
            let bc = g.node(n).bc;
            let k = g.push(block, bc, Op::ConstFloat64(inv.to_bits()), &[]);
            // Place the new constant right before `n` so dominance holds.
            let nodes = &mut g.blocks[block.index()].nodes;
            nodes.retain(|&m| m != k);
            if let Some(pos) = nodes.iter().position(|&m| m == n) {
                nodes.insert(pos, k);
            } else {
                nodes.push(k);
            }
            g.node_mut(n).op = Op::Float64(FloatOp::Mul);
            g.set_ins(n, &[a, k]);
            true
        }
        _ => false,
    }
}

/// Forwards an unboxed field store directly into a same-block CheckInt32/CheckNumber/CheckBool,
/// provided replacing `n` with `val` (which has a different `JsValue` than `LoadField`) cannot
/// violate `Rule::State` (`Step`/`StepBranch`/`LeaveT0` acc), `Rule::Hoist` (V8 preheader/entry),
/// or `Rule::CallHome` (V5 across `CallAny`).
fn forward_unboxed(
    g: &Graph,
    a: &Analysis,
    forwarded: &[Option<NodeId>],
    n: NodeId,
    b: BlockId,
    has_any_call: bool,
) -> Option<NodeId> {
    let node = g.node(n);
    let want = match node.op {
        Op::CheckInt32 => Repr::Int32,
        Op::CheckNumber => Repr::Float64,
        Op::CheckBool => Repr::Bool,
        _ => return None,
    };
    let load = *node.ins.first()?;
    if g.node(load).block != b {
        return None;
    }
    let val = (*forwarded.get(load.index())?)?;
    if g.node(val).repr != want {
        return None;
    }
    if g.js(val) != g.js(n) && !safe_js_change(g, a, n, val, b, has_any_call) {
        return None;
    }
    Some(val)
}

/// True if substituting `n -> val` (with `g.js(val) != g.js(n)`) preserves `Rule::State`,
/// `Rule::Hoist` (V8), and `Rule::CallHome` (V5).
fn safe_js_change(
    g: &Graph,
    a: &Analysis,
    n: NodeId,
    val: NodeId,
    b: BlockId,
    has_any_call: bool,
) -> bool {
    // Never change a value named in any loop entry state (V8).
    if g.block_ids()
        .filter_map(|blk| g.block(blk).entry)
        .any(|f| g.frame(f).values().any(|v| v == n))
    {
        return false;
    }
    // Never change a value named in a loop-preheader guard with the header's bc (V8).
    for l in &a.loops {
        let Some(pre) = l.preheader else { continue };
        let h_bc = g.block(l.header).bc;
        for &m in &g.block(pre).nodes {
            if let Some(s) = g.frame_of(m)
                && s.inline.is_none()
                && s.bc == h_bc
                && s.values().any(|v| v == n)
            {
                return false;
            }
        }
    }
    // Never change `state.acc` of `Step`/`StepBranch`/`LeaveT0` (`Rule::State`) or any `CallAny`
    // state (V5, where `n` may provide the home for `load`).
    for m in g.order() {
        let op = g.node(m).op;
        if let Some(s) = g.frame_of(m) {
            if matches!(op, Op::Step { .. } | Op::StepBranch { .. } | Op::LeaveT0)
                && s.acc == Some(n)
            {
                return false;
            }
            if op.is_js_call() && s.values().any(|v| v == n) {
                return false;
            }
        }
    }
    // If any `CallAny` exists and `val` is non-constant, only forward when every use of `n`
    // stays in `b` strictly before any `CallAny` in `b` (never crosses a `CallAny`, V5).
    if has_any_call && !g.const_node(val) {
        for blk in g.block_ids() {
            if blk == b {
                continue;
            }
            if g.block(blk)
                .nodes
                .iter()
                .any(|&m| g.uses(m).any(|v| v == n))
            {
                return false;
            }
        }
        let mut after_n = false;
        let mut hit_call = false;
        for &m in &g.block(b).nodes {
            if m == n {
                after_n = true;
                continue;
            }
            let uses_n = g.uses(m).any(|v| v == n);
            if !after_n && uses_n {
                return false;
            }
            if after_n && hit_call && uses_n {
                return false;
            }
            if after_n && g.node(m).op.is_js_call() {
                hit_call = true;
            }
        }
    }
    true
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
fn visit(
    g: &Graph,
    memo: &mut Memo,
    forwarded: &mut Vec<Option<NodeId>>,
    n: NodeId,
) -> Option<NodeId> {
    let node = g.node(n);
    let op = node.op;
    match op {
        Op::Phi | Op::Param(_) | Op::SlotLoad(_) => return None,
        // Two new objects are two. Each has its shape from the start.
        Op::NewObject { shape, .. } => {
            memo.add_shape(g, n, shape, n);
            return None;
        }
        Op::CheckObject => {
            let object = *node.ins.first()?;
            if let JsValue::Node(raw) = g.js(object)
                && matches!(g.node(raw).op, Op::NewObject { .. })
            {
                return Some(object);
            }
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
        Some(same)
            if matches!(op, Op::LoadField { .. } | Op::LoadSlotsField { .. })
                && matches!(g.node(same).repr, Repr::Int32 | Repr::Float64 | Repr::Bool) =>
        {
            if forwarded.len() <= n.index() {
                forwarded.resize(n.index() + 1, None);
            }
            forwarded[n.index()] = Some(same);
            memo.add(g, op, &node.ins, n);
            None
        }
        _ => {
            memo.add(g, op, &node.ins, n);
            None
        }
    }
}

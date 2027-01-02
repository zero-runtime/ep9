//! Keeps the budget of the isolate in a register through an innermost loop with no step in it,
//! and strip-mines simple counted guard-free loops into bounded chunks (up to 4,096 turns per poll
//! check, charging exact units per H23/H29).
//!
//! ```text
//!  before      pre ──> header ──> body ──> latch: Poll                    1 load, 1 store, 1 cmp / turn
//!                        └──> out
//!  budget      pre: b0 = BudgetLoad ──> header: b = phi(b0, b1) ──> latch: b1 = BudgetPoll b
//!                                         └──> out: BudgetStore b
//!  strip-mine  pre: b0 = BudgetLoad ──> outer(i_o, b_o): i_o < limit ──> chunk_prep(ChunkEnd, ChunkBudget)
//!                                         │                                    │
//!                                         └──> out: BudgetStore b_o            v
//!                                                                        H(i): i < chunk_end (NO POLL!)
//!                                                                          │   └──> body ──> latch ──> H
//!                                                                          v
//!                                                                        chunk_done: b_after = ChunkPoll ──> outer
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | B1 | The poll comes in the same round as before, and each unit is charged once: the register is the budget, not a second counter. Only this thread writes the word. A request to end the program or to pause it is another word, which the poll reads, so it waits no longer than before |
//! | B2 | Only in a loop where no other code reads or writes the budget: no safepoint but the poll and the slow arm of a [`Op::StoreElement`] or a [`Op::GrowElement`]. That arm runs one store into an array with no JS, which takes no unit; it writes the word before the call, since the step can end the frame |
//! | B3 | Each way out of the loop writes the word: the block behind an edge out, which has no other predecessor (rule G3), and the stub of each check ([`FrameState::budget`](crate::ir::FrameState::budget)) |
//! | B4 | Inner loops only. The loop around one pays the load and the store once for each of its rounds, which is what one poll costs |
//! | B5 | The last pass: no other pass has to know the budget ops |

use ep9_facts::{ElementsKind, ElementsKindSet};

use crate::ir::analysis::{Analysis, Loop};
use crate::ir::{
    Block, BlockId, Cond, FrameId, FrameState, Graph, Int32Op, NodeId, Op, Repr, Safepoint, Stores,
    Trust, Ty,
};
use crate::pass::forms::insert_blocks;

/// Moves the budget of each loop that rule B2 allows, strip-mining simple counted guard-free loops.
pub fn run(g: &mut Graph) {
    // Strip-mining inserts blocks and renumbers BlockIds, so handle one strip-mined loop at a time,
    // tracking already-handled loops by their poll NodeId.
    let mut handled: Vec<NodeId> = Vec::new();
    loop {
        let a = Analysis::new(g);
        let mut did_strip = false;
        for (i, l) in a.loops.iter().enumerate() {
            let inner = a.loops.iter().all(|m| m.parent != Some(i));
            if !inner {
                continue;
            }
            let Some(found) = find(g, l) else {
                continue;
            };
            if handled.contains(&found.poll) {
                continue;
            }
            if strip_mine(g, &a, l, &found) {
                did_strip = true;
                break;
            }
            handled.push(found.poll);
            change(g, l, &found);
        }
        if !did_strip {
            break;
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

/// True if `n` is a `PackedDouble` in-bounds element load/store with hoisted `Op::Elements`
/// (never fails a guard and never calls out in real execution).
fn is_safe_packed_double(g: &Graph, l: &Loop, n: NodeId) -> bool {
    let packed = ElementsKindSet::of(ElementsKind::PackedDouble);
    let node = g.node(n);
    match node.op {
        Op::LoadElement {
            stores: Stores::Doubles,
            inside: true,
            ..
        } => {
            node.repr == Repr::Float64
                && node.ins.get(2).is_some_and(|&c| {
                    !l.blocks.contains(&g.node(c).block)
                        && g.node(c).op == Op::Elements { kinds: packed }
                })
        }
        Op::StoreElement {
            stores: Stores::Doubles,
            inside: true,
            ..
        } => {
            node.ins
                .get(2)
                .is_some_and(|&v| matches!(g.node(v).repr, Repr::Float64 | Repr::Int32))
                && node.ins.get(3).is_some_and(|&c| {
                    !l.blocks.contains(&g.node(c).block)
                        && g.node(c).op == Op::Elements { kinds: packed }
                })
        }
        _ => false,
    }
}

/// True if `n` is a `PackedInt32` in-bounds element load/store with hoisted `Op::Elements`
/// and `Repr::Int32` value (never fails a guard and never calls the slow arm).
fn is_safe_packed_int32(g: &Graph, l: &Loop, n: NodeId) -> bool {
    let packed = ElementsKindSet::of(ElementsKind::PackedInt32);
    let node = g.node(n);
    match node.op {
        Op::LoadElement {
            stores: Stores::Values,
            inside: true,
            ..
        } => {
            node.repr == Repr::Int32
                && node.ins.get(2).is_some_and(|&c| {
                    !l.blocks.contains(&g.node(c).block)
                        && g.node(c).op == Op::Elements { kinds: packed }
                })
        }
        Op::StoreElement {
            stores: Stores::Values,
            inside: true,
            ..
        } => {
            node.ins
                .get(2)
                .is_some_and(|&v| g.node(v).repr == Repr::Int32)
                && node.ins.get(3).is_some_and(|&c| {
                    !l.blocks.contains(&g.node(c).block)
                        && g.node(c).op == Op::Elements { kinds: packed }
                })
        }
        _ => false,
    }
}

/// Candidate for loop-invariant `PackedDouble` element promotion (`a[i] = a[i] + ...`).
struct Promote {
    load: NodeId,
    store: NodeId,
    arr: NodeId,
    idx: NodeId,
    val: NodeId,
    cell: NodeId,
}

fn find_promote(
    g: &Graph,
    a: &Analysis,
    l: &Loop,
    latch: BlockId,
    poll_state: &FrameState,
) -> Option<Promote> {
    let mut load = None;
    let mut store = None;
    let mut mem_ops = 0usize;
    for &b in &l.blocks {
        for &n in &g.block(b).nodes {
            match g.node(n).op {
                Op::LoadElement { .. } => {
                    mem_ops += 1;
                    load = Some(n);
                }
                Op::StoreElement { .. } => {
                    mem_ops += 1;
                    store = Some(n);
                }
                Op::GrowElement { .. } | Op::LoadView { .. } | Op::StoreView { .. } => return None,
                _ => {}
            }
        }
    }
    if mem_ops != 2 {
        return None;
    }
    let (load, store) = (load?, store?);
    if !is_safe_packed_double(g, l, load) || !is_safe_packed_double(g, l, store) {
        return None;
    }
    let [arr, idx, cell] = g.node(load).ins[..] else {
        return None;
    };
    let [arr2, idx2, val, cell2] = g.node(store).ins[..] else {
        return None;
    };
    if arr != arr2 || idx != idx2 || cell != cell2 || g.node(val).repr != Repr::Float64 {
        return None;
    }
    if l.blocks.contains(&g.node(arr).block)
        || l.blocks.contains(&g.node(idx).block)
        || l.blocks.contains(&g.node(cell).block)
    {
        return None;
    }
    let (lb, sb) = (g.node(load).block, g.node(store).block);
    if !a.dominates(sb, latch) || !a.dominates(lb, sb) {
        return None;
    }
    if lb == sb {
        let nodes = &g.block(lb).nodes;
        let lpos = nodes.iter().position(|&m| m == load)?;
        let spos = nodes.iter().position(|&m| m == store)?;
        if lpos >= spos {
            return None;
        }
    }
    if poll_state.values().any(|v| v == load) {
        return None;
    }
    Some(Promote {
        load,
        store,
        arr,
        idx,
        val,
        cell,
    })
}

/// Strip-mines a simple counted innermost loop into bounded chunks (<= 4096 turns) so the inner loop
/// has zero poll instructions and zero budget register pressure. Returns true if transformed.
fn strip_mine(g: &mut Graph, a: &Analysis, l: &Loop, found: &Found) -> bool {
    let ([latch], pre) = (&l.back_edges[..], found.pre) else {
        return false;
    };
    let latch = *latch;
    let h = l.header;
    if g.block(pre).succs[..] != [h] || g.block(latch).succs[..] != [h] {
        return false;
    }
    let header = g.block(h);
    if header.preds.len() != 2 || header.succs.len() != 2 {
        return false;
    }
    let Some(pre_pos) = header.preds.iter().position(|&p| p == pre) else {
        return false;
    };
    let Some(latch_pos) = header.preds.iter().position(|&p| p == latch) else {
        return false;
    };
    let Some(&br_node) = header.nodes.last() else {
        return false;
    };
    if g.node(br_node).op != Op::Branch {
        return false;
    }
    let Some(&cond_root) = g.node(br_node).ins.first() else {
        return false;
    };
    let (mut test, mut same) = (cond_root, true);
    let mut header_cond_nodes = vec![br_node];
    while g.node(test).op == Op::BoolNot {
        header_cond_nodes.push(test);
        let Some(&inner) = g.node(test).ins.first() else {
            return false;
        };
        (test, same) = (inner, !same);
    }
    header_cond_nodes.push(test);
    let (Op::CompareInt32(c), &[x, y]) = (g.node(test).op, &g.node(test).ins[..]) else {
        return false;
    };
    let c = if same { c } else { c.negate_int32() };
    let (iv, limit, body_succ, exit_normal) = match c {
        Cond::Lt => (x, y, header.succs[0], header.succs[1]),
        Cond::Gt => (y, x, header.succs[0], header.succs[1]),
        Cond::Ge => (x, y, header.succs[1], header.succs[0]),
        Cond::Le => (y, x, header.succs[1], header.succs[0]),
        _ => return false,
    };
    if !l.blocks.contains(&body_succ)
        || l.blocks.contains(&exit_normal)
        || g.block(exit_normal).preds[..] != [h]
        || l.blocks.contains(&g.node(limit).block)
    {
        return false;
    }
    // Keep header clean (only phis, constants, and the branch test).
    let mut header_consts: Vec<NodeId> = Vec::new();
    for &n in &header.nodes {
        let op = g.node(n).op;
        if op == Op::Phi || header_cond_nodes.contains(&n) {
            continue;
        }
        if g.const_node(n) {
            header_consts.push(n);
            continue;
        }
        return false;
    }
    // `exit_normal` will be reparented to `outer`, so `H` no longer dominates blocks outside
    // `in_inner_dom_pre`. Reject if any header condition node is used outside `in_inner_dom_pre`.
    let in_inner_dom_pre = |b: BlockId| l.blocks.contains(&b) || a.dominates(body_succ, b);
    for &cn in &header_cond_nodes[1..] {
        let used_outside = g.block_ids().any(|b| {
            if in_inner_dom_pre(b) {
                return false;
            }
            g.block(b)
                .entry
                .is_some_and(|f| g.frame(f).values().any(|v| v == cn))
                || g.block(b).nodes.iter().any(|&m| {
                    let node = g.node(m);
                    let in_use = if node.op == Op::Phi {
                        g.block(b)
                            .preds
                            .iter()
                            .zip(node.ins.iter())
                            .any(|(&pred, &v)| v == cn && !in_inner_dom_pre(pred))
                    } else {
                        node.ins.contains(&cn)
                    };
                    in_use
                        || node
                            .frame
                            .is_some_and(|f| g.frame(f).values().any(|v| v == cn))
                })
        });
        if used_outside {
            return false;
        }
    }
    // Verify `iv` is a header Int32 phi stepped by +1 (`AddIn`) on `latch`.
    if g.node(iv).op != Op::Phi || g.node(iv).block != h || g.node(iv).repr != Repr::Int32 {
        return false;
    }
    let iv_next = g.node(iv).ins[latch_pos];
    let is_one = |v: NodeId| matches!(g.node(v).op, Op::ConstInt32(1));
    let steps_by_one = match (g.node(iv_next).op, &g.node(iv_next).ins[..]) {
        (Op::Int32(Int32Op::AddIn), &[a0, b0]) => {
            (a0 == iv && is_one(b0)) || (b0 == iv && is_one(a0))
        }
        _ => false,
    };
    if !steps_by_one {
        return false;
    }
    // Require zero non-poll safepoints (except safe PackedDouble / PackedInt32 ops that never take slow arm).
    // Track whether any guard exists (for `ChunkBase` exit stubs) and whether any real failing guard
    // exists (which forbids delaying promoted `a[i]` stores to `chunk_done`).
    let mut has_any_guard = false;
    let mut has_real_guard = false;
    for &b in &l.blocks {
        for &n in &g.block(b).nodes {
            if n == found.poll {
                continue;
            }
            let op = g.node(n).op;
            if is_safe_packed_double(g, l, n) || is_safe_packed_int32(g, l, n) {
                has_any_guard |= op.is_guard();
                continue;
            }
            if op.safepoint() != Safepoint::None {
                return false;
            }
            if op.is_guard() {
                has_any_guard = true;
                has_real_guard = true;
            }
        }
    }
    // Map `poll`'s FrameState into `chunk_done` (where header phis hold the latch values).
    let Some(old_poll_state) = g.frame_of(found.poll).cloned() else {
        return false;
    };
    if old_poll_state.inline.is_some() {
        return false;
    }
    let h_phis: Vec<NodeId> = g
        .block(h)
        .nodes
        .iter()
        .copied()
        .take_while(|&n| g.node(n).op == Op::Phi)
        .collect();
    let map_poll_val = |v: NodeId| -> Option<NodeId> {
        if !l.blocks.contains(&g.node(v).block) {
            return Some(v);
        }
        h_phis
            .iter()
            .copied()
            .find(|&p| g.node(p).ins[latch_pos] == v)
    };
    let mut poll_state = FrameState {
        bc: old_poll_state.bc,
        acc: None,
        regs: Vec::with_capacity(old_poll_state.regs.len()),
        inline: None,
        objects: Vec::with_capacity(old_poll_state.objects.len()),
        budget: None,
        budget_iv: None,
    };
    if let Some(acc) = old_poll_state.acc {
        poll_state.acc = Some(match map_poll_val(acc) {
            Some(v) => v,
            None => return false,
        });
    }
    for &(r, v) in &old_poll_state.regs {
        let Some(mv) = map_poll_val(v) else {
            return false;
        };
        poll_state.regs.push((r, mv));
    }
    for o in &old_poll_state.objects {
        let mut fields = Vec::with_capacity(o.fields.len());
        for &(off, v) in &o.fields {
            let Some(mv) = map_poll_val(v) else {
                return false;
            };
            fields.push((off, mv));
        }
        poll_state.objects.push(crate::ir::Sunk {
            shape: o.shape,
            capacity: o.capacity,
            to: o.to.clone(),
            fields,
        });
    }

    let early_exits: Vec<BlockId> = found
        .out
        .iter()
        .copied()
        .filter(|&b| b != exit_normal)
        .collect();
    let mut join_block: Option<BlockId> = None;
    if !early_exits.is_empty() {
        // When an early exit exists, header phis differ between `early_exits` (live `H` value) and
        // `exit_normal` (`outer` value). Allow either zero join-uses OR a single join block `J`
        // whose predecessors are all dominated by `exit_normal` or `body_succ` and that dominates
        // every join-use (standard `while (n < N) { if (...) break; ... } return n;` shape).
        let is_h_phi = |v: NodeId| h_phis.contains(&v);
        let mut join_users: Vec<BlockId> = Vec::new();
        for b in g.block_ids() {
            if l.blocks.contains(&b) || a.dominates(exit_normal, b) || a.dominates(body_succ, b) {
                continue;
            }
            let mut uses_phi = g
                .block(b)
                .entry
                .is_some_and(|f| g.frame(f).values().any(is_h_phi));
            for &n in &g.block(b).nodes {
                if g.node(n).op == Op::Phi {
                    for (&pred, &v) in g.block(b).preds.iter().zip(g.node(n).ins.iter()) {
                        if is_h_phi(v)
                            && !l.blocks.contains(&pred)
                            && !a.dominates(exit_normal, pred)
                            && !a.dominates(body_succ, pred)
                        {
                            uses_phi = true;
                        }
                    }
                } else if g.node(n).ins.iter().copied().any(is_h_phi) {
                    uses_phi = true;
                }
                if g.node(n)
                    .frame
                    .is_some_and(|f| g.frame(f).values().any(is_h_phi))
                {
                    uses_phi = true;
                }
            }
            if uses_phi {
                join_users.push(b);
            }
        }
        if !join_users.is_empty() {
            let candidate = *join_users.iter().min().expect("non-empty");
            let preds_ok = g.block(candidate).preds.len() >= 2
                && g.block(candidate).preds.iter().all(|&pred| {
                    l.blocks.contains(&pred)
                        || a.dominates(exit_normal, pred)
                        || a.dominates(body_succ, pred)
                });
            let doms_all = join_users.iter().all(|&u| a.dominates(candidate, u));
            if !preds_ok || !doms_all {
                return false;
            }
            join_block = Some(candidate);
        }
    }
    let promote = if early_exits.is_empty() && !has_real_guard && g.block(h).entry.is_some() {
        find_promote(g, a, l, latch, &poll_state)
    } else {
        None
    };

    // ---- Build the 3 new blocks: `outer`, `chunk_prep`, `chunk_done` ----
    let h_bc = g.block(h).bc;
    let poll_bc = g.node(found.poll).bc;
    let h_copy = g.block(h).copy;

    let outer = BlockId::at(g.blocks.len());
    g.blocks.push(Block {
        bc: h_bc,
        copy: h_copy,
        preds: vec![pre, BlockId(0)], // slot 1 patched to `chunk_done`
        succs: vec![BlockId(0), exit_normal], // slot 0 patched to `chunk_prep`
        nodes: Vec::new(),
        entry: None,
    });
    let chunk_prep = BlockId::at(g.blocks.len());
    g.blocks.push(Block {
        bc: h_bc,
        copy: h_copy,
        preds: vec![outer],
        succs: vec![h],
        nodes: Vec::new(),
        entry: None,
    });
    let chunk_done = BlockId::at(g.blocks.len());
    g.blocks.push(Block {
        bc: poll_bc,
        copy: h_copy,
        preds: vec![h],
        succs: vec![outer],
        nodes: Vec::new(),
        entry: None,
    });
    g.blocks[outer.index()].preds[1] = chunk_done;
    g.blocks[outer.index()].succs[0] = chunk_prep;

    // 1. Preheader: hoist any header constants (so they still dominate `exit_normal`), load budget,
    //    and jump to `outer`.
    for cn in header_consts {
        g.place_at_end(cn, pre);
    }
    let b0 = g.push(pre, g.block(pre).bc, Op::BudgetLoad, &[]);
    g.place_at_end(b0, pre);
    g.blocks[pre.index()].succs = vec![outer];

    // 2. Outer header: duplicate header phis + budget phi `b_o`.
    let mut phi_map: Vec<(NodeId, NodeId)> = Vec::with_capacity(h_phis.len());
    let mut iv_o = iv;
    for &p in &h_phis {
        let pre_in = g.node(p).ins[pre_pos];
        let p_o = g.push(outer, h_bc, Op::Phi, &[pre_in, p]);
        let (repr, ty, trust) = (g.node(p).repr, g.node(p).ty, g.node(p).trust);
        let node = g.node_mut(p_o);
        (node.repr, node.ty, node.trust) = (repr, ty, trust);
        if p == iv {
            iv_o = p_o;
        }
        if let Some(&(_, r)) = g.claims.iter().find(|c| c.0 == p) {
            g.claims.push((p_o, r));
        }
        phi_map.push((p, p_o));
    }
    let b_o = g.push(outer, h_bc, Op::Phi, &[b0, b0]); // slot 1 patched to `b_after`
    {
        let node = g.node_mut(b_o);
        (node.repr, node.ty, node.trust) = (Repr::Tagged, Ty::OTHER, Trust::Unknown);
    }
    let c_o = g.push(outer, h_bc, Op::CompareInt32(Cond::Lt), &[iv_o, limit]);
    g.push(outer, h_bc, Op::Branch, &[c_o]);

    // Move header entry state to `outer` (mapping header phis -> outer phis).
    let outer_entry_state = g.block(h).entry.map(|old_f| {
        let mut s = g.frame(old_f).clone();
        let subst_o = |v: NodeId| {
            phi_map
                .iter()
                .find(|&&(p, _)| p == v)
                .map_or(v, |&(_, p_o)| p_o)
        };
        for (_, v) in &mut s.regs {
            *v = subst_o(*v);
        }
        s.acc = s.acc.map(subst_o);
        for o in &mut s.objects {
            for (_, v) in &mut o.fields {
                *v = subst_o(*v);
            }
        }
        s
    });
    if let Some(ref s) = outer_entry_state {
        let f = g.add_frame(s.clone());
        g.blocks[outer.index()].entry = Some(f);
    }
    // Keep `h.entry` when `pr.load` is hoisted into `chunk_prep` (preheader of `h`) so V8 holds.
    if promote.is_none() {
        g.blocks[h.index()].entry = None;
    }

    // 3. `chunk_prep`: compute `chunk_end`, `b_next`, optional `b_base`, optional promoted load.
    let chunk_end = g.push(chunk_prep, h_bc, Op::ChunkEnd, &[iv_o, limit, b_o]);
    let b_next = g.push(chunk_prep, h_bc, Op::ChunkBudget, &[iv_o, chunk_end, b_o]);
    let b_base = if !early_exits.is_empty() || (has_any_guard && promote.is_none()) {
        Some(g.push(chunk_prep, h_bc, Op::ChunkBase, &[iv_o, b_o]))
    } else {
        None
    };

    let promoted_acc = if let Some(ref pr) = promote {
        // Move `pr.load` into `chunk_prep` with outer_entry state + `budget = Some(b_o)`.
        let mut ls = outer_entry_state.clone().expect("entry checked");
        ls.budget = Some(b_o);
        let lf = g.add_frame(ls);
        let old_b = g.node(pr.load).block;
        g.blocks[old_b.index()].nodes.retain(|&m| m != pr.load);
        g.blocks[chunk_prep.index()].nodes.push(pr.load);
        let ln = g.node_mut(pr.load);
        ln.block = chunk_prep;
        ln.frame = Some(lf);
        // Add `acc` phi to inner header `H`.
        let mut acc_ins = vec![pr.load, pr.load];
        acc_ins[pre_pos] = pr.load;
        acc_ins[latch_pos] = pr.val;
        let acc = g.push(h, h_bc, Op::Phi, &acc_ins);
        {
            let an = g.node_mut(acc);
            (an.repr, an.ty, an.trust) = (Repr::Float64, Ty::NUMBER, Trust::Proven);
        }
        first(g, acc, h);
        // Replace all uses of `pr.load` inside the loop with `acc`.
        for &b in &l.blocks {
            for i in 0..g.block(b).nodes.len() {
                let n = g.block(b).nodes[i];
                if n == acc {
                    continue;
                }
                for v in g.node_mut(n).ins.iter_mut() {
                    if *v == pr.load {
                        *v = acc;
                    }
                }
            }
        }
        // Remove `pr.store` from the inner loop body.
        let sb = g.node(pr.store).block;
        g.blocks[sb.index()].nodes.retain(|&m| m != pr.store);
        g.node_mut(pr.store).live = false;
        Some((acc, pr.arr, pr.idx, pr.cell, g.node(pr.store).bc))
    } else {
        None
    };
    g.push(chunk_prep, h_bc, Op::Jump, &[]);

    // 4. Update inner header `H`: preds `[chunk_prep, latch]`, succs `[body_succ, chunk_done]`,
    //    `i < chunk_end` compare, and update any remaining safe PackedDouble guard states.
    g.blocks[h.index()].preds[pre_pos] = chunk_prep;
    g.blocks[h.index()].succs = vec![body_succ, chunk_done];
    for &(p, p_o) in &phi_map {
        g.node_mut(p).ins[pre_pos] = p_o;
    }
    // Remove old branch + dead compare/not nodes in `H`, and emit `iv < chunk_end`.
    g.blocks[h.index()].nodes.retain(|&m| m != br_node);
    g.node_mut(br_node).live = false;
    for &cn in &header_cond_nodes[1..] {
        let used = g.order().any(|m| {
            m != cn
                && (g.node(m).ins.contains(&cn)
                    || g.node(m)
                        .frame
                        .is_some_and(|f| g.frame(f).values().any(|v| v == cn)))
        }) || g.blocks.iter().any(|blk| {
            blk.entry
                .is_some_and(|f| g.frame(f).values().any(|v| v == cn))
        });
        if !used {
            g.blocks[h.index()].nodes.retain(|&m| m != cn);
            g.node_mut(cn).live = false;
        }
    }
    let c_i = g.push(h, h_bc, Op::CompareInt32(Cond::Lt), &[iv, chunk_end]);
    g.push(h, h_bc, Op::Branch, &[c_i]);
    // Update budget on every guard in the inner loop so its exit stub stores `b_base - iv`.
    if let Some(base) = b_base {
        let mut gframes: Vec<(FrameId, FrameId)> = Vec::new();
        for &b in &l.blocks {
            for i in 0..g.block(b).nodes.len() {
                let n = g.block(b).nodes[i];
                let Some(old) = g.node(n).frame.filter(|_| g.node(n).op.is_guard()) else {
                    continue;
                };
                let new = match gframes.iter().find(|f| f.0 == old) {
                    Some(f) => f.1,
                    None => {
                        let mut state = g.frame(old).clone();
                        state.budget = Some(base);
                        state.budget_iv = Some(iv);
                        let new = g.add_frame(state);
                        gframes.push((old, new));
                        new
                    }
                };
                g.node_mut(n).frame = Some(new);
            }
        }
    }

    // 5. Remove `found.poll` from `latch`.
    g.blocks[latch.index()].nodes.retain(|&m| m != found.poll);
    g.node_mut(found.poll).live = false;

    // 6. `chunk_done`: optional promoted `StorePackedDouble`, then `ChunkPoll`, then `Jump -> outer`.
    if let Some((acc, arr, idx, cell, store_bc)) = promoted_acc {
        g.push(
            chunk_done,
            store_bc,
            Op::StorePackedDouble,
            &[arr, idx, acc, cell],
        );
    }
    let poll_f = g.add_frame(poll_state);
    let b_after = g.push_safepoint(
        chunk_done,
        poll_bc,
        Op::ChunkPoll { slot: found.slot },
        &[b_next],
        poll_f,
    );
    g.push(chunk_done, poll_bc, Op::Jump, &[]);
    g.node_mut(b_o).ins[1] = b_after;

    // 7. Update exit blocks.
    g.blocks[exit_normal.index()].preds = vec![outer];
    let bs = g.push(
        exit_normal,
        g.block(exit_normal).bc,
        Op::BudgetStore,
        &[b_o],
    );
    first(g, bs, exit_normal);
    if let Some(base) = b_base {
        for &to in &early_exits {
            let cs = g.push(to, g.block(to).bc, Op::ChunkStore, &[base, iv]);
            first(g, cs, to);
        }
    }

    // 8. Rewrite external uses of `H`'s phis `p`:
    //    - In blocks dominated by `join_block`, insert join phis `p_j = Phi(p_o | p)` in `join_block`
    //      and rewrite uses there to `p_j`.
    //    - Elsewhere outside `in_inner_dom`, rewrite `p -> p_o`.
    let in_inner_dom =
        |b: BlockId| l.blocks.contains(&b) || b == chunk_done || a.dominates(body_succ, b);
    let mut join_phis: Vec<(NodeId, NodeId)> = Vec::new();
    if let Some(jb) = join_block {
        let j_preds = g.block(jb).preds.clone();
        let j_bc = g.block(jb).bc;
        for &(p, p_o) in &phi_map {
            let used_in_join = (0..outer.index()).map(BlockId::at).any(|b| {
                a.dominates(jb, b)
                    && (g
                        .block(b)
                        .entry
                        .is_some_and(|f| g.frame(f).values().any(|v| v == p))
                        || g.block(b).nodes.iter().any(|&n| {
                            (g.node(n).op != Op::Phi && g.node(n).ins.contains(&p))
                                || (b != jb
                                    && g.node(n).op == Op::Phi
                                    && g.node(n).ins.contains(&p))
                                || g.node(n)
                                    .frame
                                    .is_some_and(|f| g.frame(f).values().any(|v| v == p))
                        }))
            });
            if !used_in_join {
                continue;
            }
            let ins: Vec<NodeId> = j_preds
                .iter()
                .map(|&pred| {
                    if a.dominates(exit_normal, pred) {
                        p_o
                    } else {
                        p
                    }
                })
                .collect();
            let p_j = g.push(jb, j_bc, Op::Phi, &ins);
            let (repr, ty, trust) = (g.node(p).repr, g.node(p).ty, g.node(p).trust);
            let node = g.node_mut(p_j);
            (node.repr, node.ty, node.trust) = (repr, ty, trust);
            first(g, p_j, jb);
            join_phis.push((p, p_j));
        }
    }
    let map_ext = |v: NodeId| {
        phi_map
            .iter()
            .find(|&&(p, _)| p == v)
            .map_or(v, |&(_, p_o)| p_o)
    };
    let map_join = |v: NodeId| {
        join_phis
            .iter()
            .find(|&&(p, _)| p == v)
            .map_or(v, |&(_, p_j)| p_j)
    };
    let mut ext_frames: Vec<(FrameId, bool, FrameId)> = Vec::new();
    let mut rewrite_frame = |g: &mut Graph, old_f: FrameId, use_join: bool| -> FrameId {
        let map_v = |v: NodeId| if use_join { map_join(v) } else { map_ext(v) };
        if !g.frame(old_f).values().any(|v| map_v(v) != v) {
            return old_f;
        }
        match ext_frames.iter().find(|x| x.0 == old_f && x.1 == use_join) {
            Some(&(_, _, f)) => f,
            None => {
                let mut s = g.frame(old_f).clone();
                for (_, v) in &mut s.regs {
                    *v = map_v(*v);
                }
                s.acc = s.acc.map(map_v);
                for o in &mut s.objects {
                    for (_, v) in &mut o.fields {
                        *v = map_v(*v);
                    }
                }
                let f = g.add_frame(s);
                ext_frames.push((old_f, use_join, f));
                f
            }
        }
    };
    for b_idx in 0..g.blocks.len() {
        let b = BlockId::at(b_idx);
        if b == outer || b == chunk_prep || in_inner_dom(b) {
            continue;
        }
        let in_join = join_block.is_some_and(|jb| a.dominates(jb, b));
        let is_jb = join_block == Some(b);
        if let Some(old_e) = g.blocks[b_idx].entry {
            let new_e = rewrite_frame(g, old_e, in_join);
            g.blocks[b_idx].entry = Some(new_e);
        }
        let preds = g.blocks[b_idx].preds.clone();
        let nodes = g.blocks[b_idx].nodes.clone();
        for n in nodes {
            if join_phis.iter().any(|&(_, p_j)| p_j == n) {
                continue;
            }
            if g.node(n).op == Op::Phi {
                for (i, &pred) in preds.iter().enumerate() {
                    if !in_inner_dom(pred) {
                        let v = g.node(n).ins[i];
                        g.node_mut(n).ins[i] = if in_join && !is_jb {
                            map_join(v)
                        } else {
                            map_ext(v)
                        };
                    }
                }
            } else {
                for v in g.node_mut(n).ins.iter_mut() {
                    *v = if in_join { map_join(*v) } else { map_ext(*v) };
                }
            }
            if let Some(old_f) = g.node(n).frame {
                let new_f = rewrite_frame(g, old_f, in_join);
                g.node_mut(n).frame = Some(new_f);
            }
        }
    }

    // 9. Insert the new blocks in topological order: `outer, chunk_prep` after `pre`; `chunk_done` after loop.
    let last_in_loop = *l.blocks.iter().max().expect("non-empty loop");
    insert_blocks(
        g,
        &[
            (pre, outer.0..chunk_prep.0 + 1),
            (last_in_loop, chunk_done.0..chunk_done.0 + 1),
        ],
    );
    g.settle();
    true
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

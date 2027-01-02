//! Takes out the checks of int32 operations and of indexes that can not fail, by the ranges of the values
//! ([`crate::ir::range`]).
//!
//! ```text
//!  guess   the claims of the loop phis: the values at the entry, wider in each round until they hold
//!  sharpen two more rounds from there: a limit of the loop goes into the claim
//!  low     Int32Add -> Int32AddLow where only bit operations read the sum (`low.rs`); then the search again
//!  use     Int32Add -> Int32AddIn ; Int32Mul -> MulZero, MulWide, MulIn ; LoadElement -> inside
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | S1 | The claims go into the graph ([`Graph::claims`]), and `verify` proves them again (rule V11). A wrong claim is a refusal, never wrong code |
//! | S2 | An operation that lost its last check is no guard: it has no state, so its result can go away, and the values of the state need no place |
//! | S3 | The first time a claim grows, it takes what one round of the loop gives: a mask or a remainder is in it already. After that it grows to the next step (0, then the end of int32), so the rounds end soon. After `ROUNDS` rounds each claim that is there is dropped |
//! | S4 | Only `run` makes these ops: `build`, `hoist` and `gvn` see the checked forms |
//! | S5 | A [`Op::CheckIndex`] goes away if it is inside for each view op that takes it, at the place of that op: then they take the index itself and are `inside`. `verify` asks the same question for each of them |

use crate::ir::analysis::Analysis;
use crate::ir::range::{Range, Ranges, sees_zero};
use crate::ir::{BlockId, Graph, Int32Op, NodeId, Op, ViewType};
use crate::pass::forms::Subst;
use crate::pass::low;

/// The most rounds of the search.
const ROUNDS: usize = 8;

/// Takes the checks out.
pub fn run(g: &mut Graph) {
    let work: Vec<NodeId> = g.order().filter(|&n| can_change(g.node(n).op)).collect();
    if work.is_empty() {
        return;
    }
    let a = Analysis::new(g);
    let mut ranges = Ranges::new(g, &a);
    let mut claims = search(g, &mut ranges);
    let low = low::run(g, &a, &work, &ranges);
    if !low.is_empty() {
        // The range of such an operation is wider than that of one with a check.
        claims = search(g, &mut ranges);
        low::exact(g, &ranges, &low);
    }
    // The checks with a range as their reason.
    let mut zeros = Vec::new();
    let mut new: Vec<(NodeId, Op)> = Vec::new();
    for n in work {
        let op = match g.node(n).op {
            Op::Int32(op) if !op.is_low() => {
                let Some(l) = ranges.leaves(g, n) else {
                    continue;
                };
                let op = match (op, l.outside, l.zero) {
                    (Int32Op::Mul, false, true) => Int32Op::MulZero,
                    (Int32Op::Mul, true, false) => Int32Op::MulWide,
                    (_, false, false) => op.free(),
                    _ => op,
                };
                if matches!(op, Int32Op::Mul | Int32Op::MulZero) && l.zero {
                    zeros.push(n);
                }
                Op::Int32(op)
            }
            Op::LoadElement { stores, kinds, .. } if ranges.is_inside(g, n) => Op::LoadElement {
                stores,
                inside: true,
                kinds,
            },
            Op::StoreElement { stores, kinds, .. } if ranges.is_inside(g, n) => Op::StoreElement {
                stores,
                inside: true,
                kinds,
            },
            op => op,
        };
        if op != g.node(n).op {
            new.push((n, op));
        }
    }
    let gone = indexes(g, &ranges, &mut new);
    for &(n, op) in &new {
        put(g, n, op);
    }
    gone.apply(g);
    let mut changed = !new.is_empty() || !low.is_empty();
    changed |= rewrite_slices(g, &a, &ranges);
    changed |= rewrite_mods(g, &a, &ranges);
    if !zeros.is_empty() {
        // Without the states of the checks that are gone.
        let sees = sees_zero(g);
        for n in zeros {
            let new = match g.node(n).op {
                _ if sees[n.index()] => continue,
                Op::Int32(Int32Op::Mul) => Int32Op::MulWide,
                _ => Int32Op::MulIn,
            };
            put(g, n, Op::Int32(new));
            changed = true;
        }
    }
    if changed {
        g.claims = claims;
        g.settle();
    }
}

/// True for an op with a check that a range can take away.
fn can_change(op: Op) -> bool {
    match op {
        Op::Int32(op) => op.free() != op,
        Op::LoadElement { inside, .. } | Op::StoreElement { inside, .. } => !inside,
        Op::CheckIndex => true,
        _ => false,
    }
}

/// A [`Op::CheckIndex`] with the view ops that it is for.
struct Group {
    check: NodeId,
    /// Each op is inside by the ranges.
    inside: bool,
    /// The ops, as they are with no check.
    ops: Vec<(NodeId, Op)>,
}

/// Rule S5: the view ops that are inside go to `new`, and the checks of their indexes go away.
fn indexes(g: &Graph, ranges: &Ranges<'_>, new: &mut Vec<(NodeId, Op)>) -> Subst {
    let mut gone = Subst::new(g);
    // In the order of the graph.
    let mut checks: Vec<Group> = Vec::new();
    for n in g.order() {
        let node = g.node(n);
        let inside = match node.op {
            Op::CheckIndex => {
                checks.push(Group {
                    check: n,
                    inside: true,
                    ops: Vec::new(),
                });
                continue;
            }
            Op::LoadView { ty, .. } => Op::LoadView { ty, inside: true },
            Op::StoreView { ty, .. } => Op::StoreView { ty, inside: true },
            _ => continue,
        };
        let index = node.ins.get(1).copied();
        if let Some(c) = checks.iter_mut().find(|c| Some(c.check) == index) {
            c.inside &= ranges.is_inside(g, n);
            c.ops.push((n, inside));
        }
    }
    for c in checks {
        if let Some(&index) = g.node(c.check).ins.first()
            && c.inside
            && !c.ops.is_empty()
        {
            gone.set(c.check, index);
            new.extend(c.ops);
        }
    }
    gone
}

/// Rule S2.
fn put(g: &mut Graph, n: NodeId, op: Op) {
    let node = g.node_mut(n);
    node.op = op;
    if !op.is_guard() {
        node.guard = None;
        node.frame = None;
    }
}

/// The claims, with the ranges for them.
fn search(g: &Graph, r: &mut Ranges<'_>) -> Vec<(NodeId, Range)> {
    let phis = r.headers(g);
    if phis.is_empty() {
        r.walk(g, |_| None);
        return Vec::new();
    }
    // By node, so that a claim is found at once.
    let mut claims: Vec<Option<Range>> = vec![None; g.nodes.len()];
    // The first guess is the entry. The nodes come in the order of the blocks, so the entry of an inner loop
    // is there when the walk comes to it.
    r.guess(g, &mut claims);
    let (mut round, mut grown) = (0, vec![false; g.nodes.len()]);
    loop {
        let mut good = true;
        for &n in &phis {
            let (Some(have), Some(all)) = (claims[n.index()], r.inputs(g, n, |_| true)) else {
                continue;
            };
            if !all.is(have) {
                good = false;
                claims[n.index()] = Some(if round >= ROUNDS {
                    Range::FULL
                } else if core::mem::replace(&mut grown[n.index()], true) {
                    wider(have, all)
                } else {
                    all.join(have)
                });
            }
        }
        if good {
            break;
        }
        round += 1;
        if round > ROUNDS {
            phis.iter()
                .for_each(|n| claims[n.index()] = Some(Range::FULL));
        }
        r.walk(g, |n| claims[n.index()]);
    }
    for _ in 0..2 {
        let mut next = claims.clone();
        for &n in &phis {
            next[n.index()] = r.inputs(g, n, |_| true);
        }
        r.walk(g, |n| next[n.index()]);
        let holds = |n: &NodeId| {
            let all = r.inputs(g, *n, |_| true);
            all.zip(next[n.index()]).is_some_and(|(all, c)| all.is(c))
        };
        if !phis.iter().all(holds) {
            r.walk(g, |n| claims[n.index()]);
            break;
        }
        claims = next;
    }
    let claim = |n: NodeId| Some((n, claims[n.index()].filter(|&c| c != Range::FULL)?));
    phis.into_iter().filter_map(claim).collect()
}

/// Rule S3.
fn wider(have: Range, all: Range) -> Range {
    let lo = match all.lo {
        lo if lo >= have.lo => have.lo,
        0.. => 0,
        _ => i32::MIN,
    };
    let hi = if all.hi <= have.hi { have.hi } else { i32::MAX };
    Range::new(lo, hi)
}

/// Rewrites `LoadView`/`StoreView` on `(data, CheckIndex(base + iv, len))` into `(ViewSlice(data, base), iv, inside=true)`
/// whenever a dominating `CheckSlice(base, limit, len)` proves the whole slice is in-bounds.
fn rewrite_slices(g: &mut Graph, a: &Analysis, ranges: &Ranges<'_>) -> bool {
    struct Plan {
        op_node: NodeId,
        new_op: Op,
        chk: NodeId,
        idx: NodeId,
        data: NodeId,
        base: NodeId,
        iv: NodeId,
        ty: ViewType,
        place_block: BlockId,
    }
    let mut plans = Vec::new();
    for n in g.order() {
        let node = g.node(n);
        let (ty, new_op) = match node.op {
            Op::LoadView { ty, inside: false } => (ty, Op::LoadView { ty, inside: true }),
            Op::StoreView { ty, inside: false } => (ty, Op::StoreView { ty, inside: true }),
            _ => continue,
        };
        let (Some(&data), Some(&chk)) = (node.ins.first(), node.ins.get(1)) else {
            continue;
        };
        if g.node(data).op != Op::ViewData || g.node(chk).op != Op::CheckIndex {
            continue;
        }
        let Some(&view) = g.node(data).ins.first() else {
            continue;
        };
        let Some(&idx) = g.node(chk).ins.first() else {
            continue;
        };
        let Op::Int32(Int32Op::Add | Int32Op::AddIn) = g.node(idx).op else {
            continue;
        };
        let [x, y] = g.node(idx).ins[..] else {
            continue;
        };
        for (base, iv) in [(x, y), (y, x)] {
            if let Some(slice_guard) = ranges.matching_slice(g, base, iv, view, n) {
                let db = g.node(data).block;
                let sb = g.node(slice_guard).block;
                let place_block = if a.dominates(db, sb) {
                    sb
                } else if a.dominates(sb, db) {
                    db
                } else {
                    continue;
                };
                plans.push(Plan {
                    op_node: n,
                    new_op,
                    chk,
                    idx,
                    data,
                    base,
                    iv,
                    ty,
                    place_block,
                });
                break;
            }
        }
    }
    if plans.is_empty() {
        return false;
    }
    let mut slices: Vec<(BlockId, NodeId, NodeId, ViewType, NodeId)> = Vec::new();
    let mut dead_chks: Vec<(NodeId, NodeId)> = Vec::new();
    for p in plans {
        let slice = match slices.iter().find(|&&(b, d, base, t, _)| {
            b == p.place_block && d == p.data && base == p.base && t == p.ty
        }) {
            Some(&(_, _, _, _, s)) => s,
            None => {
                let bc = g.block(p.place_block).bc;
                let s = g.push(
                    p.place_block,
                    bc,
                    Op::ViewSlice { ty: p.ty },
                    &[p.data, p.base],
                );
                // Place `ViewSlice` right after its inputs in `place_block` (or after phis if both
                // inputs live in strictly dominating blocks) so it precedes every user in `place_block`.
                let pos = {
                    let existing = &g.blocks[p.place_block.index()].nodes;
                    let prefix = &existing[..existing.len() - 1];
                    let after_phis = prefix
                        .iter()
                        .take_while(|&&m| g.node(m).op == Op::Phi)
                        .count();
                    let after_ins = [p.data, p.base]
                        .into_iter()
                        .filter_map(|inp| prefix.iter().position(|&m| m == inp).map(|idx| idx + 1))
                        .max()
                        .unwrap_or(after_phis);
                    after_ins.max(after_phis)
                };
                let nodes = &mut g.blocks[p.place_block.index()].nodes;
                nodes.pop();
                nodes.insert(pos, s);
                slices.push((p.place_block, p.data, p.base, p.ty, s));
                s
            }
        };
        let mut ins = g.node(p.op_node).ins.to_vec();
        ins[0] = slice;
        ins[1] = p.iv;
        g.set_ins(p.op_node, &ins);
        g.node_mut(p.op_node).op = p.new_op;
        if !dead_chks.iter().any(|&(c, _)| c == p.chk) {
            dead_chks.push((p.chk, p.idx));
        }
    }
    // Only delete a `CheckIndex(idx, len)` guard when BOTH `chk` has zero remaining uses AND
    // `idx` has zero uses outside `dead_chks`; otherwise earlier `range` / later `rewrite_mods`
    // passes may rely on Rule R8 (`below_index`) from `chk` for `idx`.
    let mut unused_chks: Vec<(NodeId, NodeId)> = Vec::new();
    for &(chk, idx) in &dead_chks {
        let chk_used = g
            .order()
            .filter(|&n| n != chk)
            .any(|n| g.uses(n).any(|v| v == chk))
            || g.block_ids()
                .filter_map(|b| g.block(b).entry)
                .any(|f| g.frame(f).words().any(|v| v == chk));
        if !chk_used {
            unused_chks.push((chk, idx));
        }
    }
    let mut dead_idxs: Vec<NodeId> = Vec::new();
    for &(chk, idx) in &unused_chks {
        let idx_used_elsewhere = g
            .order()
            .filter(|&n| n != idx && !unused_chks.iter().any(|&(c, _)| c == n))
            .any(|n| g.uses(n).any(|v| v == idx))
            || g.block_ids()
                .filter_map(|b| g.block(b).entry)
                .any(|f| g.frame(f).words().any(|v| v == idx));
        if !idx_used_elsewhere {
            let b = g.node(chk).block;
            g.blocks[b.index()].nodes.retain(|&m| m != chk);
            g.node_mut(chk).live = false;
            if !dead_idxs.contains(&idx) {
                dead_idxs.push(idx);
            }
        }
    }
    // Remove proven-non-overflowing `base + iv` Add guards that now have zero remaining uses.
    for idx in dead_idxs {
        let used = g
            .order()
            .filter(|&n| n != idx)
            .any(|n| g.uses(n).any(|v| v == idx))
            || g.block_ids()
                .filter_map(|b| g.block(b).entry)
                .any(|f| g.frame(f).words().any(|v| v == idx));
        if !used {
            let b = g.node(idx).block;
            g.blocks[b.index()].nodes.retain(|&m| m != idx);
            g.node_mut(idx).live = false;
        }
    }
    true
}

/// Replaces power-of-2 `Int32(ModIn)(j, 2^p)` with `Int32(And)(j, 2^p - 1)`, and loop-invariant
/// positive `Int32(ModIn)(j, u)` inside a call-free loop with preheader `DivMagic(u)` + `ModMagic(j, u, m)`.
fn rewrite_mods(g: &mut Graph, a: &Analysis, ranges: &Ranges<'_>) -> bool {
    let mut pow2: Vec<(NodeId, NodeId, i32)> = Vec::new();
    let mut plans: Vec<(NodeId, NodeId, NodeId, BlockId)> = Vec::new();
    for n in g.order() {
        let node = g.node(n);
        let (Op::Int32(Int32Op::ModIn), &[j, u]) = (node.op, &node.ins[..]) else {
            continue;
        };
        if ranges.input(g, j, n).lo < 0 || ranges.input(g, u, n).lo < 1 {
            continue;
        }
        if let Op::ConstInt32(k) = g.node(u).op
            && k > 0
            && (k & (k - 1)) == 0
        {
            pow2.push((n, j, k - 1));
            continue;
        }
        // Find the innermost call-free loop containing `n` where `u` is loop-invariant and proven >= 1 at preheader end.
        // `DivMagic` has no JS home, so it must not live across a `CallAny` site (Rule K11).
        let mut best: Option<(u32, BlockId)> = None;
        for l in &a.loops {
            if !l.blocks.contains(&node.block) {
                continue;
            }
            let Some(pre) = l.preheader else {
                continue;
            };
            if l.blocks.contains(&g.node(u).block) {
                continue;
            }
            let has_call = l.blocks.iter().any(|&b| {
                g.block(b)
                    .nodes
                    .iter()
                    .any(|&m| g.node(m).op == Op::CallAny || g.site(m).is_some())
            });
            if has_call {
                continue;
            }
            // Verify `u >= 1` holds at the end of `pre` (so `DivMagic(u)` placed at the end of `pre` passes V12).
            let ok_at_pre = ranges.at(g, u, pre).lo >= 1
                || g.block(pre).nodes.iter().any(|&m| {
                    let b = g.node(m);
                    b.op == Op::CheckBound
                        && b.ins.get(1) == Some(&u)
                        && b.ins
                            .first()
                            .is_some_and(|&c| matches!(g.node(c).op, Op::ConstInt32(k) if k >= 1))
                });
            if ok_at_pre && best.is_none_or(|(d, _)| l.depth > d) {
                best = Some((l.depth, pre));
            }
        }
        if let Some((_, pre)) = best {
            plans.push((n, j, u, pre));
        }
    }
    if pow2.is_empty() && plans.is_empty() {
        return false;
    }
    for (n, j, mask) in pow2 {
        let (b, bc) = (g.node(n).block, g.node(n).bc);
        let c = g.push(b, bc, Op::ConstInt32(mask), &[]);
        // Place the constant immediately before `n` in block `b`.
        let nodes = &mut g.blocks[b.index()].nodes;
        nodes.pop();
        if let Some(pos) = nodes.iter().position(|&m| m == n) {
            nodes.insert(pos, c);
        } else {
            nodes.push(c);
        }
        g.node_mut(n).op = Op::Int32(Int32Op::And);
        g.set_ins(n, &[j, c]);
    }
    let mut magics: Vec<(BlockId, NodeId, NodeId)> = Vec::new();
    for (n, j, u, pre) in plans {
        let m = match magics.iter().find(|&&(b, u0, _)| b == pre && u0 == u) {
            Some(&(_, _, m)) => m,
            None => {
                let bc = g.block(pre).bc;
                let m = g.push(pre, bc, Op::DivMagic, &[u]);
                g.place_at_end(m, pre);
                magics.push((pre, u, m));
                m
            }
        };
        g.node_mut(n).op = Op::ModMagic;
        g.set_ins(n, &[j, u, m]);
    }
    true
}

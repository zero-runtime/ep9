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
use crate::ir::{Graph, Int32Op, NodeId, Op};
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

//! The int32 operations of which each use reads the low 32 bits only: `(a * b + c) & 0xfff` needs no test that the
//! product and the sum are an int32.
//!
//! ```text
//!   m = x * y        exact: -2^30 ..= 2^30
//!   l = m + z        exact: below 2^32, so T0 has the exact double
//!   k = l & 0xfff    ToInt32(l) = l mod 2^32 = the low bits          l: no test
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | L1 | Each use of the value takes ToInt32 of it ([`reads_low`]), or is an operation of this kind |
//! | L2 | No state names the value: T0 would go on with the wrong number |
//! | L3 | The exact result has a size of at most 2^53, counted with the exact results of the inputs of this kind. So the double that T0 computes is exact too, and its low bits are those of the code |

use super::range::{Range, Ranges};
use super::{Graph, Int32Op, NodeId, Op, ViewType};

/// The largest size of an exact result (rule L3).
const EXACT: i128 = 1 << 53;

/// An interval of exact results.
type Exact = (i128, i128);

/// Rule L1: the op reads the low 32 bits of its input `i`, and no more.
pub fn reads_low(op: Op, i: usize) -> bool {
    match op {
        Op::Int32(op) => {
            op.is_low()
                || matches!(
                    op.checked(),
                    Int32Op::And
                        | Int32Op::Or
                        | Int32Op::Xor
                        | Int32Op::Shl
                        | Int32Op::Sar
                        | Int32Op::Shr
                        | Int32Op::Imul
                )
        }
        Op::StoreView { ty, .. } => {
            i == 2
                && matches!(
                    ty,
                    ViewType::Int8
                        | ViewType::Uint8
                        | ViewType::Int16
                        | ViewType::Uint16
                        | ViewType::Int32
                        | ViewType::Uint32
                )
        }
        _ => false,
    }
}

/// The operations of this kind that break rule L3, in the order of the graph.
pub fn not_exact(g: &Graph, ranges: &Ranges<'_>) -> Vec<NodeId> {
    let mut exact: Vec<(NodeId, Exact)> = Vec::new();
    let mut bad = Vec::new();
    for n in g.order() {
        let node = g.node(n);
        let (Op::Int32(op), &[a, b]) = (node.op, &node.ins[..]) else {
            continue;
        };
        if !op.is_low() {
            continue;
        }
        // A way to an input of this kind goes up, so its result is there.
        let of = |v: NodeId| match exact.iter().rev().find(|e| e.0 == v) {
            Some(e) => e.1,
            None => {
                let Range { lo, hi } = ranges.input(g, v, n);
                (i128::from(lo), i128::from(hi))
            }
        };
        let (a, b) = (of(a), of(b));
        let all = match op.checked() {
            Int32Op::Add => [a.0 + b.0, a.1 + b.1, a.0 + b.0, a.1 + b.1],
            Int32Op::Sub => [a.0 - b.1, a.1 - b.0, a.0 - b.1, a.1 - b.0],
            _ => [a.0 * b.0, a.0 * b.1, a.1 * b.0, a.1 * b.1],
        };
        let lo = all.iter().fold(i128::MAX, |x, &y| x.min(y));
        let hi = all.iter().fold(i128::MIN, |x, &y| x.max(y));
        if lo < -EXACT || hi > EXACT {
            bad.push(n);
        }
        exact.push((n, (lo.max(-EXACT), hi.min(EXACT))));
    }
    bad
}

/// A use or a state that breaks rule L1 or L2, with the value that it reads.
pub fn not_low(g: &Graph) -> Option<(NodeId, NodeId)> {
    let low = |v: NodeId| matches!(g.node(v).op, Op::Int32(op) if op.is_low());
    for b in g.block_ids() {
        let entry = g.block(b).entry;
        let named = entry.and_then(|f| g.frame(f).values().find(|&v| low(v)));
        if let Some(v) = named {
            return Some((g.block(b).nodes.first().copied().unwrap_or(v), v));
        }
    }
    g.order().find_map(|n| {
        let node = g.node(n);
        let ins = node.ins.iter().enumerate();
        let mut wrong = ins.filter(|&(i, &v)| low(v) && !reads_low(node.op, i));
        let state = || g.frame_of(n)?.values().find(|&v| low(v));
        let v = wrong.next().map(|(_, &v)| v).or_else(state)?;
        Some((n, v))
    })
}

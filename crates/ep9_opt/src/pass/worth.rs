//! Is the function worth its T2 code? A pure function of the graph.
//!
//! | Node | Weight, times 10 for each loop around it |
//! |---|---|
//! | a typed operation, a check, a load, a store | [`TYPED`] for |
//! | a step | [`STEP`] against |
//! | a nested call | [`CALL`] against |
//! | a call with no Rust between | [`SITE`] against: it costs what it costs in T1 |
//! | a call whose frame is written in place | [`DIRECT`] for: it asks less than the call of T1 |
//! | a step of an Array iterator | [`ITER`] for: it is a call of `next`, its result object and 2 reads of it |
//! | a leave in a loop | the answer is no |
//! | a leave in a function with no loop | [`STEP`] against: T0 runs the rest |
//!
//! The answer is yes if the typed weight is at least [`RATIO`] times the generic weight. A function with
//! no loop also needs a typed weight of [`SHORT`]: its entry and its exits cost about as much as they do
//! in T1, so with less there is nothing to win. The numbers are estimates: the tier tests tune them on
//! the kernels.

use crate::ir::analysis::Analysis;
use crate::ir::{Graph, Op};

/// The weight of a typed node.
pub const TYPED: u64 = 1;
/// The weight of a step.
pub const STEP: u64 = 10;
/// The weight of a nested call.
pub const CALL: u64 = 30;
/// The weight of a call of [`Graph::sites`].
pub const SITE: u64 = 2;
/// The weight of a call with a [`Direct`](crate::ir::Direct) frame.
pub const DIRECT: u64 = 3;
/// The weight of the check of an iterator.
pub const ITER: u64 = 10;
/// How much more typed weight than generic weight a function needs. A step and a call cost here what they cost
/// in T1, so what is typed beside them is the gain.
pub const RATIO: u64 = 1;
/// The least typed weight of a function with no loop.
pub const SHORT: u64 = 4;
/// A deeper loop counts as this depth: 10^6 fits well, and more says nothing new.
const DEEPEST: u32 = 6;

/// The two weights of a graph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Weights {
    /// Typed nodes.
    pub typed: u64,
    /// Steps and calls.
    pub generic: u64,
    /// True if T0 takes over inside a loop.
    pub leaves_in_loop: bool,
}

/// The weights of `g`.
pub fn weigh(g: &Graph, a: &Analysis) -> Weights {
    let mut w = Weights::default();
    let short = a.loops.is_empty();
    for b in g.block_ids() {
        let depth = a.depth(b);
        let scale = 10u64.pow(depth.min(DEEPEST));
        for &n in &g.block(b).nodes {
            let (typed, generic) = match g.node(n).op {
                Op::Step { .. } | Op::StepBranch { .. } => (0, STEP),
                Op::CallAny if g.site(n).is_some_and(|s| s.direct.is_some()) => (DIRECT, 0),
                Op::CallAny if g.site(n).is_some() => (0, SITE),
                Op::CallAny => (0, CALL),
                Op::CheckIter => (ITER, 0),
                Op::LeaveT0 => {
                    w.leaves_in_loop |= depth > 0;
                    (0, if short { STEP } else { 0 })
                }
                // They make no code or only a move, or are one instruction with the node above.
                Op::Param(_)
                | Op::Const(_)
                | Op::ConstInt32(_)
                | Op::ConstFloat64(_)
                | Op::UnitConst(_)
                | Op::Phi
                | Op::SlotLoad(_)
                | Op::FrameWord(_)
                | Op::Realm(_)
                | Op::ContextOf(_)
                | Op::FunctionContext
                | Op::ConstOf(_)
                | Op::IterResult
                | Op::BoxInt32
                | Op::BoxFloat64
                | Op::BoxBool
                | Op::Poll { .. }
                | Op::BudgetLoad
                | Op::BudgetPoll { .. }
                | Op::BudgetStore
                | Op::Jump
                | Op::Branch
                | Op::Return
                | Op::Exit => (0, 0),
                _ => (TYPED, 0),
            };
            w.typed = w.typed.saturating_add(typed * scale);
            w.generic = w.generic.saturating_add(generic * scale);
        }
    }
    w
}

/// The answer.
pub fn worth(g: &Graph, a: &Analysis) -> bool {
    let w = weigh(g, a);
    let least = if a.loops.is_empty() { SHORT } else { 1 };
    !w.leaves_in_loop && w.typed >= least && w.typed >= w.generic.saturating_mul(RATIO)
}

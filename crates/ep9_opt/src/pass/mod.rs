//! The passes between `build` and `regalloc`, in one fixed order.
//!
//! ```text
//!  Graph ──> repr ──> hoist ──> gvn ──> range ──> sink ──> dce ──> worth ──> verify ──> sync ──> Passed
//!            forms    checks    the     checks    objects  unused  is it     the rules  what each safepoint
//!            of phis  of loops  same    that can  that do  nodes   worth it             writes and what each
//!                               again   not fail  not                                   exit lists
//!                                                 leave
//!            └───────────────────── front half ──────────────────────────┘   └────── prepare() ──────┘
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | P1 | A pass takes a graph that `verify` passes and gives one. A debug build checks it after each pass |
//! | P2 | A pass that adds a use of a form (a phi as an int32) calls [`Graph::settle`] at its end |
//! | P3 | `forms.rs` is no pass: `build` and `repr` use it to give each input the form that its op takes |
//! | P4 | `sync` is last: it is about the final nodes. No pass changes the graph after it |

pub mod dce;
pub mod forms;
pub mod gvn;
pub mod hoist;
pub mod range;
pub mod repr;
pub mod sink;
pub mod sync;
pub mod worth;

use crate::ir::Graph;
use crate::ir::analysis::{Analysis, Liveness};
use crate::ir::verify::verify;
use crate::request::{CompileRequest, Refusal};
use sync::SyncPlan;

/// The facts about the final graph that the back half reads.
#[derive(Clone, Debug)]
pub struct Passed {
    /// Dominators and loops.
    pub analysis: Analysis,
    /// The live nodes at the block ends.
    pub liveness: Liveness,
    /// What each safepoint writes and what each exit lists.
    pub sync: SyncPlan,
}

/// All passes, for a graph of `build`.
pub fn run(g: &mut Graph, req: &CompileRequest<'_>) -> Result<Passed, Refusal> {
    check(g)?;
    repr::run(g)?;
    check(g)?;
    if !req.tests.no_hoist {
        hoist::run(g)?;
        check(g)?;
    }
    gvn::run(g);
    check(g)?;
    range::run(g);
    check(g)?;
    sink::run(g);
    check(g)?;
    dce::run(g);
    if !req.force && !worth::worth(g, &Analysis::new(g)) {
        return Err(Refusal::NotWorth);
    }
    prepare(g)
}

/// The last steps, for any good graph: `verify` and `sync`. The back half starts here with a graph
/// made by hand.
pub fn prepare(g: &Graph) -> Result<Passed, Refusal> {
    verify(g).map_err(|b| Refusal::Verify(b.rule))?;
    let analysis = Analysis::new(g);
    let sync = SyncPlan::new(g);
    Ok(Passed {
        liveness: Liveness::new(g),
        sync,
        analysis,
    })
}

/// Rule P1. A release build checks once, in [`prepare`].
fn check(g: &Graph) -> Result<(), Refusal> {
    if cfg!(debug_assertions) {
        verify(g).map_err(|b| Refusal::Verify(b.rule))?;
    }
    Ok(())
}

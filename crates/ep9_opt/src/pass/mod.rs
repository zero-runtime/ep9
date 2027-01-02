//! The passes between `build` and `regalloc`, in one fixed order.
//!
//! ```text
//!  Graph ──> repr ──> hoist ──> gvn ──> range ──> sink ──> names ──> dce ──> worth ──> poll ──> verify ──> sync ──> Passed
//!            forms    checks    the     checks    objects  states    unused  is it     the       the rules  what each
//!            of phis  of loops  same    that can  that do  name the  nodes   worth it  budget               safepoint writes
//!                               again   not fail  not      checked                     of a                 and what each
//!                                                 leave    value                       loop                 exit lists
//!            └─────────────────────────────── front half ───────────────────────────────┘   └──── prepare() ────┘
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
pub mod low;
pub mod names;
pub mod poll;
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
    names::run(g);
    dce::run(g);
    if !req.force && !worth::worth(g, &Analysis::new(g)) {
        return Err(Refusal::NotWorth);
    }
    // A measurement of loops with no poll needs those of `build`.
    if !req.tests.no_poll {
        poll::run(g);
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

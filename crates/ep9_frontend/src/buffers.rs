//! The arena and the scope pass buffers of the small jobs: the skeleton of an eval text (`eval.rs`,
//! `on_skeleton`) and one function at its first call (`one.rs`). A thread keeps them from one job to
//! the next, so most jobs need no new memory.
//!
//! ```text
//! job     take: the thread has none now --> parse, scope pass, codegen --> clear --> give back
//!                       |                          |                                   |
//!                       |                          +-- a panic: they are freed         +-- larger than
//!                       +-- a job inside this one: new buffers                             the limit: freed
//! ```
//!
//! - They hold no result: an arena after its reset, and vectors of length 0. A job gives the same unit
//!   with new ones.
//! - A thread keeps at most [`ARENA_KEPT`] and [`ANALYSIS_KEPT`] bytes, until it ends. The limits are
//!   on what is allocated, not on what the last job used.
//! - The thread is that of the isolate, or its front-end worker when the isolate's stack has no room
//!   (`l1::LimitScope::small_here`). Isolates of one thread share them.
//! - The parse for the text of a TypeError (`site_text.rs`) is no small job. It uses the arena too,
//!   always the one of the worker.

use std::cell::Cell;

use oxc_allocator::Allocator;
use oxc_parser::Token;

use crate::scope::ScopeAnalysis;

/// The largest arena that a thread keeps, in bytes.
const ARENA_KEPT: usize = 1 << 20;
/// The largest scope pass buffers that a thread keeps, in bytes.
const ANALYSIS_KEPT: usize = 1 << 20;

thread_local! {
    static KEPT: Cell<Option<(Allocator, ScopeAnalysis)>> = const { Cell::new(None) };
}

/// Runs `job`, which parses a text of `bytes` bytes, with an empty arena and an empty analysis. The
/// analysis that `job` leaves gives its buffers to the next job.
pub(crate) fn with<R>(bytes: usize, job: impl FnOnce(&Allocator, &mut ScopeAnalysis) -> R) -> R {
    let (mut arena, mut analysis) = KEPT.take().unwrap_or_default();
    // The parser reserves the room for one token per byte. Where that alone is over the limit, the
    // arena is of this job only, and the kept one stays for the short texts to come.
    let made = if bytes * size_of::<Token>() > ARENA_KEPT {
        job(&Allocator::default(), &mut analysis)
    } else {
        job(&arena, &mut analysis)
    };
    // This frees all but the newest chunk.
    arena.reset();
    if arena.capacity() > ARENA_KEPT {
        arena = Allocator::default();
    }
    analysis = analysis.cleared();
    if analysis.buffer_bytes() > ANALYSIS_KEPT {
        analysis = ScopeAnalysis::default();
    }
    KEPT.set(Some((arena, analysis)));
    made
}

/// Test only: the bytes of the arena and of the analysis that this thread keeps now. `None`: it has
/// none, after a panic or before the first job.
#[cfg(test)]
pub(crate) fn kept_bytes() -> Option<(usize, usize)> {
    let kept = KEPT.take()?;
    let bytes = (kept.0.capacity(), kept.1.buffer_bytes());
    KEPT.set(Some(kept));
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use std::panic::{catch_unwind, resume_unwind};

    use super::*;

    #[test]
    fn a_job_inside_a_job_has_its_own_buffers() {
        with(0, |outer, _| {
            let text = outer.alloc_str("outer");
            with(0, |inner, analysis| {
                assert_eq!((inner.capacity(), analysis.buffer_bytes()), (0, 0));
                inner.alloc_str("inner");
            });
            assert_eq!(text, "outer");
        });
        assert!(kept_bytes().is_some_and(|(arena, _)| arena > 0));
        with(0, |arena, _| assert_eq!(arena.used_bytes(), 0));
    }

    #[test]
    fn a_panic_leaves_no_buffers() {
        with(0, |arena, _| arena.alloc_str("kept").len());
        assert!(kept_bytes().is_some());
        let job = || with(0, |_, _| resume_unwind(Box::new("a test")));
        assert!(catch_unwind(job).is_err());
        assert_eq!(kept_bytes(), None);
        with(0, |arena, _| assert_eq!(arena.capacity(), 0));
        assert!(kept_bytes().is_some());
    }

    /// The limit is on what the arena has after its reset.
    #[test]
    fn a_large_arena_is_freed() {
        let after = |bytes: usize| {
            with(0, |arena, _| arena.alloc_str(&"x".repeat(bytes)).len());
            kept_bytes().expect("buffers").0
        };
        assert!((1..=ARENA_KEPT).contains(&after(ARENA_KEPT / 2)));
        assert_eq!(after(ARENA_KEPT + 1), 0);
        assert!((1..=ARENA_KEPT).contains(&after(1)));
    }
}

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
//! - [`make_room`] is about the heap itself: it grows in larger steps.
//! - The thread is that of the isolate, or its front-end worker when the isolate's stack has no room
//!   (`l1::LimitScope::small_here`). Isolates of one thread share them.
//! - The parse for the text of a TypeError (`site_text.rs`) is no small job. It uses the arena too,
//!   always the one of the worker.

use std::cell::Cell;

use oxc_allocator::Allocator;

use crate::scope::ScopeAnalysis;

/// The largest arena that a thread keeps, in bytes.
const ARENA_KEPT: usize = 1 << 20;
/// The largest scope pass buffers that a thread keeps, in bytes.
const ANALYSIS_KEPT: usize = 1 << 20;

thread_local! {
    static KEPT: Cell<Option<(Allocator, ScopeAnalysis)>> = const { Cell::new(None) };
}

/// Runs `job` with an empty arena and an empty analysis. The analysis that `job` leaves gives its
/// buffers to the next job.
pub(crate) fn with<R>(job: impl FnOnce(&Allocator, &mut ScopeAnalysis) -> R) -> R {
    let (mut arena, mut analysis) = KEPT.take().unwrap_or_default();
    let made = job(&arena, &mut analysis);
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

/// Below the size from which glibc maps a block by itself, and gives free memory back: 128 KB at
/// first, and then more.
const STEP: usize = 120 << 10;
/// A first call leaves some 8 KB, so one block of [`STEP`] is for this many of them.
const JOBS: u32 = 8;
/// The most room for an eval that is shorter. With 4 MB nothing was faster, and the first call of one
/// function of 600 KB took 4 MB more.
const MOST: usize = 1 << 20;

/// In the thread that asked for a compile of `bytes` bytes, after it and before the load of the unit.
/// `eval`: of an eval or of one function at its first call.
///
/// glibc only. A unit is many small blocks that stay. The heap grows by what one block needs, and in
/// every thread but the first one each growth is a system call: one for each 4 KB of small blocks. One
/// larger block, free again at once, makes them one call for its size. Nothing touches it, so it takes
/// no memory of its own.
///
/// But it also moves a limit. glibc maps a block by itself, with fresh pages each time, if it is larger
/// than all such blocks that were free again before. The block here is never smaller than the text, so
/// the copies of the next text of that size do not get fresh pages. All large blocks below its size are
/// then in the heap too, small ones that stay come to lie behind them, and that memory does not go back
/// to the system. So
/// - the block comes after the compile, never before: the tables of the first long text of a program are
///   mapped by themselves. With the block before it, one eval of 6,000 small functions took 28 MB in
///   place of 20 MB;
/// - only an `eval`, whose text comes again and again, gets more than its size.
pub(crate) fn make_room(bytes: usize, eval: bool) {
    thread_local! {
        static JOB: Cell<u32> = const { Cell::new(0) };
    }
    if cfg!(all(target_os = "linux", target_env = "gnu")) {
        let job = JOB.replace(JOB.get().wrapping_add(1));
        if let Some(room) = room(bytes, eval, job) {
            drop(std::hint::black_box(Vec::<u8>::with_capacity(room)));
        }
    }
}

/// The block of [`make_room`] for job number `job` of the thread. A unit has some 8 bytes for each byte
/// of its text.
fn room(bytes: usize, eval: bool, job: u32) -> Option<usize> {
    let unit = bytes.saturating_mul(8);
    let most = if eval { MOST } else { STEP };
    (unit > STEP || job.is_multiple_of(JOBS)).then(|| unit.clamp(STEP, most).max(bytes))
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
        with(|outer, _| {
            let text = outer.alloc_str("outer");
            with(|inner, analysis| {
                assert_eq!((inner.capacity(), analysis.buffer_bytes()), (0, 0));
                inner.alloc_str("inner");
            });
            assert_eq!(text, "outer");
        });
        assert!(kept_bytes().is_some_and(|(arena, _)| arena > 0));
        with(|arena, _| assert_eq!(arena.used_bytes(), 0));
    }

    #[test]
    fn a_panic_leaves_no_buffers() {
        with(|arena, _| arena.alloc_str("kept").len());
        assert!(kept_bytes().is_some());
        let job = || with(|_, _| resume_unwind(Box::new("a test")));
        assert!(catch_unwind(job).is_err());
        assert_eq!(kept_bytes(), None);
        with(|arena, _| assert_eq!(arena.capacity(), 0));
        assert!(kept_bytes().is_some());
    }

    /// A long text has room of its own; short ones share it.
    #[test]
    fn the_room_has_a_limit() {
        for job in 0..=JOBS {
            let shared = (job % JOBS == 0).then_some(STEP);
            for eval in [false, true] {
                for short in [0, STEP / 8] {
                    assert_eq!(room(short, eval, job), shared);
                }
                assert_eq!(room(MOST + 1, eval, job), Some(MOST + 1));
                assert_eq!(room(usize::MAX, eval, job), Some(usize::MAX));
            }
            assert_eq!(room(STEP / 2, false, job), Some(STEP));
            assert_eq!(room(STEP / 2, true, job), Some(4 * STEP));
            assert_eq!(room(MOST - 1, false, job), Some(MOST - 1));
            assert_eq!(room(MOST - 1, true, job), Some(MOST));
        }
        make_room(0, false);
        make_room(MOST, true);
    }

    /// The limit of the analysis counts the tables that only the scope pass has.
    #[test]
    fn a_large_analysis_is_freed() {
        for (room, kept) in [(ANALYSIS_KEPT, ANALYSIS_KEPT), (ANALYSIS_KEPT + 4, 0)] {
            with(|_, analysis| *analysis = ScopeAnalysis::with_table_room(room));
            assert_eq!(kept_bytes().map(|(_, analysis)| analysis), Some(kept));
        }
    }

    /// The limit is on what the arena has after its reset.
    #[test]
    fn a_large_arena_is_freed() {
        let after = |bytes: usize| {
            with(|arena, _| arena.alloc_str(&"x".repeat(bytes)).len());
            kept_bytes().expect("buffers").0
        };
        assert!((1..=ARENA_KEPT).contains(&after(ARENA_KEPT / 2)));
        assert_eq!(after(ARENA_KEPT + 1), 0);
        assert!((1..=ARENA_KEPT).contains(&after(1)));
    }
}

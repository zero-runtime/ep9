//! The memory of a parse and of a compile: the arena of the thread (`ep9_mem`, H41).
//!
//! ```text
//! with_arena(|arena| ...)   one job: a parse, or a parse and a compile
//!   tree, nodes, bytecode   slices of the arena, which own nothing, so nobody drops them
//!   what stays              copied once into blocks of their exact size (`Regex`)
//! the end of the job        the arena is empty again; its first 64 KiB stay for the next job
//! ```
//!
//! A job runs no JS. So a RegExp that is made while another one runs (a callback of `replace`, a
//! getter) finds the arena free. If a job starts in a job all the same, it gets an arena of its own.
//!
//! JS controls the size of a job, and a job has no error for "no memory". So it uses
//! [`Arena::no_host_limit`]: its kept first 64 KiB chunk and any allocation while
//! [`ep9_mem::Limits::max_bytes`] is set (or if lowered mid-job) come from the global allocator and
//! never count against `max_bytes`.

use std::alloc::Allocator;
use std::cell::Cell;

use ep9_mem::{AVec, Arena};

thread_local! {
    /// The arena of this thread, empty, while no job runs.
    static ARENA: Cell<Option<Arena>> = const { Cell::new(None) };
}

/// Runs `job` with an empty arena. Nothing of the arena can be in the result.
pub(crate) fn with_arena<R>(job: impl FnOnce(&Arena) -> R) -> R {
    // `Err`: the thread is at its end. The arena of the job then goes with the job.
    let mut arena = ARENA
        .try_with(Cell::take)
        .ok()
        .flatten()
        .unwrap_or_else(Arena::no_host_limit);
    let result = job(&arena);
    arena.reset();
    let _ = ARENA.try_with(|place| place.set(Some(arena)));
    result
}

/// The elements of a list that is done, for as long as the arena has them. Nobody drops them, so a type
/// that owns something else does not compile here.
pub(crate) fn done<'a, T>(mut list: AVec<'a, T>) -> &'a mut [T] {
    const { assert!(!std::mem::needs_drop::<T>()) };
    list.shrink_to_fit();
    list.leak()
}

/// One value in the arena, as [`done`].
pub(crate) fn one<T>(arena: &Arena, value: T) -> &T {
    const { assert!(!std::mem::needs_drop::<T>()) };
    Box::leak(Box::new_in(value, arena))
}

/// A copy of `list` in the arena.
pub(crate) fn copy<'a, T: Copy>(arena: &'a Arena, list: &[T]) -> &'a mut [T] {
    let mut copy = Vec::with_capacity_in(list.len(), arena);
    copy.extend_from_slice(list);
    done(copy)
}

/// A list of `length` times `value`.
pub(crate) fn filled<T: Copy, A: Allocator>(value: T, length: usize, memory: A) -> Vec<T, A> {
    let mut list = Vec::with_capacity_in(length, memory);
    list.resize(length, value);
    list
}

/// The arena of a test thread, for the trees and programs that a test passes around. Nobody gives it
/// back, so a test over many patterns takes an arena of its own for each.
#[cfg(test)]
pub(crate) fn kept() -> &'static Arena {
    thread_local!(static KEPT: &'static Arena = Box::leak(Box::default()));
    KEPT.with(|arena| *arena)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_finds_the_arena_empty_and_can_start_another_one() {
        for _ in 0..3 {
            let sum = with_arena(|outer| {
                assert_eq!(outer.used_bytes(), 0);
                let list = copy(outer, &[1u32, 2, 3]);
                let inner = with_arena(|inner| {
                    assert_eq!(inner.used_bytes(), 0);
                    copy(inner, &[100u32; 1000]).iter().sum::<u32>()
                });
                // The inner job took nothing of the outer one.
                assert_eq!(*list, [1, 2, 3]);
                inner + list.iter().sum::<u32>()
            });
            assert_eq!(sum, 100_006);
        }
    }

    #[test]
    fn a_job_that_panics_leaves_an_empty_arena() {
        let job =
            || with_arena(|arena| assert!(copy(arena, &[1u8; 100]).is_empty(), "as expected"));
        assert!(std::panic::catch_unwind(job).is_err());
        with_arena(|arena| assert_eq!(arena.used_bytes(), 0));
    }

    #[test]
    fn a_job_runs_while_its_thread_ends() {
        struct AtEnd(std::sync::mpsc::Sender<u32>);
        impl Drop for AtEnd {
            fn drop(&mut self) {
                let sum = with_arena(|arena| copy(arena, &[7u32; 6]).iter().sum());
                self.0.send(sum).expect("the test waits");
            }
        }
        thread_local!(static LAST: Cell<Option<AtEnd>> = const { Cell::new(None) });
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // Dropped after the arena or before it: both must work.
            LAST.set(Some(AtEnd(sender)));
            with_arena(|_| ());
        })
        .join()
        .expect("the thread");
        assert_eq!(receiver.recv(), Ok(42));
    }
}

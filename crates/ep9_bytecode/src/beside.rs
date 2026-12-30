//! Work on more than one thread for a big unit: a hash beside the other checks, and the functions of
//! the verifier. The answer is that of one thread doing the steps in their order.
//!
//! ```text
//!  beside(check, f)     f on this thread ───────────┬─► check failed: None, the answer of f is
//!                       check on a second thread ───┘     dropped; else the answer of f
//! ```
//!
//! No thread keeps anything after the call. A system that gives no thread gets one thread's work.

use std::sync::OnceLock;
use std::thread::{Builder, Scope, ScopedJoinHandle};

/// From this many bytes on a hash is worth a second thread: 256 KiB, about 0.1 ms with the SHA-256
/// instructions of a CPU, and the start of a thread is less than half of it.
pub const HASH_BESIDE: usize = 256 << 10;

/// The most threads beside the calling one that take a part of the functions of a unit.
pub(crate) const MORE_THREADS: usize = 3;

/// The stack of such a thread. The hash and the verifier do not recurse.
const STACK: usize = 128 << 10;

/// Starts `f` on a thread of `s`; an error gives nothing back, so `f` is a shared reference in the
/// callers that then run it themselves.
fn start<'s, 'e, T: Send + 's>(
    s: &'s Scope<'s, 'e>,
    f: impl FnOnce() -> T + Send + 's,
) -> Option<ScopedJoinHandle<'s, T>> {
    let thread = Builder::new().name("ep9-unit".into()).stack_size(STACK);
    thread.spawn_scoped(s, f).ok()
}

/// `f()`, if `check()` holds. With `big`, `check` runs on a second thread while this one runs `f`, so
/// `f` must take any input and have no effect but its answer; else `check` runs first.
pub fn beside<T>(big: bool, check: impl Fn() -> bool + Sync, f: impl FnOnce() -> T) -> Option<T> {
    if !big {
        return check().then(f);
    }
    std::thread::scope(|s| match start(s, &check) {
        Some(thread) => {
            let answer = f();
            // A thread that panicked gives no answer.
            thread.join().unwrap_or(false).then_some(answer)
        }
        None => check().then(f),
    })
}

/// How many threads the process can run at the same time (asked for once: the answer reads files on
/// Linux).
pub fn cpus() -> usize {
    static CPUS: OnceLock<usize> = OnceLock::new();
    *CPUS.get_or_init(|| std::thread::available_parallelism().map_or(1, usize::from))
}

/// Runs `work` on this thread, and at the same time on at most `more` other ones, but on no more
/// than the process has CPUs. `work` takes its parts itself, so any number of threads does all of them.
pub(crate) fn share<T: Send>(more: usize, work: impl Fn() -> T + Sync) -> Vec<T> {
    let more = more.min(cpus() - 1);
    std::thread::scope(|s| {
        let threads: Vec<_> = (0..more).map_while(|_| start(s, &work)).collect();
        let mut answers = vec![work()];
        for thread in threads {
            match thread.join() {
                Ok(answer) => answers.push(answer),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        answers
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn the_answer_is_that_of_the_steps_in_their_order() {
        for big in [false, true] {
            assert_eq!(beside(big, || true, || 7), Some(7));
            assert_eq!(beside(big, || false, || 7), None);
        }
        // With one thread, nothing runs behind a check that failed.
        assert_eq!(
            beside(false, || false, || panic!("not asked for")),
            None::<()>
        );
    }

    #[test]
    fn shared_work_is_done_once() {
        for more in [0, 1, 3, 100] {
            let next = AtomicUsize::new(0);
            let parts = share(more, || {
                std::iter::repeat_with(|| next.fetch_add(1, Ordering::Relaxed))
                    .take_while(|&i| i < 1000)
                    .collect::<Vec<_>>()
            });
            assert!(parts.len() <= more + 1);
            let mut all = parts.concat();
            all.sort_unstable();
            assert!(all.into_iter().eq(0..1000));
        }
    }
}

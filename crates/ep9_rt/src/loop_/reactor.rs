//! The POLL phase (lane L5 design RT-D5): the trait [`Reactor`] and the stage 1 reactor
//! [`ParkReactor`], a task list and a condition variable. tokio becomes the reactor at the first
//! async I/O source (stage 4); only this file changes then.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::Task;

/// The source of the POLL phase.
pub(crate) trait Reactor {
    /// Waits until a task is posted, a [`Waker::wake`] comes, or `timeout` passes (`None`: no
    /// limit; `Some(0)`: no wait). Moves the posted tasks into `out`, in post order.
    fn wait(&mut self, timeout: Option<Duration>, out: &mut Vec<Task>);
    /// A handle that other threads use to post tasks to this reactor and to wake it.
    fn waker(&self) -> Waker;
}

struct State {
    tasks: Vec<Task>,
    woken: bool,
}

struct Inner {
    state: Mutex<State>,
    cv: Condvar,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic on another thread while it held the lock leaves the list as it was.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Wakes the loop of a runtime from any thread (H40 rule 5: other threads reach the loop only
/// through it). `Send + Sync`; clones wake the same loop. A wake while the loop does not wait
/// makes its next POLL return at once.
#[derive(Clone)]
pub struct Waker {
    inner: Arc<Inner>,
}

impl Waker {
    /// Makes the POLL phase of the loop return (once).
    pub fn wake(&self) {
        self.inner.lock().woken = true;
        self.inner.cv.notify_one();
    }

    /// Posts `task` (a completion); the loop runs it after its next POLL.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "stage 4: an async op posts its completion; test T1.1 (i) posts one now"
        )
    )]
    pub(crate) fn post(&self, task: Task) {
        self.inner.lock().tasks.push(task);
        self.inner.cv.notify_one();
    }
}

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Waker").finish_non_exhaustive()
    }
}

/// The stage 1 reactor: no OS event source, only the tasks that a [`Waker`] posts.
pub(crate) struct ParkReactor {
    inner: Arc<Inner>,
}

impl ParkReactor {
    pub(crate) fn new() -> ParkReactor {
        ParkReactor {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    tasks: Vec::new(),
                    woken: false,
                }),
                cv: Condvar::new(),
            }),
        }
    }
}

impl Reactor for ParkReactor {
    fn wait(&mut self, timeout: Option<Duration>, out: &mut Vec<Task>) {
        let deadline = timeout.map(|t| Instant::now().checked_add(t));
        let mut st = self.inner.lock();
        loop {
            if !st.tasks.is_empty() || st.woken {
                st.woken = false;
                out.append(&mut st.tasks);
                return;
            }
            st = match deadline {
                // No limit: a timeout too large for an Instant waits as long as `None`.
                None | Some(None) => self
                    .inner
                    .cv
                    .wait(st)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(Some(end)) => {
                    let now = Instant::now();
                    if now >= end {
                        return;
                    }
                    self.inner
                        .cv
                        .wait_timeout(st, end.saturating_duration_since(now))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
        }
    }

    fn waker(&self) -> Waker {
        Waker {
            inner: Arc::clone(&self.inner),
        }
    }
}

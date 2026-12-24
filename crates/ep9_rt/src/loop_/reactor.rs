//! The POLL phase (lane L5 design RT-D5; H40-Q5): the trait [`Reactor`] and its one form
//! [`ParkReactor`]. Until the first listen it is the stage 1 reactor: a task list and a condition
//! variable, no OS event source. The first listen ([`Reactor::io_handle`]) makes a tokio
//! current-thread runtime (the IO and time drivers) on the JS thread; from then on each POLL wait
//! is one `block_on` of the IO pass. This file is the one place that makes a tokio runtime
//! (rt-guards.mjs TOKIO); a run with no listen makes none.
//!
//! ```text
//!  wait(t, io, out):
//!    no IO runtime ─► the condvar wait: a post, a wake, or t
//!    IO runtime    ─► rt.block_on(unconstrained) {   (no coop budget: see io_wait)
//!                       t == 0, or the last pass ended Ready before the IO driver turned:
//!                               turn_driver (self-wake once; tokio turns the IO/time drivers
//!                               with a 0 timeout without allocating its defer list)
//!                       pass:   io.poll_io (accept, read, write, close) ─► out
//!                               the posted tasks ─► out
//!                               Ready if: IO work, a task of the pass, a post, a wake, or
//!                               t == 0; else Pending
//!                               (park: an IO event, a post or a wake ends it)
//!                       t > 0:  the pass under a timeout that ends at now + t, not t + 1 ms
//!                               (tokio rounds a deadline up to the next ms tick: see io_wait)
//!                     }
//! ```

use std::future::poll_fn;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use super::Task;

/// tokio rounds a timer deadline up to the end of its ms tick (it adds this much, then takes the
/// floor; M: tokio-1.54.2 `runtime/time/source.rs` `deadline_to_tick`).
const TICK_ROUND: Duration = Duration::from_nanos(999_999);

/// The source of the POLL phase.
pub(crate) trait Reactor {
    /// Waits until a task is posted, a [`Waker::wake`] comes, an IO source of `io` does work, or
    /// `timeout` passes (`None`: no limit; `Some(0)`: no wait, but one IO pass). Moves the
    /// posted tasks into `out`, in post order, after the tasks of the IO pass.
    ///
    /// Calls `on_idle` at most once, right before blocking when `timeout != Some(Duration::ZERO)`
    /// and no IO work, posted task, or wake signal is already ready. Returns `true` when ready
    /// IO, a posted task, or a wake ended the wait; `false` on timeout (or zero timeout with
    /// nothing ready).
    fn wait_with_idle(
        &mut self,
        timeout: Option<Duration>,
        io: &mut dyn IoSources,
        out: &mut Vec<Task>,
        on_idle: &mut dyn FnMut(),
    ) -> bool;

    /// [`Self::wait_with_idle`] with no idle callback.
    #[cfg(test)]
    fn wait(&mut self, timeout: Option<Duration>, io: &mut dyn IoSources, out: &mut Vec<Task>) {
        let mut noop = || {};
        self.wait_with_idle(timeout, io, out, &mut noop);
    }
    /// The last wait looked for new OS events. False: it ended before that (work was there already),
    /// so a socket can have bytes that no IO pass saw.
    fn saw_io(&self) -> bool;
    /// A handle that other threads use to post tasks to this reactor and to wake it.
    fn waker(&self) -> Waker;
    /// The handle of the IO runtime. The first call makes the runtime (the first listen); an
    /// error keeps nothing.
    fn io_handle(&mut self) -> std::io::Result<tokio::runtime::Handle>;
    /// True once the IO runtime is made.
    fn io_started(&self) -> bool;
    /// Drops the IO runtime: the first listen made it and then failed, and an error keeps
    /// nothing. No source is registered with it. The waits are the condvar wait again.
    fn drop_io(&mut self);
}

/// The OS event sources of the POLL phase (the sockets of `net/`). `()` has none: the stage 1
/// form.
pub(crate) trait IoSources {
    /// One IO pass: the sources that tokio woke since the last pass do their work (accept, read,
    /// write, close) and push their tasks to `out`. True if one did any work; a task pushed to
    /// `out` ends the wait too. A source that waits again has its waker registered, with the
    /// waker of `cx` as the one it wakes.
    fn poll_io(&mut self, cx: &mut Context<'_>, out: &mut Vec<Task>) -> bool;
    /// The open sources (listeners and connections): each keeps the loop alive.
    fn live(&self) -> usize;
}

impl IoSources for () {
    fn poll_io(&mut self, _: &mut Context<'_>, _: &mut Vec<Task>) -> bool {
        false
    }

    fn live(&self) -> usize {
        0
    }
}

struct State {
    tasks: Vec<Task>,
    woken: bool,
    /// The waker of an IO wait that parks. It is set under this lock after the check for tasks
    /// and `woken`, so a post or a wake after that check sees it: no wake is lost.
    io_waker: Option<std::task::Waker>,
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
        let io = {
            let mut st = self.inner.lock();
            st.woken = true;
            st.io_waker.take()
        };
        self.inner.cv.notify_one();
        if let Some(w) = io {
            w.wake();
        }
    }

    /// Posts `task` (a completion); the loop runs it after its next POLL.
    pub(crate) fn post(&self, task: Task) {
        let io = {
            let mut st = self.inner.lock();
            st.tasks.push(task);
            st.io_waker.take()
        };
        self.inner.cv.notify_one();
        if let Some(w) = io {
            w.wake();
        }
    }
}

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Waker").finish_non_exhaustive()
    }
}

/// The reactor of a runtime: the condvar wait, and the tokio runtime from the first listen on.
pub(crate) struct ParkReactor {
    inner: Arc<Inner>,
    /// The IO runtime: `None` until the first [`Reactor::io_handle`] (no tokio cost before it).
    io: Option<tokio::runtime::Runtime>,
    /// The last IO pass ended Ready at its first poll, before the IO driver turned: the next
    /// wait turns the driver first.
    turn_first: bool,
}

impl ParkReactor {
    pub(crate) fn new() -> ParkReactor {
        ParkReactor {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    tasks: Vec::new(),
                    woken: false,
                    io_waker: None,
                }),
                cv: Condvar::new(),
            }),
            io: None,
            turn_first: false,
        }
    }

    /// The stage 1 wait: the condition variable, no OS source.
    fn park(
        &self,
        timeout: Option<Duration>,
        out: &mut Vec<Task>,
        on_idle: &mut dyn FnMut(),
    ) -> bool {
        let zero = timeout == Some(Duration::ZERO);
        let deadline = timeout
            .filter(|_| !zero)
            .map(|t| Instant::now().checked_add(t));
        let mut idled = false;
        let mut st = self.inner.lock();
        loop {
            if !st.tasks.is_empty() || st.woken {
                st.woken = false;
                out.append(&mut st.tasks);
                return true;
            }
            if zero {
                return false;
            }
            let wait_for = match deadline {
                // No limit: a timeout too large for an Instant waits as long as `None`.
                None | Some(None) => None,
                Some(Some(end)) => {
                    let now = Instant::now();
                    if now >= end {
                        return false;
                    }
                    Some(end.saturating_duration_since(now))
                }
            };
            if !idled {
                idled = true;
                drop(st);
                on_idle();
                st = self.inner.lock();
                continue;
            }
            st = match wait_for {
                None => self
                    .inner
                    .cv
                    .wait(st)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(rem) => {
                    self.inner
                        .cv
                        .wait_timeout(st, rem)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
        }
    }
}

/// Yields once inside `current_thread::Runtime::block_on` so tokio turns the IO and time drivers
/// with a 0 timeout, without allocating tokio's per-`block_on` defer list
/// (`tokio::task::yield_now` pushes a cloned `Waker` onto `Defer`, allocating 64 B on each
/// `block_on`). In tokio's `current_thread` scheduler, waking the `block_on` waker by ref sets
/// `shared.woken = true`, so returning `Poll::Pending` takes `park_yield` (`park_timeout(0)`)
/// with 0 heap allocations.
async fn turn_driver() {
    let mut yielded = false;
    poll_fn(|cx| {
        if yielded {
            Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await;
}

/// The IO wait: one `block_on` of the pass (the steps in the module doc). It returns after one
/// batch of IO work (libuv's form: POLL returns after its callbacks), so the loop reads
/// `alive()` again after each batch.
///
/// `block_on` polls the pass once before the IO driver turns. A pass that ends Ready at that
/// poll (a socket queued itself again: the read cap, the accept cap) has not seen new IO
/// events. If each wait did that, a socket with work in every pass would starve all others, so
/// `turn_first` makes the next wait turn the driver first.
///
/// The timeout: tokio rounds a deadline up to the next ms tick, then parks for (that tick -
/// the floor tick of now) ms from now. So `tokio::time::timeout(t)` ends at about t + 1 ms
/// (test K6). A deadline [`TICK_ROUND`] before `end` = now + t gives the tick floor(end), and the
/// park ends at `end`, as the condvar wait. If the park starts in a later tick than the one in
/// which `end` was read, that wait ends before `end`; then a second wait with the deadline
/// `end` (rounded up) runs to `end`. So no wait ends before its timeout (tests K3, K6).
fn io_wait(
    rt: &tokio::runtime::Runtime,
    inner: &Inner,
    timeout: Option<Duration>,
    io: &mut dyn IoSources,
    out: &mut Vec<Task>,
    turn_first: &mut bool,
    on_idle: &mut dyn FnMut(),
) -> bool {
    let zero = timeout == Some(Duration::ZERO);
    let turn = zero || *turn_first;
    let mut polls = 0u32;
    let mut ready = false;
    let mut idled = false;
    let mut pass = poll_fn(|cx| {
        polls += 1;
        // A task that the pass pushed ends the wait too, also with no other IO work (a handler
        // that pauses on bytes it got before; test N16).
        let n = out.len();
        let did = io.poll_io(cx, out) || out.len() > n;
        let mut st = inner.lock();
        let got = did || st.woken || !st.tasks.is_empty();
        st.woken = false;
        out.append(&mut st.tasks);
        if got || zero {
            ready = got;
            st.io_waker = None;
            Poll::Ready(())
        } else {
            st.io_waker = Some(cx.waker().clone());
            drop(st);
            // Fire `on_idle` right as POLL yields to tokio's park (never via an extra
            // `yield_now`, which allocates 64 B in tokio's defer list per `block_on` and would
            // regress `serve_alloc`).
            if !idled {
                idled = true;
                on_idle();
            }
            Poll::Pending
        }
    });
    // No coop budget in the pass: tokio stops a task after 128 ready polls, and a poll that the
    // budget stops defers its wake to the next park of the scheduler. A block_on that returns
    // Ready first drops that wake (the defer list is per block_on), so the source would never
    // run again. The caps of net/ (64 accepts, 4 reads per socket) bound a pass instead.
    rt.block_on(tokio::task::coop::unconstrained(async {
        if turn {
            // Self-wake once so the scheduler turns the IO and time drivers with a 0 timeout
            // before `pass` runs, with 0 allocations (no tokio `Defer` list).
            turn_driver().await;
        }
        match timeout
            .filter(|_| !zero)
            .and_then(|t| Instant::now().checked_add(t))
        {
            Some(end) => {
                // Elapsed at `end`: return with what `out` holds.
                let early = end.checked_sub(TICK_ROUND).unwrap_or(end);
                if tokio::time::timeout_at(early.into(), &mut pass)
                    .await
                    .is_err()
                    && Instant::now() < end
                {
                    let _ = tokio::time::timeout_at(end.into(), &mut pass).await;
                }
            }
            // No limit, a 0 timeout, or a timeout too large for an Instant (no limit, as the
            // condvar wait).
            None => pass.await,
        }
    }));
    // Ready at the first poll with no yield: the IO driver did not turn in this wait.
    *turn_first = !turn && polls == 1;
    // The wait is over: a later post or wake must not wake a block_on that has ended.
    inner.lock().io_waker = None;
    ready
}

impl Reactor for ParkReactor {
    fn wait_with_idle(
        &mut self,
        timeout: Option<Duration>,
        io: &mut dyn IoSources,
        out: &mut Vec<Task>,
        on_idle: &mut dyn FnMut(),
    ) -> bool {
        match &self.io {
            None => {
                debug_assert_eq!(io.live(), 0, "an open IO source with no IO runtime");
                self.park(timeout, out, on_idle)
            }
            Some(rt) => io_wait(
                rt,
                &self.inner,
                timeout,
                io,
                out,
                &mut self.turn_first,
                on_idle,
            ),
        }
    }

    fn saw_io(&self) -> bool {
        !self.turn_first
    }

    fn waker(&self) -> Waker {
        Waker {
            inner: Arc::clone(&self.inner),
        }
    }

    fn io_handle(&mut self) -> std::io::Result<tokio::runtime::Handle> {
        if let Some(rt) = &self.io {
            return Ok(rt.handle().clone());
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()?;
        let h = rt.handle().clone();
        self.io = Some(rt);
        Ok(h)
    }

    fn io_started(&self) -> bool {
        self.io.is_some()
    }

    fn drop_io(&mut self) {
        self.io = None;
        self.turn_first = false;
    }
}

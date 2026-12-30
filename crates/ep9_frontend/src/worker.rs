//! The sized-stack worker: every parse, semantic and scope pass runs on a thread whose stack is sized for the
//! depth cap (01-front-end §5 "Parse path", §6), but for the small jobs that the caller runs itself (l1.rs).
//!
//! ```text
//! caller thread                          front-end worker (one per caller thread, kept alive)
//!   run(job) --Job--> mailbox (1 slot) --> loop { take the job or park; job() }  STACK_BYTES
//!      ^                                                                |
//!      +--------- result or panic payload (a std sync channel) ---------+
//! ```
//!
//! - One worker per calling thread, kept in a thread local. The caller blocks until the job ends,
//!   so one worker and one job slot are enough, and isolates on one thread (D14) share it.
//! - One kind of job runs beside its caller: the helper of the recognizer ([`offer`],
//!   `recognize/ahead.rs`). The caller takes it back out of the slot, or tells it to stop, before it
//!   goes on to a job of the other kind. That one starts after the function that the helper reads.
//! - A job that runs on a worker thread runs inline: a nested call does not spawn a second worker.
//! - The job of a lazy eval text can answer and then park with its parse state (keep.rs).
//! - A panic inside the job is caught on the worker and resumed on the caller. The worker lives on.
//!   Under `panic = "abort"` the process aborts in the job, so nothing relies on the catch.
//! - The stack is a reservation. The OS commits pages only as deep as a job really goes.
//! - Dropping a worker sets the mailbox close flag and unparks the thread, which then ends on its
//!   own: no join (M2-P1-WIN-TLSJOIN), no lock, no allocation, no free (M7-P3-WIN-EXITHANG). The
//!   drop usually runs in the caller's thread-local destructor. At a Windows process exit the OS
//!   has then ended every other thread, maybe while one held a lock: a join panics (0xC0000409),
//!   and the lock stays locked for ever (CI 42484485512). Nothing is freed: the worker thread's
//!   own references keep the mailbox, its `Thread` and any kept key inside the mailbox alive.
//! - No job is left in the slot at the close: `run` waits for its reply, which the job sends after
//!   the thread took it out, and [`take_back`] takes out that of a helper. The loop reads the flag before the
//!   slot, so such a job would run.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;

use crate::keep::{self, Key, Reply};

pub(crate) type Job = Box<dyn FnOnce(&Mailbox) + Send>;

/// The worker thread could not be created (the OS refused the stack reservation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SpawnError {
    pub(crate) message: String,
}

/// The one-slot job mailbox of a worker, shared by the [`Worker`] and its thread.
pub(crate) struct Mailbox {
    /// Taken by caller (`send`, `ask_kept`) and worker thread, never by [`Worker`]'s drop.
    slot: Mutex<Slot>,
    /// Set by [`Worker`]'s drop: the thread ends when it finds the slot empty.
    closed: AtomicBool,
    /// Packed kept state (`KEEP_ACTIVE` bit + drop count); see the kept-state section below.
    keep_state: AtomicU64,
}

#[derive(Default)]
struct Slot {
    job: Option<Job>,
    resume: Option<Reply>,
    /// Input key of the parked job (keep.rs); owned in the mailbox so `Worker::drop` never frees.
    kept: Option<Arc<Key>>,
    /// The worker thread left its loop. Set under the lock, so a send after it is refused.
    gone: bool,
}

/// A front-end worker thread, owned through its mailbox; never joined (see the module doc).
struct Worker {
    stack_bytes: usize,
    mailbox: Arc<Mailbox>,
    thread: thread::Thread,
    _counted: Counted,
}

/// The workers of the process, so the threads that compile. Only [`has_a_spare_processor`] reads it.
static WORKERS: AtomicUsize = AtomicUsize::new(0);

/// One of [`WORKERS`].
struct Counted;

impl Counted {
    fn new() -> Self {
        WORKERS.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        WORKERS.fetch_sub(1, Ordering::Relaxed);
    }
}

thread_local! {
    static WORKER: RefCell<Option<Worker>> = const { RefCell::new(None) };
    static ON_WORKER: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// Test only: this thread cannot start a worker, as when the OS has no thread left.
    pub(crate) static NO_THREADS: Cell<bool> = const { Cell::new(false) };
    /// Test only: this thread takes a processor for spare, whatever the other tests do.
    pub(crate) static CROWDED: Cell<bool> = const { Cell::new(false) };
}

/// Run `job` on this thread's front-end worker, which has a `stack_bytes` stack.
///
/// A panic in `job` resumes on the caller. On a worker thread, `job` runs inline.
///
/// # Errors
///
/// Returns [`SpawnError`] if the worker thread cannot be created.
pub(crate) fn run<R, F>(stack_bytes: usize, job: F) -> Result<R, SpawnError>
where
    R: Send + 'static,
    F: FnOnce() -> R + Send + 'static,
{
    if ON_WORKER.with(Cell::get) {
        return Ok(job());
    }
    let (reply_tx, reply_rx) = mpsc::sync_channel::<thread::Result<R>>(1);
    let wrapped: Job = Box::new(move |_| {
        let result = panic::catch_unwind(AssertUnwindSafe(job));
        // The caller waits for this reply; it is gone only if the caller itself unwound.
        let _ = reply_tx.send(result);
    });
    post(stack_bytes, wrapped)?;
    match reply_rx.recv() {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(payload)) => resume(payload),
        // The job was dropped without a reply: the worker thread died. Never expected.
        Err(mpsc::RecvError) => Err(SpawnError {
            message: "the front-end worker stopped during a job".into(),
        }),
    }
}

/// Put `job` in the slot of this thread's worker, made or replaced if it has none of
/// `stack_bytes`. It ends the kept parse state (keep.rs): the parked job sees `job` and returns,
/// and the loop takes `job`. Not on a worker thread.
///
/// # Errors
///
/// Returns [`SpawnError`] if the worker thread cannot be created.
pub(crate) fn post(stack_bytes: usize, job: Job) -> Result<(), SpawnError> {
    let mut job = Some(job);
    WORKER.with(|cell| {
        let mut slot = cell.borrow_mut();
        if let Some(worker) = slot.as_ref() {
            worker.evict_kept();
        }
        // At most two tries: the second one follows a worker thread that ended (never expected).
        for _ in 0..2 {
            // A caller that needs a bigger stack than the current worker has gets a new worker.
            if slot.as_ref().is_some_and(|w| w.stack_bytes < stack_bytes) {
                *slot = None;
            }
            if slot.is_none() {
                *slot = Some(Worker::spawn(stack_bytes)?);
            }
            let worker = slot.as_ref().expect("set above");
            match worker.send(job.take().expect("sent at most once")) {
                Ok(()) => return Ok(()),
                Err(refused) => {
                    job = Some(refused);
                    *slot = None;
                }
            }
        }
        Err(SpawnError {
            message: "the front-end worker stopped twice".into(),
        })
    })
}

/// Whether the worker of this thread can run beside its caller with a processor that no other caller needs.
pub(crate) fn has_a_spare_processor() -> bool {
    #[cfg(test)]
    if CROWDED.get() {
        return true;
    }
    spare(ep9_bytecode::cpus(), WORKERS.load(Ordering::Relaxed))
}

/// So many threads may compile for one of them to have a helper: 1, or a quarter of the processors, which
/// can be cores with 2 threads each. (Measured on 4 processors with isolates that evaluate long texts all
/// the time, each one with a helper, and an idle one. 1 isolate took 0.93 to 0.96 of the time. 2 took 1.03
/// to 1.04 on x64 and 0.94 on arm64, 4 took 1.05 to 1.08.)
fn spare(cpus: usize, workers: usize) -> bool {
    cpus > 1 && workers <= (cpus / 4).max(1)
}

/// Gives `job` to the worker of this thread, if there is one that waits, and does not wait for it. The
/// caller calls [`take_back`] before it returns: the next job needs the slot. On a worker thread, or
/// with a kept parse state: false.
pub(crate) fn offer(job: Job) -> bool {
    if ON_WORKER.with(Cell::get) {
        return false;
    }
    WORKER.with(|cell| {
        let slot = cell.borrow();
        slot.as_ref().is_some_and(|worker| {
            worker.mailbox.keep_state.load(Ordering::Acquire) & KEEP_ACTIVE == 0
                && worker.send(job).is_ok()
        })
    })
}

/// Drops the job of [`offer`] if the worker has not started it.
pub(crate) fn take_back() {
    // No thread local any more: the thread ends, and nothing offers a job then.
    let job = WORKER.try_with(|cell| {
        let slot = cell.borrow();
        slot.as_ref().and_then(|w| w.mailbox.lock().job.take())
    });
    drop(job);
}

fn resume<R>(payload: Box<dyn Any + Send>) -> R {
    panic::resume_unwind(payload)
}

// The kept parse state of this thread (keep.rs). The worker publishes `Slot::kept` (kept alive by
// `Gone`, so timeout drops the full `Key` and `Worker::drop` never locks or frees:
// M7-P3-WIN-EXITHANG) and sets `KEEP_ACTIVE` in `Mailbox::begin_kept` before answering `parked`.
// `Mailbox::keep_state` packs bit 0 (`KEEP_ACTIVE`) with bits 1..64 (drop count in steps of
// `KEEP_DROP_STEP`): clearing `KEEP_ACTIVE` and incrementing the drop count happen in one CAS, so
// `release_kept`, `post`, and timeout can never double-count, miss a drop, or expose `ACTIVE == 0`
// before the drop count reflects it.

/// Bit 0 of [`Mailbox::keep_state`]: a parked job is active and claimable.
const KEEP_ACTIVE: u64 = 1;
/// Bits 1..64 of [`Mailbox::keep_state`]: dropped kept states on this mailbox.
const KEEP_DROP_STEP: u64 = 2;

use std::time::{Duration, Instant};

thread_local! {
    /// Drops harvested from previous workers of this thread (destructor-free for teardown safety).
    static RETIRED_DROPPED: Cell<u64> = const { Cell::new(0) };
}

/// Test only: the key of this thread's kept parse state. The parked job holds the key as long as
/// its state lives.
#[cfg(test)]
pub(crate) fn kept_key() -> Option<std::sync::Weak<Key>> {
    WORKER.with(|cell| {
        let slot = cell.borrow();
        let worker = slot.as_ref()?;
        if worker.mailbox.keep_state.load(Ordering::Acquire) & KEEP_ACTIVE == 0 {
            return None;
        }
        let guard = worker.mailbox.lock();
        let key = guard.kept.as_ref()?;
        Some(Arc::downgrade(key))
    })
}

/// Total kept states dropped on this thread (retired workers plus the current worker).
/// Safe during thread teardown: uses `try_with`, and [`Worker::drop`] saves the worker's drops
/// into destructor-free [`RETIRED_DROPPED`].
pub(crate) fn dropped_count() -> u64 {
    let retired = RETIRED_DROPPED.try_with(Cell::get).unwrap_or(0);
    let current = WORKER
        .try_with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|slot| slot.as_ref().map(|w| w.mailbox.dropped_count()))
                .unwrap_or(0)
        })
        .unwrap_or(0);
    retired + current
}

/// If this thread keeps the parse state of a key that `same` takes, on a worker of at least
/// `stack_bytes`: asks the parked job to go on. The receiver gets its answer, or an error when
/// the job is gone (never expected; the caller then compiles again).
pub(crate) fn ask_kept(
    stack_bytes: usize,
    same: impl FnOnce(&Key) -> bool,
) -> Option<mpsc::Receiver<thread::Result<keep::Answer>>> {
    WORKER.with(|cell| {
        let slot = cell.borrow();
        let worker = slot.as_ref().filter(|w| w.stack_bytes >= stack_bytes)?;
        let state = worker.mailbox.keep_state.load(Ordering::Acquire);
        if state & KEEP_ACTIVE == 0 {
            return None;
        }
        let key = {
            let slot = worker.mailbox.lock();
            if slot.gone {
                return None;
            }
            Arc::clone(slot.kept.as_ref()?)
        };
        // Compare outside the lock: `Key::text` can be ~1 MB.
        if !same(&key) {
            return None;
        }
        let (reply, answer) = mpsc::sync_channel(1);
        {
            let mut slot = worker.mailbox.lock();
            if slot.gone {
                return None;
            }
            let current = slot.kept.as_ref()?;
            if !Arc::ptr_eq(current, &key) {
                return None;
            }
            if worker
                .mailbox
                .keep_state
                .compare_exchange(
                    state,
                    state & !KEEP_ACTIVE,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_err()
            {
                return None;
            }
            slot.kept = None;
            slot.resume = Some(reply);
        }
        worker.thread.unpark();
        Some(answer)
    })
}

/// Ends the kept parse state of this thread, if it has one: one CAS and one unpark, no lock,
/// no allocation, no free, no wait. True: this call ended an active state.
pub(crate) fn release_kept() -> bool {
    // No thread local any more: the thread ends, and so did its worker.
    WORKER
        .try_with(|cell| cell.borrow().as_ref().is_some_and(Worker::evict_kept))
        .unwrap_or(false)
}

impl Mailbox {
    fn lock(&self) -> MutexGuard<'_, Slot> {
        // Only the debug_assert in `send` can panic under the lock; a poisoned lock is still a
        // sound slot.
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn dropped_count(&self) -> u64 {
        self.keep_state.load(Ordering::Acquire) >> 1
    }

    /// Publishes `key` in the slot and marks this worker's kept state active before the job
    /// answers `parked: true`. Returns the packed state word for [`Self::wait_kept`].
    pub(crate) fn begin_kept(&self, key: Arc<Key>) -> u64 {
        let mut slot = self.lock();
        debug_assert!(slot.resume.is_none());
        debug_assert!(slot.kept.is_none());
        slot.kept = Some(key);
        let prev = self.keep_state.fetch_or(KEEP_ACTIVE, Ordering::AcqRel);
        debug_assert_eq!(prev & KEEP_ACTIVE, 0, "begin_kept while already active");
        prev | KEEP_ACTIVE
    }

    /// Undoes [`Self::begin_kept`] when the caller receiver was gone before seeing `parked`.
    pub(crate) fn cancel_unreported_kept(&self, parked_state: u64) {
        let mut slot = self.lock();
        slot.kept = None;
        let _ = self.keep_state.compare_exchange(
            parked_state,
            parked_state & !KEEP_ACTIVE,
            Ordering::AcqRel,
            Ordering::Relaxed,
        );
    }

    /// The wait of a job that parks with its parse state (keep.rs), on the worker thread. A
    /// request to go on, or `None` when the job must return: `release_kept`, another job (`post`),
    /// worker close, or `timeout` expiry.
    pub(crate) fn wait_kept(&self, parked_state: u64, timeout: Duration) -> Option<Reply> {
        let deadline = Instant::now().checked_add(timeout);
        loop {
            // Lock-free signals first: close, caller release/evict/resume, or deadline expiry.
            let closed = self.closed.load(Ordering::Acquire);
            let active = self.keep_state.load(Ordering::Acquire) == parked_state;
            let remaining = deadline.map(|d| d.saturating_duration_since(Instant::now()));
            let timed_out = remaining.is_some_and(|r| r.is_zero());
            if closed || !active || timed_out {
                let mut slot = self.lock();
                if let Some(reply) = slot.resume.take() {
                    slot.kept = None;
                    return Some(reply);
                }
                if !closed && timed_out {
                    let _ = self.keep_state.compare_exchange(
                        parked_state,
                        (parked_state & !KEEP_ACTIVE).wrapping_add(KEEP_DROP_STEP),
                        Ordering::AcqRel,
                        Ordering::Relaxed,
                    );
                }
                slot.kept = None;
                return None;
            }
            match remaining {
                Some(rem) => thread::park_timeout(rem),
                None => thread::park(),
            }
        }
    }
}

/// Owned by the worker thread. On every end of the thread (a return or an unwind), it marks the
/// mailbox gone and drops a job, request, or key left in the slot, so its caller gets no reply.
/// A thread killed by the OS runs no drop; its caller is then the thread that ends the process.
struct Gone(Arc<Mailbox>);

impl Drop for Gone {
    fn drop(&mut self) {
        let left = {
            let mut slot = self.0.lock();
            slot.gone = true;
            (slot.job.take(), slot.resume.take(), slot.kept.take())
        };
        drop(left);
    }
}

impl Worker {
    fn spawn(stack_bytes: usize) -> Result<Self, SpawnError> {
        #[cfg(test)]
        if NO_THREADS.get() {
            let message = "a test: no thread".into();
            return Err(SpawnError { message });
        }
        let mailbox = Arc::new(Mailbox {
            slot: Mutex::new(Slot::default()),
            closed: AtomicBool::new(false),
            keep_state: AtomicU64::new(0),
        });
        let inbox = Gone(Arc::clone(&mailbox));
        // The handle is dropped at the end of this function: that detaches the thread.
        let handle = thread::Builder::new()
            .name("ep9-frontend".into())
            .stack_size(stack_bytes)
            .spawn(move || {
                ON_WORKER.with(|on| on.set(true));
                // Layer 1: the stack limit of this thread, from its own size (l1.rs). A nested
                // job (run on this thread) keeps it.
                crate::l1::start_thread(stack_bytes);
                let mailbox = &inbox.0;
                loop {
                    // The flag first, then the slot: a job put before the close (the store
                    // below is Release, this load is Acquire) is then in the slot.
                    let closed = mailbox.closed.load(Ordering::Acquire);
                    let job = {
                        let mut slot = mailbox.lock();
                        // A request or kept key is for a parked job only, and none is parked here.
                        slot.resume = None;
                        slot.kept = None;
                        slot.job.take()
                    };
                    match job {
                        Some(job) => job(mailbox),
                        None if closed => return,
                        // An unpark before this park leaves a token, so park returns at once.
                        None => thread::park(),
                    }
                }
            })
            .map_err(|err| SpawnError {
                message: format!(
                    "cannot reserve a {} MiB front-end stack: {err}",
                    stack_bytes >> 20
                ),
            })?;
        Ok(Self {
            stack_bytes,
            mailbox,
            thread: handle.thread().clone(),
            _counted: Counted::new(),
        })
    }

    /// Atomically ends the active kept state if any, incrementing the drop counter in the same
    /// CAS, and unparks the worker. Lock-free, allocation-free, wait-free.
    fn evict_kept(&self) -> bool {
        let cur = self.mailbox.keep_state.load(Ordering::Acquire);
        if cur & KEEP_ACTIVE == 0 {
            return false;
        }
        if self
            .mailbox
            .keep_state
            .compare_exchange(
                cur,
                (cur & !KEEP_ACTIVE).wrapping_add(KEEP_DROP_STEP),
                Ordering::AcqRel,
                Ordering::Relaxed,
            )
            .is_ok()
        {
            self.thread.unpark();
            true
        } else {
            false
        }
    }

    /// Put `job` in the slot and wake the thread. `Err(job)` when the thread has left its loop.
    fn send(&self, job: Job) -> Result<(), Job> {
        debug_assert_eq!(
            self.mailbox.keep_state.load(Ordering::Acquire) & KEEP_ACTIVE,
            0,
            "send before evict_kept"
        );
        {
            let mut slot = self.mailbox.lock();
            if slot.gone {
                return Err(job);
            }
            debug_assert!(slot.job.is_none(), "run waits for the reply of each job");
            slot.job = Some(job);
        }
        self.thread.unpark();
        Ok(())
    }
}

impl Drop for Worker {
    /// No join, no lock, no allocation and no free (see the module doc).
    fn drop(&mut self) {
        self.mailbox.closed.store(true, Ordering::Release);
        self.thread.unpark();
        // Preserve this worker's drops in destructor-free TLS so a later TLS destructor calling
        // `keep_counts()` (or a worker replacement in `post`) keeps an accurate count without
        // panicking. Only an atomic load and a const-TLS Cell write: no lock, alloc, or free.
        let n = self.mailbox.dropped_count();
        if n != 0 {
            let _ = RETIRED_DROPPED.try_with(|c| c.set(c.get() + n));
        }
        // The fields drop next: two `Arc` decrements that the thread's references keep above 0, and
        // that of [`WORKERS`].
    }
}

/// True on a front-end worker thread.
pub(crate) fn on_worker() -> bool {
    ON_WORKER.with(Cell::get)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const SMALL: usize = 1 << 20;

    #[test]
    fn runs_on_a_worker_and_returns_the_value() {
        assert!(!on_worker());
        let value = run(SMALL, || (on_worker(), 40 + 2)).unwrap();
        assert_eq!(value, (true, 42));
    }

    #[test]
    fn reuses_one_worker_per_thread() {
        let first = run(SMALL, || thread::current().id()).unwrap();
        let second = run(SMALL, || thread::current().id()).unwrap();
        assert_eq!(first, second);
        assert_ne!(first, thread::current().id());
    }

    #[test]
    fn nested_calls_run_inline() {
        let ids = run(SMALL, || {
            let outer = thread::current().id();
            let inner = run(SMALL, || thread::current().id()).unwrap();
            (outer, inner)
        })
        .unwrap();
        assert_eq!(ids.0, ids.1);
    }

    #[test]
    fn a_panic_resumes_on_the_caller_and_the_worker_lives_on() {
        let caught = panic::catch_unwind(|| run(SMALL, || panic!("boom")));
        let payload = caught.expect_err("the panic reaches the caller");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"boom"));
        assert_eq!(run(SMALL, || 7).unwrap(), 7);
    }

    #[test]
    fn a_bigger_request_replaces_the_worker() {
        let first = run(SMALL, || thread::current().id()).unwrap();
        let bigger = run(2 * SMALL, || thread::current().id()).unwrap();
        assert_ne!(first, bigger);
        // A smaller request reuses the bigger worker.
        assert_eq!(run(SMALL, || thread::current().id()).unwrap(), bigger);
    }

    #[test]
    fn a_worker_sets_its_stack_limit_and_a_nested_job_keeps_it() {
        let bytes = 4 * SMALL;
        // A new caller thread, so the worker is new and has this size (a test thread can hold
        // a bigger one from an earlier test).
        let (limit, nested, here) = thread::spawn(move || {
            run(bytes, move || {
                let here = crate::l1::stack_address();
                let limit = crate::l1::thread_limit();
                let nested = run(bytes, crate::l1::thread_limit).unwrap();
                (limit, nested, here)
            })
            .unwrap()
        })
        .join()
        .unwrap();
        assert_ne!(limit, 0, "the worker has no limit");
        assert_eq!(nested, limit, "a nested job got a new limit");
        // The room above the limit is the requested size minus RED, less the frames above the
        // first job.
        let room = here - limit;
        assert!(room <= bytes - crate::stack::RED, "room {room}");
        assert!(
            room + (64 << 10) >= bytes - crate::stack::RED,
            "room {room}"
        );
        // The caller thread has no limit of its own.
        assert_eq!(crate::l1::thread_limit(), 0);
    }

    #[test]
    fn a_helper_needs_a_spare_processor() {
        let most = |cpus| (0..99).take_while(|&workers| spare(cpus, workers)).last();
        assert_eq!(
            [0, 1, 2, 4, 7].map(most),
            [None, None, Some(1), Some(1), Some(1)]
        );
        assert_eq!([8, 16, 64].map(most), [Some(2), Some(4), Some(16)]);
    }

    /// Other tests run beside this one, but not hundreds of them.
    #[test]
    fn a_worker_that_ended_counts_no_more() {
        for _ in 0..600 {
            thread::spawn(|| run(SMALL, || ()).unwrap()).join().unwrap();
        }
        run(SMALL, || ()).unwrap();
        let now = WORKERS.load(Ordering::Relaxed);
        assert!((1..300).contains(&now), "{now} workers");
    }

    /// Sends one message when dropped. Kept in a thread local, it signals the end of a thread.
    struct SendOnDrop(mpsc::Sender<()>);

    impl Drop for SendOnDrop {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    thread_local! {
        static AT_THREAD_END: RefCell<Option<SendOnDrop>> = const { RefCell::new(None) };
    }

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn dropping_a_worker_does_not_wait_for_its_thread() {
        // M2-P1-WIN-TLSJOIN. At a Windows process exit the worker thread is already gone when the
        // owner's thread-local destructor drops the worker; a join there panics. A busy worker
        // stands in for that thread on every host: the drop must return without waiting for it.
        let worker = Worker::spawn(SMALL).unwrap();
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let (ended_tx, ended_rx) = mpsc::channel::<()>();
        let job: Job = Box::new(move |_| {
            AT_THREAD_END.with(|end| *end.borrow_mut() = Some(SendOnDrop(ended_tx)));
            let _ = gate_rx.recv();
        });
        assert!(worker.send(job).is_ok(), "the worker thread is alive");
        let (dropped_tx, dropped_rx) = mpsc::channel::<()>();
        thread::spawn(move || {
            drop(worker);
            let _ = dropped_tx.send(());
        });
        let dropped = dropped_rx.recv_timeout(WAIT);
        drop(gate_tx);
        assert!(dropped.is_ok(), "the drop waited for the worker thread");
        // The worker thread still ends on its own once its job and channel are done.
        assert!(
            ended_rx.recv_timeout(WAIT).is_ok(),
            "the worker thread did not end"
        );
    }

    #[test]
    fn dropping_a_worker_takes_no_lock_its_thread_may_hold() {
        // M7-P3-WIN-EXITHANG. At a Windows process exit the OS can end the worker thread while it
        // holds the mailbox lock, and nothing releases that lock. A helper thread that holds the
        // lock stands in for that thread on every host: the drop must return while it is held.
        let worker = Worker::spawn(SMALL).unwrap();
        let (ended_tx, ended_rx) = mpsc::channel::<()>();
        let (ran_tx, ran_rx) = mpsc::channel::<()>();
        let job: Job = Box::new(move |_| {
            AT_THREAD_END.with(|end| *end.borrow_mut() = Some(SendOnDrop(ended_tx)));
            let _ = ran_tx.send(());
        });
        assert!(worker.send(job).is_ok(), "the worker thread is alive");
        assert!(ran_rx.recv_timeout(WAIT).is_ok(), "the job did not run");
        let mailbox = Arc::clone(&worker.mailbox);
        let (locked_tx, locked_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let holder = thread::spawn(move || {
            let held = mailbox.lock();
            let _ = locked_tx.send(());
            let _ = release_rx.recv();
            drop(held);
        });
        assert!(
            locked_rx.recv_timeout(WAIT).is_ok(),
            "the helper has no lock"
        );
        let (dropped_tx, dropped_rx) = mpsc::channel::<()>();
        thread::spawn(move || {
            drop(worker);
            let _ = dropped_tx.send(());
        });
        let dropped = dropped_rx.recv_timeout(WAIT);
        drop(release_tx);
        holder.join().unwrap();
        assert!(dropped.is_ok(), "the drop waited for the mailbox lock");
        // With the lock free again, the worker thread sees the close and ends.
        assert!(
            ended_rx.recv_timeout(WAIT).is_ok(),
            "the worker thread did not end"
        );
    }

    #[test]
    fn dropping_a_worker_with_a_kept_state_takes_no_lock() {
        // M7-P3-WIN-EXITHANG with a parked kept state: `Worker::drop` must not take the mailbox
        // lock or drop `Key` on the caller thread.
        let worker = Worker::spawn(SMALL).unwrap();
        let (parked_tx, parked_rx) = mpsc::channel::<()>();
        let (ended_tx, ended_rx) = mpsc::channel::<()>();
        let key = crate::keep::Key::new(
            "function f() {}".to_owned(),
            ep9_bytecode::EvalContext::default(),
            crate::CompileOptions::default(),
        );
        let weak = Arc::downgrade(&key);
        let job: Job = Box::new(move |mailbox| {
            AT_THREAD_END.with(|end| *end.borrow_mut() = Some(SendOnDrop(ended_tx)));
            let state = mailbox.begin_kept(Arc::clone(&key));
            let _ = parked_tx.send(());
            let _ = mailbox.wait_kept(state, Duration::from_secs(60));
            drop(key);
        });
        assert!(worker.send(job).is_ok());
        assert!(parked_rx.recv_timeout(WAIT).is_ok());
        let mailbox = Arc::clone(&worker.mailbox);
        let (locked_tx, locked_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let holder = thread::spawn(move || {
            let held = mailbox.lock();
            let _ = locked_tx.send(());
            let _ = release_rx.recv();
            drop(held);
        });
        assert!(locked_rx.recv_timeout(WAIT).is_ok());
        let (dropped_tx, dropped_rx) = mpsc::channel::<()>();
        thread::spawn(move || {
            drop(worker);
            let _ = dropped_tx.send(());
        });
        let dropped = dropped_rx.recv_timeout(WAIT);
        drop(release_tx);
        holder.join().unwrap();
        assert!(dropped.is_ok(), "the drop waited for the mailbox lock");
        assert!(
            ended_rx.recv_timeout(WAIT).is_ok(),
            "the worker thread did not end"
        );
        // Once the worker exits, `Key` is fully dropped (both `Slot::kept` and job frame).
        let start = Instant::now();
        while weak.strong_count() > 0 {
            assert!(start.elapsed() < WAIT, "key was not dropped");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_caller_thread_that_ends_ends_its_worker_thread() {
        let (ended_tx, ended_rx) = mpsc::channel::<()>();
        thread::spawn(move || {
            run(SMALL, move || {
                AT_THREAD_END.with(|end| *end.borrow_mut() = Some(SendOnDrop(ended_tx)));
            })
            .unwrap();
        })
        .join()
        .unwrap();
        assert!(
            ended_rx.recv_timeout(WAIT).is_ok(),
            "the worker thread did not end"
        );
    }

    /// Linux x86-64 user code under Apple's Rosetta translator (Docker on Apple silicon). The
    /// translator aborts the process on an mmap it cannot place, where a real kernel returns
    /// ENOMEM ("rosetta error: could not find free space for allocation size 4000000001000").
    fn under_rosetta_for_linux() -> bool {
        cfg!(all(target_os = "linux", target_arch = "x86_64"))
            && std::fs::read_to_string("/proc/self/maps").is_ok_and(|m| m.contains("[rosetta]"))
    }

    #[test]
    fn an_impossible_stack_is_an_error_not_an_abort() {
        if under_rosetta_for_linux() {
            eprintln!(
                "skipped: the Rosetta translator aborts on a 1 PiB mmap (a real kernel fails it)"
            );
            return;
        }
        // 1 PiB is above every 64-bit user address space (47-48 bits), so no OS can reserve it.
        let result = run(1 << 50, || ());
        let err = result.expect_err("no OS reserves 1 PiB");
        assert!(err.message.contains("front-end stack"), "{err:?}");
        // The next call can still create a worker with a sane size.
        assert_eq!(run(SMALL, || 1).unwrap(), 1);
    }

    #[test]
    fn a_send_after_the_thread_left_its_loop_is_refused() {
        // The retry in `run` relies on this: the job comes back, it is not lost in the slot.
        let worker = Worker::spawn(SMALL).unwrap();
        let mailbox = Arc::clone(&worker.mailbox);
        let thread_end = worker.thread.clone();
        drop(worker);
        let start = std::time::Instant::now();
        while !mailbox.lock().gone {
            assert!(
                start.elapsed() < WAIT,
                "the worker thread did not leave its loop"
            );
            thread::sleep(Duration::from_millis(1));
        }
        let again = Worker {
            stack_bytes: SMALL,
            mailbox,
            thread: thread_end,
            _counted: Counted::new(),
        };
        let refused = again.send(Box::new(|_| ()));
        assert!(refused.is_err(), "a send to a gone thread was taken");
    }
}

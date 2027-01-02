//! The event loop (lane L5 design 5.1, 5.2; plan 07:18): own Rust code with the Node phases.
//! This module tree names no `ep9_vm` type (rt-guards.mjs LOOP): a [`TurnHost`] runs each task,
//! so the tests drive the loop with a host that only records the order.
//!
//! ```text
//!  run: alive()? then without end:                (a termination ─► stop: before each task,
//!                                                   each iteration and after the POLL wait)
//!    now = clock                                   (one read per iteration, one before POLL,
//!                                                   one after POLL)
//!    1 TIMERS   every timer with due <= now, list by list as in node (timers.rs) ─► one turn each
//!               (an interval reads the clock again just before its callback)
//!               not alive() ─► the end, but not in the first iteration (libuv's uv_run: the
//!               timers are the end of an iteration, and run once before the first one)
//!    2 PENDING  the sockets of node:net with something to tell that no event of the system
//!               brings (Net::take_fed) ─► one turn each; and again behind the turns of POLL,
//!               at most FED_ROUNDS times
//!    3 POLL     timeout 0 if immediates wait; else the next due time; else no limit
//!               (at most WAITER_SLICE while an Atomics.waitAsync waiter is pending)
//!               reactor.wait ─► IO events (net/; a byte handler may push Task::Io), then
//!               completions (the operations of node:fs) ─► one turn each; then the handles
//!               that got a signal, one Task::Wake each (handles.rs: which ones, in which
//!               order); a drain turn if waiters wait
//!               (no limit while only ops, handles or open sockets keep the loop alive;
//!               0 if a handle has a signal or closes)
//!               no work for IDLE_TRIM_MS: the host may give free memory back, once
//!               before the wait: the signals of the system that wait in ep9_platform mark the
//!               handles of their listeners
//!    4 CHECK    the immediates queued when the phase began ─► one turn each
//!               (one that threw leaves its drain to the next one: owes_drain)
//!    5 CLOSE    the handles that close, the last one closed first ─► one turn each
//!  a worker (Loop::start_in_poll): its entry is a callback of POLL, so the first iteration goes on
//!               at 4 CHECK
//!  alive() = ref'd timers and immediates + pending ops + ref'd or closing handles + open sockets
//!            + holds > 0 (a hold: a read of stdin, a write to a pipe that is full)
//!            (an Atomics.waitAsync waiter does not keep the loop alive: node's rule, RT call R3)
//!
//!  add_timer: due = clock + delay      (a fresh read, as node's setTimeout: GetNow calls
//!                                       uv_update_time; so the delay starts at the call)
//! ```

mod clock;
mod handles;
#[cfg(test)]
mod handles_tests;
mod immediates;
mod probes;
mod reactor;
mod slots;
#[cfg(test)]
mod tests;
mod timers;

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use handles::{Closed, Handles, Order, Sweep};
pub(crate) use handles::{Signal, Source};

pub(crate) use clock::{Clock, MonotonicClock, TestClock};
use immediates::Immediates;
use probes::Probes;
pub use reactor::Waker;
pub(crate) use reactor::{IoSources, ParkReactor, Reactor, Rt};
pub(crate) use slots::SLOT;
use timers::Timers;

use crate::net::child::Near;
use crate::net::sock::{Pass, SockEvent, SockKind, Wrote};
use crate::net::{ByteHandler, ListenOptions, Net};

/// How long [`Runtime::run_loop`](crate::Runtime::run_loop) runs (the libuv run modes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunMode {
    /// Until the loop is not alive, or a turn ends the run.
    Default,
    /// One iteration; POLL waits for the next due time or a completion if nothing is ready.
    Once,
    /// One iteration; POLL does not wait.
    NoWait,
}

/// The loop after [`Runtime::run_loop`](crate::Runtime::run_loop).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopState {
    /// Nothing keeps the loop alive, or the run ended (an uncaught error).
    Done,
    /// A timer, an immediate or an op is left.
    Alive,
}

/// The result of an async op (stage 4).
pub(crate) type OpResult = Result<i64, String>;

/// How often the end of a POLL looks at the list of [`Loop::run_fed`]: what a turn puts there runs before the
/// immediates (libuv: 8).
const FED_ROUNDS: u32 = 8;

/// One unit of work of the loop: the host runs one callback for it, then the drain. For an
/// [`Task::Io`] of the HTTP server it runs up to 16 callbacks (the pipelined requests), each with its
/// drain.
#[derive(Debug)]
pub(crate) enum Task {
    Timer(u32),
    /// An immediate. One with no [`SLOT`] is the empty one of [`Loop::run_immediates`]: only the drain.
    Immediate(u32),
    /// An op can go on: [`Loop::start_op`] posts it for the callback forms and promises of
    /// `node:fs`, whose work runs in this turn (stage 4: a thread that did the work posts it with
    /// [`Waker::post`]).
    Completion {
        op: u32,
        #[cfg_attr(
            not(test),
            expect(dead_code, reason = "stage 4: the turn gives it to the op")
        )]
        result: OpResult,
    },
    /// A handle got a [`Signal`] (a message port: its messages, a worker or a child process: its events,
    /// each with its drain).
    Wake(u32),
    /// The end of a worker, or the error before it ([`Source::First`]): one of them for each mark.
    First(u32),
    /// The child process with this handle has ended ([`Source::End`]).
    End(u32),
    /// A handle closed: its close callback.
    Close(u32),
    /// A byte handler asks for one turn (`net::ConnCx::push`; W4-4: a request id): the
    /// connection `handle` and the handler's `token`.
    Io {
        handle: u32,
        token: u32,
    },
    /// The socket of `node:net` with this id is ready for something: its events, each with its drain
    /// (`net/sock.rs`).
    Net(u32),
    /// The socket of `node:dgram` with this id is ready for something: its events, each with its drain
    /// (`net/udp.rs`).
    Udp(u32),
    /// A socket of one of these two closed: its close callback.
    NetClosed(u32),
    /// The watched files have events (`crate::watch`): each one in a turn of its own.
    #[cfg(unix)]
    Files,
    /// A signal of the system came for the listener with this handle ([`Source::Signal`]).
    Signal(u32),
    /// A standard stream has an event: the next one of its list (`node/stdio.rs`).
    Stream,
    /// No callback: only the drain (the `Atomics.waitAsync` waiters that ended; a checkpoint
    /// resolves their promises).
    Drain,
}

/// What a turn tells the loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Turn {
    Continue,
    /// End the run with this exit status: no more turns.
    Exit(u8),
}

/// Runs the tasks of the loop: the product host calls JS (turn.rs); the test host records.
pub(crate) trait TurnHost {
    /// One callback and the drain after it.
    fn run_task(&mut self, task: Task) -> Turn;
    /// Runs a non-empty contiguous batch of [`Task::Io`] tasks from one POLL pass.
    ///
    /// The caller checks [`TurnHost::terminated`] before invoking this method. The default
    /// implementation runs each task through [`TurnHost::run_task`] (checking `terminated` before
    /// each subsequent task) so test hosts observe the exact per-task contract. The product host
    /// overrides this to reuse shared batch setup across ready `Task::Io` connections while
    /// preserving per-request microtask drains, unhandled-rejection checks, termination checks,
    /// and per-connection flushes.
    fn run_io_batch(&mut self, tasks: &[Task]) -> Option<Stop> {
        for (idx, task) in tasks.iter().enumerate() {
            let Task::Io { handle, token } = *task else {
                continue;
            };
            if idx > 0 && self.terminated() {
                return Some(Stop::Terminated);
            }
            if let Turn::Exit(s) = self.run_task(Task::Io { handle, token }) {
                return Some(Stop::Exit(s));
            }
        }
        None
    }
    /// The `Atomics.waitAsync` waiters of the isolate. They do not keep the loop alive (node
    /// exits with a waiter pending: RT call R3); while something else keeps it alive, POLL
    /// waits at most [`WAITER_SLICE`] and then runs a drain turn, so a waiter that a notify from
    /// another thread ended resolves (no wake hook yet: HH-6).
    fn waiters(&mut self) -> usize {
        0
    }
    /// True when the isolate is terminated (`TerminateHandle`): the loop stops, no more turns
    /// (design 5.3). The loop asks before each task, so an idle loop (a waiter, an interval, a
    /// long sleep) stops too: no JS runs that would see the termination.
    fn terminated(&mut self) -> bool {
        false
    }
    /// True after an immediate or a signal that threw, if the run goes on: its drain did not run yet. node runs the
    /// next callback first.
    fn owes_drain(&self) -> bool {
        false
    }
    /// Called right before POLL actually blocks (`timeout != Some(Duration::ZERO)` and no IO
    /// work, queued task, or wake signal is already ready). The product host releases any kept
    /// lazy-eval parse state immediately so an idle loop holds 0 bytes of parse state. Must not
    /// re-enter the `Loop`.
    fn on_idle(&mut self) {}
    /// True if the host holds memory that [`TurnHost::trim`] would give back. The loop asks before
    /// each POLL.
    fn trim_due(&mut self) -> bool {
        false
    }
    /// No task ran for [`IDLE_TRIM_MS`]: gives free memory back to the system. False: not now, as a request
    /// waits for its answer. The loop asks again after another second without work.
    fn trim(&mut self) -> bool {
        true
    }
    /// Called after the POLL wait, before the tasks of this POLL run: the product host serves the
    /// debugger, whose endpoint wakes the wait.
    fn polled(&mut self) -> Turn {
        Turn::Continue
    }
}

/// How long the loop has no work before [`TurnHost::trim`]. A loop under load never waits that long, so
/// it keeps its pages.
pub(crate) const IDLE_TRIM_MS: u64 = 1_000;

/// No trim if a timer is due less than this after it: the timer would wait for its end. A trim takes 15 to
/// 20 ms with 25 MB alive on a server core, and it marks no more than 32 MiB of old cells (`ep9_heap`
/// `Heap::idle_trim_due`).
pub(crate) const TRIM_ROOM_MS: u64 = 50;

/// The longest POLL wait while an `Atomics.waitAsync` waiter is pending (and something else
/// keeps the loop alive).
pub(crate) const WAITER_SLICE: Duration = Duration::from_millis(5);

/// How [`Loop::run`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    Done,
    Alive,
    Exit(u8),
    /// The host was terminated ([`TurnHost::terminated`]).
    Terminated,
}

struct Core {
    /// The cached time (ms): the last clock read (the start of the iteration, before and after
    /// POLL, in `add_timer` and `io_age`, before an interval callback). It never goes back.
    now: u64,
    /// The time after the last POLL that looked for new OS events ([`Reactor::saw_io`]).
    io_seen: u64,
    /// The time of the first POLL since the loop had work (`None`: it had some since the last POLL): a
    /// task, bytes of a connection, a wake, an `Atomics.waitAsync` waiter. An interval that does not keep
    /// the loop alive, as the sweep of the servers, is no work here.
    idle_from: Option<u64>,
    /// The last id given out (timers and immediates share the ids: the keep table key).
    last_id: u32,
    timers: Timers,
    live_immediates: Immediates,
    /// Ops whose completion has not run yet.
    live_ops: HashSet<u32>,
    /// The wake-up handles (message ports, child processes, workers).
    handles: Handles,
    /// What [`Loop::hold`] counts.
    holds: usize,
    /// The time of the first [`Loop::run`], or of [`Loop::start_in_poll`].
    started: Option<Instant>,
    /// [`Loop::start_in_poll`]: the next run starts at CHECK.
    in_poll: bool,
}

/// How long a loop has waited in POLL (libuv's `uv_metrics_idle_time`): any thread can read it, also in
/// the middle of a wait.
pub(crate) struct Idle {
    start: Instant,
    /// The waits that have ended, in ns; while one runs, less the time of its start (from `start`, and 1 ns
    /// more, so this is below 0 then).
    waited: AtomicI64,
}

impl Default for Idle {
    fn default() -> Idle {
        Idle {
            start: Instant::now(),
            waited: AtomicI64::new(0),
        }
    }
}

impl Idle {
    fn now(&self) -> i64 {
        i64::try_from(self.start.elapsed().as_nanos()).map_or(i64::MAX, |ns| ns.saturating_add(1))
    }

    fn begin(&self) {
        self.waited.fetch_sub(self.now(), Ordering::Relaxed);
    }

    fn end(&self) {
        self.waited.fetch_add(self.now(), Ordering::Relaxed);
    }

    /// The waits so far, in ms.
    pub(crate) fn ms(&self) -> f64 {
        let waited = self.waited.load(Ordering::Relaxed);
        let ns = if waited < 0 {
            waited.saturating_add(self.now()).max(0)
        } else {
            waited
        };
        ns as f64 / 1e6
    }
}

/// The loop of one runtime. Its methods take `&self` and borrow the state only inside the
/// call, never across a turn: a callback that runs JS sets and clears timers through them.
pub(crate) struct Loop {
    core: RefCell<Core>,
    clock: Box<dyn Clock>,
    /// The sockets. Declared before `reactor`: Rust drops fields in order, so the sockets close
    /// before the IO runtime they are registered with.
    net: RefCell<Net>,
    reactor: RefCell<Box<dyn Reactor>>,
    /// What measures the loop, and the counts of `nodeTiming.uvMetricsInfo`.
    probes: Probes,
    /// The time that POLL waited (`performance.eventLoopUtilization`; the parent of a worker reads it too).
    idle: Arc<Idle>,
    /// The task list of POLL, empty between 2 polls: kept, so a POLL allocates nothing in the
    /// steady state (R40 W4-4: a request allocates nothing on the Rust side).
    polled: RefCell<Vec<Task>>,
}

impl Loop {
    pub(crate) fn new(clock: Box<dyn Clock>, reactor: Box<dyn Reactor>) -> Loop {
        let now = clock.now_ms();
        Loop {
            core: RefCell::new(Core {
                now,
                io_seen: now,
                idle_from: None,
                last_id: 0,
                timers: Timers::default(),
                live_immediates: Immediates::default(),
                live_ops: HashSet::new(),
                handles: Handles::new(Order::SYSTEM),
                holds: 0,
                started: None,
                in_poll: false,
            }),
            idle: Arc::default(),
            probes: Probes::default(),
            clock,
            net: RefCell::new(Net::default()),
            reactor: RefCell::new(reactor),
            polled: RefCell::default(),
        }
    }

    /// A new id for a timer, an immediate or an op: 1 to `i32::MAX` (a JS int32), never the id of
    /// a live one.
    pub(crate) fn next_id(&self) -> u32 {
        let mut c = self.core.borrow_mut();
        loop {
            c.last_id = if c.last_id >= i32::MAX as u32 {
                1
            } else {
                c.last_id + 1
            };
            let id = c.last_id;
            let live =
                c.timers.contains(id) || c.live_immediates.contains(id) || c.live_ops.contains(&id);
            if !live {
                return id;
            }
        }
    }

    /// Sets the timer `id` to run `delay` ms after now; again every `delay` ms if `repeat`.
    /// "Now" is a fresh clock read, not the time of the iteration: JS work before the call
    /// (a long entry, a slow callback) does not make the timer due early. Node reads the clock
    /// here too (`insert` calls `getLibuvNow`).
    pub(crate) fn add_timer(&self, id: u32, delay: u64, repeat: bool) {
        self.add_timer_at(id, self.update_now(), delay, repeat);
    }

    /// [`Loop::add_timer`] with the delay from the time `start` on.
    pub(crate) fn add_timer_at(&self, id: u32, start: u64, delay: u64, repeat: bool) {
        self.core
            .borrow_mut()
            .timers
            .insert(id, start, delay, repeat);
    }

    /// The cached time: after [`Loop::add_timer`] its clock read, in the callback of an interval the
    /// one just before it.
    pub(crate) fn now(&self) -> u64 {
        self.core.borrow().now
    }

    /// True if the timer `id` waits for its due time ([`Timers::waits`]).
    pub(crate) fn timer_waits(&self, id: u32) -> bool {
        self.core.borrow().timers.waits(id)
    }

    /// Clears the timer `id`; false if it is not live.
    pub(crate) fn clear_timer(&self, id: u32) -> bool {
        self.core.borrow_mut().timers.remove(id)
    }

    /// Clears the timer or the immediate with the id of a place ([`SLOT`]).
    pub(crate) fn clear_place(&self, id: u32) {
        let mut c = self.core.borrow_mut();
        c.timers.remove(id);
        c.live_immediates.remove(id);
    }

    /// No place is given out any more: the lists of the places go.
    pub(crate) fn drop_places(&self) {
        let mut c = self.core.borrow_mut();
        c.timers.drop_list();
        c.live_immediates.drop_list();
    }

    /// True while the timer `id` can run again: set and not run yet, or an interval.
    #[cfg(test)]
    pub(crate) fn timer_live(&self, id: u32) -> bool {
        self.core.borrow().timers.contains(id)
    }

    /// `Timeout.ref()` and `unref()` (stage 3); false if the timer is not live.
    pub(crate) fn set_timer_ref(&self, id: u32, refed: bool) -> bool {
        self.core.borrow_mut().timers.set_ref(id, refed)
    }

    /// Queues the immediate `id` for the CHECK phase.
    pub(crate) fn add_immediate(&self, id: u32) {
        self.core.borrow_mut().live_immediates.push(id);
    }

    /// `Immediate.ref()` and `unref()`: nothing if `id` is not queued.
    pub(crate) fn set_immediate_ref(&self, id: u32, refed: bool) {
        self.core.borrow_mut().live_immediates.set_ref(id, refed);
    }

    /// Clears the immediate `id`; false if it is not queued.
    #[cfg(test)]
    pub(crate) fn clear_immediate(&self, id: u32) -> bool {
        self.core.borrow_mut().live_immediates.remove(id)
    }

    /// The op `id` ([`Loop::next_id`]) starts: it will post one [`Task::Completion`].
    pub(crate) fn begin_op(&self, id: u32) {
        self.core.borrow_mut().live_ops.insert(id);
    }

    /// The op `id` runs in the next POLL phase, in the order of the calls. In node the result of a
    /// file operation comes there: before the immediates of that iteration, and after those that
    /// waited when an immediate started it.
    pub(crate) fn start_op(&self, id: u32) {
        self.begin_op(id);
        self.waker().post(Task::Completion {
            op: id,
            result: Ok(0),
        });
    }

    /// The ops that are to end, in the order of their starts.
    pub(crate) fn ops(&self) -> Vec<u32> {
        let mut ops: Vec<u32> = self.core.borrow().live_ops.iter().copied().collect();
        ops.sort_unstable();
        ops
    }

    /// Something waits for another thread, which will [`Waker::post`]: the loop stays alive until
    /// [`Loop::release`].
    pub(crate) fn hold(&self) {
        self.core.borrow_mut().holds += 1;
    }

    /// Ends one [`Loop::hold`].
    pub(crate) fn release(&self) {
        let mut c = self.core.borrow_mut();
        c.holds = c.holds.saturating_sub(1);
    }

    /// The timers and the immediates that keep the loop alive (`process.getActiveResourcesInfo`).
    pub(crate) fn refed(&self) -> (usize, usize) {
        let c = self.core.borrow();
        (c.timers.refed(), c.live_immediates.len())
    }

    pub(crate) fn waker(&self) -> Waker {
        self.reactor.borrow().waker()
    }

    /// The code that the caller runs now, before the first [`Loop::run`], is a callback of POLL: that run
    /// goes on with CHECK. The entry of a worker is one (in node it runs in the message that brings
    /// it), so its immediates come before its timers and before what comes from outside.
    pub(crate) fn start_in_poll(&self) {
        let mut c = self.core.borrow_mut();
        c.started = Some(Instant::now());
        c.in_poll = true;
    }

    /// Was this loop busy until long after the time `at`, at which a worker ended (`handles.rs`)?
    pub(crate) fn was_busy(&self, at: Instant) -> bool {
        self.core.borrow().handles.was_busy(at)
    }

    /// [`Loop::was_busy`] says yes from `limit` on: a test does not depend on the speed of the machine.
    #[cfg(test)]
    pub(crate) fn set_worker_busy(&self, limit: Duration) {
        self.core.borrow_mut().handles.worker_busy = limit;
    }

    /// The messages of the worker with the handle `id` come to the port `port`: its end comes behind them.
    pub(crate) fn set_worker_port(&self, id: u32, port: u32) {
        self.core.borrow_mut().handles.set_port(id, port);
    }

    /// The time of the first [`Loop::run`], or of [`Loop::start_in_poll`].
    pub(crate) fn started(&self) -> Option<Instant> {
        self.core.borrow().started
    }

    /// Calls `f` each `every` ms, or in each iteration with the time in ns that it took beside its wait. It keeps
    /// nothing alive.
    pub(crate) fn add_probe(&self, every: Option<u64>, f: Box<dyn Fn(u64)>) -> u32 {
        let id = self.next_id();
        self.probes.add(id, every, self.core.borrow().now, f);
        id
    }

    pub(crate) fn remove_probe(&self, id: u32) {
        self.probes.remove(id);
    }

    /// The iterations, the events of POLL, and those of them that did not wait.
    pub(crate) fn counts(&self) -> [u64; 3] {
        self.probes.counts()
    }

    /// The idle time of this loop.
    pub(crate) fn idle(&self) -> Arc<Idle> {
        Arc::clone(&self.idle)
    }

    /// The waits of this loop so far, in ms.
    pub(crate) fn idle_ms(&self) -> f64 {
        self.idle.ms()
    }

    /// A new handle: its id and its signal (`handles.rs`). It has a reference. `None`: no id is left.
    pub(crate) fn open_handle(&self) -> Option<(u32, Signal)> {
        self.core.borrow_mut().handles.open(|| self.waker())
    }

    /// Closes the handle `id`: its [`Task::Close`] runs in the next CLOSE phase.
    pub(crate) fn close_handle(&self, id: u32) {
        self.core.borrow_mut().handles.close(id);
    }

    /// The handle `id` is there and does not close.
    pub(crate) fn handle_open(&self, id: u32) -> bool {
        self.core.borrow().handles.is_open(id)
    }

    /// A handle with a reference keeps the loop alive.
    pub(crate) fn set_handle_ref(&self, id: u32, refed: bool) {
        self.core.borrow_mut().handles.set_ref(id, refed);
    }

    /// The handle `id` has a reference; `None` for a closed one.
    pub(crate) fn handle_ref(&self, id: u32) -> Option<bool> {
        self.core.borrow().handles.has_ref(id)
    }

    /// True once the IO runtime is made (the first listen).
    #[cfg(test)]
    pub(crate) fn io_started(&self) -> bool {
        self.reactor.borrow().io_started()
    }

    /// The open listeners and connections.
    #[cfg(test)]
    pub(crate) fn net_live(&self) -> usize {
        self.net.borrow().live()
    }

    /// The bytes not written yet and the capacity of the out buffer of the connection `id`.
    #[cfg(test)]
    pub(crate) fn net_out(&self, id: u32) -> Option<(usize, usize)> {
        self.net.borrow().out_room(id)
    }

    /// Gives the sockets to `f` (outside POLL), so that a net test reads a connection (N13).
    #[cfg(test)]
    pub(crate) fn net_view<R>(&self, f: impl FnOnce(&Net) -> R) -> R {
        f(&self.net.borrow())
    }

    /// Ref'd timers and immediates, pending ops, handles or open sockets. An `Atomics.waitAsync` waiter
    /// does not count (node's rule; RT call R3).
    pub(crate) fn alive(&self) -> bool {
        let c = self.core.borrow();
        c.timers.refed() > 0
            || !c.live_immediates.is_empty()
            || !c.live_ops.is_empty()
            || c.handles.alive()
            || c.holds > 0
            || self.net.borrow().holding() > 0
    }

    /// Reads the clock into the cached time (it never goes back) and gives it. Node's `GetNow`
    /// does the same (it calls `uv_update_time`). POLL reads the clock first, so its timeout
    /// counts from a fresh read: a long callback in TIMERS does not make POLL oversleep.
    pub(crate) fn update_now(&self) -> u64 {
        let t = self.clock.now_ms();
        let mut c = self.core.borrow_mut();
        c.now = c.now.max(t);
        c.now
    }

    /// How long ago POLL last looked at the sockets: bytes that came since then can wait there, not
    /// read. A timer of a connection counts to that time, not to now.
    pub(crate) fn io_age(&self) -> Duration {
        let now = self.update_now();
        Duration::from_millis(now - self.core.borrow().io_seen)
    }

    /// Runs `task` unless the host is terminated; `Some` ends the run.
    fn task(&self, host: &mut dyn TurnHost, task: Task) -> Option<Stop> {
        if host.terminated() {
            return Some(Stop::Terminated);
        }
        match host.run_task(task) {
            Turn::Exit(s) => Some(Stop::Exit(s)),
            Turn::Continue => None,
        }
    }

    /// Runs the loop in `mode` (the phases in the module doc).
    pub(crate) fn run(&self, host: &mut dyn TurnHost, mode: RunMode) -> Stop {
        let mut first = true;
        let in_poll = {
            let mut c = self.core.borrow_mut();
            c.started.get_or_insert_with(Instant::now);
            std::mem::take(&mut c.in_poll)
        };
        if in_poll {
            // The rest of the iteration that the caller has begun.
            first = false;
            if host.terminated() {
                return Stop::Terminated;
            }
            if let Some(s) = self.run_fed(host, FED_ROUNDS) {
                return s;
            }
            if let Some(s) = self.run_immediates(host) {
                return s;
            }
            if let Some(s) = self.run_closes(host) {
                return s;
            }
        }
        loop {
            if host.terminated() {
                return Stop::Terminated;
            }
            if first && !self.alive() {
                return Stop::Done;
            }
            self.update_now();
            if let Some(s) = self.run_timers(host) {
                return s;
            }
            // (libuv's uv_run: an iteration ends with its timers, and then it asks what is alive)
            if !std::mem::take(&mut first) && !self.alive() {
                return Stop::Done;
            }
            if let Some(s) = self.poll(host, mode) {
                return s;
            }
            if let Some(s) = self.run_immediates(host) {
                return s;
            }
            if let Some(s) = self.run_closes(host) {
                return s;
            }
            if mode == RunMode::Default {
                continue;
            }
            if mode == RunMode::Once {
                // libuv UV_RUN_ONCE: the timers that POLL waited for run in this call.
                self.update_now();
                if let Some(s) = self.run_timers(host) {
                    return s;
                }
            }
            return if self.alive() {
                Stop::Alive
            } else {
                Stop::Done
            };
        }
    }

    /// TIMERS: every live timer due at the time the phase began (`now`, kept for the whole
    /// phase), in the order of `timers.rs`. A timer that a callback sets with a delay of 1 ms or more
    /// (the globals never set less) is due after `now` (its base is a fresh read, never less
    /// than `now`), so it runs in a later iteration. An interval reads the clock just before
    /// its callback and runs again `repeat` ms after that time (node's `listOnTimeout`).
    fn run_timers(&self, host: &mut dyn TurnHost) -> Option<Stop> {
        let now = self.core.borrow().now;
        self.probes.tick(now);
        loop {
            let Some((id, interval)) = ({
                let mut c = self.core.borrow_mut();
                c.timers.pop_due(now).map(|id| {
                    if !c.timers.in_background(id) {
                        c.idle_from = None;
                    }
                    (id, c.timers.repeats(id))
                })
            }) else {
                if host.owes_drain() {
                    return self.task(host, Task::Drain);
                }
                return None;
            };
            let start = if interval { self.update_now() } else { now };
            if let Some(s) = self.task(host, Task::Timer(id)) {
                return Some(s);
            }
            self.core.borrow_mut().timers.rearm(id, start);
        }
    }

    /// POLL: waits for the next due time (0 if immediates wait, a handle has a signal or closes, `mode`
    /// is NoWait or nothing keeps the loop alive any more; no limit if
    /// only ops, handles or open sockets keep the loop alive), then runs the tasks of the IO pass and
    /// the completions, then the handles with a signal, then a drain turn if waiters
    /// are pending.
    fn poll(&self, host: &mut dyn TurnHost, mode: RunMode) -> Option<Stop> {
        if let Some(s) = self.run_fed(host, 1) {
            return Some(s);
        }
        let waiters = host.waiters();
        // One that the program sent to itself is at its handle now, before the immediates of this iteration.
        ep9_platform::signal::dispatch();
        self.update_now();
        // The last timer that counts can have run in TIMERS: an unref'd timer is no reason to wait
        // (libuv's uv_backend_timeout).
        let alive = self.alive();
        let timeout = {
            let mut c = self.core.borrow_mut();
            if mode == RunMode::NoWait
                || !alive
                || !c.live_immediates.is_empty()
                || c.handles.ready()
                || self.net.borrow().has_fed()
            {
                Some(Duration::ZERO)
            } else if let Some(due) = c.timers.next_due() {
                Some(Duration::from_millis(due.saturating_sub(c.now)))
            } else if !c.live_ops.is_empty()
                || c.handles.alive()
                || c.holds > 0
                || self.net.borrow().holding() > 0
            {
                None
            } else {
                Some(Duration::ZERO)
            }
        };
        let timeout = if waiters > 0 {
            Some(timeout.map_or(WAITER_SLICE, |t| t.min(WAITER_SLICE)))
        } else {
            timeout
        };
        // The wait ends at the time of the trim, if there is one.
        let trim_at = self.trim_time(host, mode);
        let timeout = trim_at.map_or(timeout, |at| {
            let left = Duration::from_millis(at.saturating_sub(self.core.borrow().now));
            Some(timeout.map_or(left, |t| t.min(left)))
        });
        let timeout = match self.probes.next_due() {
            Some(due) => {
                let left = Duration::from_millis(due.saturating_sub(self.core.borrow().now));
                Some(timeout.map_or(left, |t| t.min(left)))
            }
            None => timeout,
        };
        let waits = self.probes.begin_poll(timeout);
        // The kept list: a turn never polls, so nobody else needs it until it is back. An end of
        // the run drops it.
        let mut out = self.polled.take();
        let mut parked = false;
        let (ready, saw_io) = {
            let mut r = self.reactor.borrow_mut();
            let mut net = self.net.borrow_mut();
            let mut on_idle = || {
                host.on_idle();
                self.idle.begin();
                parked = true;
            };
            let ready = match timeout {
                Some(t) if !t.is_zero() => {
                    if self.clock.advance(0) {
                        // Virtual clock (TestClock): drain ready work first so `on_idle` does not
                        // fire when work is already queued, then always advance virtual time so
                        // sustained ready work cannot starve virtual timers.
                        let mut noop = || {};
                        let ready =
                            r.wait_with_idle(Some(Duration::ZERO), &mut *net, &mut out, &mut noop);
                        if !ready {
                            on_idle();
                        }
                        let _ = self
                            .clock
                            .advance(u64::try_from(t.as_millis()).unwrap_or(u64::MAX));
                        ready
                    } else {
                        r.wait_with_idle(Some(t), &mut *net, &mut out, &mut on_idle)
                    }
                }
                _ => r.wait_with_idle(timeout, &mut *net, &mut out, &mut on_idle),
            };
            (ready, r.saw_io())
        };
        if parked {
            self.idle.end();
        }
        self.probes
            .end_poll(waits, out.len() as u64 + u64::from(ready && out.is_empty()));
        let now = self.update_now();
        if saw_io {
            self.core.borrow_mut().io_seen = now;
        }
        // A termination wakes the wait (`Waker::wake`): stop before anything else runs.
        if host.terminated() {
            return Some(Stop::Terminated);
        }
        if let Turn::Exit(s) = host.polled() {
            return Some(Stop::Exit(s));
        }
        if ready || waiters > 0 || (trim_at.is_some_and(|at| now >= at) && !host.trim()) {
            self.core.borrow_mut().idle_from = None;
        }
        let stop = self.run_polled(host, out, parked);
        self.core.borrow_mut().handles.end_sweep();
        let stop = stop.or_else(|| self.run_fed(host, FED_ROUNDS));
        if stop.is_none() && waiters > 0 {
            return self.task(host, Task::Drain);
        }
        stop
    }

    /// The sockets of `node:net` that no event of the system wakes (`Net::take_fed`), at most `rounds` times.
    fn run_fed(&self, host: &mut dyn TurnHost, rounds: u32) -> Option<Stop> {
        for _ in 0..rounds {
            if !self.net.borrow().has_fed() {
                return None;
            }
            let ids = self.net.borrow_mut().take_fed();
            self.core.borrow_mut().idle_from = None;
            for id in ids {
                if let Some(s) = self.task(host, Task::Net(id)) {
                    return Some(s);
                }
            }
        }
        None
    }

    /// The tasks `out` of a POLL, then the handles with a signal (`handles.rs`).
    /// `waited`: this POLL has waited for them.
    fn run_polled(
        &self,
        host: &mut dyn TurnHost,
        mut out: Vec<Task>,
        waited: bool,
    ) -> Option<Stop> {
        let mut sweep = self.core.borrow_mut().handles.start_sweep(waited);
        if let Some(s) = &mut sweep {
            let net = self.net.borrow();
            #[cfg(windows)]
            for child in s.ended_children() {
                net.catch_up_child(child, &mut out);
            }
            s.look_again(|child| net.has_streams_of(child));
        }
        // The streams of the children that come behind the words of the ports.
        let mut streams = Vec::new();
        let mut i = 0;
        while i < out.len() {
            if matches!(out.get(i), Some(Task::Io { .. })) {
                let start = i;
                while matches!(out.get(i), Some(Task::Io { .. })) {
                    i += 1;
                }
                if start > 0 && host.terminated() {
                    return Some(Stop::Terminated);
                }
                if let Some(s) = host.run_io_batch(out.get(start..i).unwrap_or_default()) {
                    return Some(s);
                }
            } else {
                let Some(slot) = out.get_mut(i) else {
                    break;
                };
                let task = std::mem::replace(slot, Task::Drain);
                i += 1;
                if let Task::Completion { op, .. } = &task {
                    let mut c = self.core.borrow_mut();
                    c.live_ops.remove(op);
                    c.handles.completion(&mut sweep);
                }
                if let (Task::Net(id), Some(s)) = (&task, &mut sweep)
                    && let Some(child) = self.net.borrow().sock_child(*id)
                {
                    s.stream(child);
                    if s.has_words() {
                        streams.push(task);
                        continue;
                    }
                }
                if let Some(s) = self.task(host, task) {
                    return Some(s);
                }
            }
        }
        out.clear();
        self.polled.replace(out);
        self.run_handles(host, sweep?, streams)
    }

    /// The end of POLL: the marked handles of the pass `sweep`, and `streams` between the words and the ends.
    fn run_handles(
        &self,
        host: &mut dyn TurnHost,
        mut sweep: Sweep,
        mut streams: Vec<Task>,
    ) -> Option<Stop> {
        loop {
            let next = {
                let mut c = self.core.borrow_mut();
                let next = c.handles.next(&mut sweep);
                if next.is_some() {
                    c.idle_from = None;
                }
                next
            };
            if !matches!(next, Some((_, Source::First | Source::Async))) {
                for task in streams.drain(..) {
                    if let Some(s) = self.task(host, task) {
                        return Some(s);
                    }
                }
            }
            let (id, source) = next?;
            let task = match source {
                Source::End => Task::End(id),
                Source::Signal => Task::Signal(id),
                Source::First => Task::First(id),
                Source::Async => Task::Wake(id),
            };
            if let Some(s) = self.task(host, task) {
                return Some(s);
            }
        }
    }

    /// CLOSE: the handles that close (the order: `handles.rs`).
    fn run_closes(&self, host: &mut dyn TurnHost) -> Option<Stop> {
        let mut pass = {
            let mut c = self.core.borrow_mut();
            if !c.handles.closes() {
                return None;
            }
            c.handles.start_closes()
        };
        loop {
            let closed = {
                let mut c = self.core.borrow_mut();
                let closed = c.handles.next_close(&mut pass)?;
                c.idle_from = None;
                closed
            };
            let task = match closed {
                Closed::Handle(id) => Task::Close(id),
                Closed::Sock(id) => Task::NetClosed(id),
            };
            if let Some(s) = self.task(host, task) {
                return Some(s);
            }
        }
    }

    /// The time at which this POLL would trim ([`TurnHost::trim`]). None while something waits for the
    /// loop or soon will: an immediate, a timer due less than [`TRIM_ROOM_MS`] after it, or an op that
    /// another thread can end at any moment. And none if the host has nothing to give back. An
    /// `Atomics.waitAsync` waiter puts it off in another way: it sets `idle_from` back at each POLL. (A
    /// request can also wait for another request: the host looks at that in [`TurnHost::trim`].)
    fn trim_time(&self, host: &mut dyn TurnHost, mode: RunMode) -> Option<u64> {
        let at = {
            let mut c = self.core.borrow_mut();
            let now = c.now;
            let at = (*c.idle_from.get_or_insert(now) + IDLE_TRIM_MS).max(now);
            let free = c.live_immediates.is_empty() && c.live_ops.is_empty();
            let room = |due| due >= at + TRIM_ROOM_MS;
            (free && c.timers.next_due().is_none_or(room)).then_some(at)?
        };
        (mode == RunMode::Default && host.trim_due()).then_some(at)
    }

    /// CHECK: the immediates that were queued when the phase began, in order. One that a
    /// callback queues runs in the next iteration.
    ///
    /// After a throw that a listener took, node queues an empty immediate (here the host does it) and
    /// calls `processImmediate` again: it runs the rest of the phase, or if that was the last one, those
    /// that wait by then (at least the empty one). A drain that the last signal of POLL owes comes first: node has a
    /// callback with nothing in it before the phase.
    fn run_immediates(&self, host: &mut dyn TurnHost) -> Option<Stop> {
        if host.owes_drain()
            && let Some(s) = self.task(host, Task::Drain)
        {
            return Some(s);
        }
        self.core.borrow_mut().live_immediates.begin_phase();
        loop {
            let id = {
                let mut c = self.core.borrow_mut();
                let mut id = c.live_immediates.pop();
                if id.is_none() && host.owes_drain() {
                    c.live_immediates.begin_phase();
                    id = c.live_immediates.pop();
                }
                let id = id?;
                c.idle_from = None;
                id
            };
            if let Some(s) = self.task(host, Task::Immediate(id)) {
                return Some(s);
            }
        }
    }
}

/// The network (MVP item W4-2): TCP on the reactor. Turns and host functions call these, never a
/// byte handler (it gets a `ConnCx`; the loop is borrowed during POLL).
impl Loop {
    /// Listens on `opts.addr` with `handler` for its connections; gives the listener id. The
    /// first listen makes the IO runtime of the reactor. An error keeps nothing: if this call
    /// made the IO runtime, it drops it again (no socket, no IO runtime; test N6).
    pub(crate) fn listen(
        &self,
        opts: ListenOptions,
        handler: Box<dyn ByteHandler>,
    ) -> std::io::Result<u32> {
        let fresh = !self.reactor.borrow().io_started();
        let h = self.reactor.borrow_mut().io_handle()?;
        let id = self.net.borrow_mut().listen(&h, opts, handler);
        if id.is_err() && fresh {
            drop(h);
            self.reactor.borrow_mut().drop_io();
        }
        id
    }

    /// The local address of the listener or connection `id` (the port of a port-0 listen).
    pub(crate) fn local_addr(&self, id: u32) -> Option<std::net::SocketAddr> {
        self.net.borrow().local_addr(id)
    }

    /// Writes `bytes` to the connection `id`; false if it is not open.
    pub(crate) fn net_write(&self, id: u32, bytes: &[u8]) -> bool {
        self.net.borrow_mut().write(id, bytes)
    }

    /// Closes the listener `id` now, or the connection `id` after its out buffer is empty.
    pub(crate) fn net_close(&self, id: u32) -> bool {
        self.net.borrow_mut().close(id)
    }

    /// Ends a pause of the connection `id` (`ConnCx::pause`).
    pub(crate) fn net_resume(&self, id: u32) -> bool {
        self.net.borrow_mut().resume(id)
    }

    /// The connection `id` still has bytes to write (`Net::sending`).
    pub(crate) fn net_sending(&self, id: u32) -> bool {
        self.net.borrow().sending(id)
    }

    /// Watches the paused connection `id` for the end of its peer (`Net::watch`).
    pub(crate) fn net_watch(&self, id: u32) {
        self.net.borrow_mut().watch(id);
    }

    /// Ends a [`Loop::net_watch`]; the connection stays paused.
    pub(crate) fn net_unwatch(&self, id: u32) {
        self.net.borrow_mut().unwatch(id);
    }

    /// Closes every listener and connection now. The system still sends what they wrote.
    pub(crate) fn close_sockets(&self) {
        drop(self.net.take());
    }

    /// Ends the write side of the connection `id` after its out buffer; reads go on.
    pub(crate) fn net_finish(&self, id: u32) {
        self.net.borrow_mut().finish(id);
    }
    // ---- the sockets of node:net (`net/sock.rs`) ----

    /// A new socket of `node:net`: its id.
    pub(crate) fn sock_new(&self, kind: SockKind) -> u32 {
        self.net.borrow_mut().sock_new(kind)
    }

    /// A new connection with a child (`net/child.rs`).
    pub(crate) fn child_ends(&self, channel: bool) -> std::io::Result<(Near, std::fs::File)> {
        // (Windows: our end is a source of the reactor from its start)
        #[cfg(windows)]
        self.reactor.borrow_mut().io_handle()?;
        crate::net::child::ends(channel)
    }

    /// Something of the table of the sockets that needs no runtime of the reactor.
    pub(crate) fn socks<R>(&self, f: impl FnOnce(&mut Net) -> R) -> R {
        f(&mut self.net.borrow_mut())
    }

    /// As [`Loop::socks`], with the runtime of the reactor. The first call makes it.
    pub(crate) fn socks_at<R>(
        &self,
        f: impl FnOnce(&mut Net, &Rt) -> std::io::Result<R>,
    ) -> std::io::Result<R> {
        let rt = self.reactor.borrow_mut().io_handle()?;
        f(&mut self.net.borrow_mut(), &rt)
    }

    /// Writes `parts` to the socket `id`.
    pub(crate) fn sock_write(&self, id: u32, parts: &[std::io::IoSlice<'_>]) -> Wrote {
        self.sock_write_with(id, |net, rt| net.sock_write(id, parts, rt))
    }

    /// A write to the socket `id`: `f` gets the runtime of the reactor if the socket is not at the reactor yet.
    pub(crate) fn sock_write_with(
        &self,
        id: u32,
        f: impl FnOnce(&mut Net, Option<&Rt>) -> Wrote,
    ) -> Wrote {
        let mut net = self.net.borrow_mut();
        if !net.sock_made(id) {
            return f(&mut net, None);
        }
        match self.reactor.borrow_mut().io_handle() {
            Ok(rt) => f(&mut net, Some(&rt)),
            Err(e) => Wrote::Failed(e),
        }
    }

    /// The socket `id` reads from now on.
    pub(crate) fn sock_read_start(&self, id: u32, direct: bool) -> std::io::Result<()> {
        let mut net = self.net.borrow_mut();
        if !net.sock_made(id) {
            return net.sock_read_start(id, direct, None);
        }
        let rt = self.reactor.borrow_mut().io_handle()?;
        net.sock_read_start(id, direct, Some(&rt))
    }

    /// The next event of the socket `id` in the turn of POLL with the share `pass`.
    pub(crate) fn sock_next(&self, id: u32, pass: &mut Pass) -> Option<SockEvent> {
        let mut net = self.net.borrow_mut();
        if !net.sock_needs_runtime(id) {
            return net.sock_next(id, pass);
        }
        let rt = self.reactor.borrow_mut().io_handle().ok()?;
        let _in = rt.enter();
        net.sock_next(id, pass)
    }

    /// Closes the socket `id`: its descriptor now, its [`Task::NetClosed`] in the next CLOSE phase.
    pub(crate) fn sock_close(&self, id: u32) {
        self.net.borrow_mut().sock_close(id);
        self.core.borrow_mut().handles.close_sock(id);
    }

    // ---- the sockets of node:dgram (`net/udp.rs`) ----

    /// Sends one datagram from the socket `id` ([`Net::udp_send`]). False: it waits.
    pub(crate) fn udp_send(
        &self,
        id: u32,
        parts: &[std::io::IoSlice<'_>],
        to: Option<&std::net::SocketAddr>,
    ) -> std::io::Result<bool> {
        let sent = self.net.borrow_mut().udp_send(id, parts, to)?;
        if !sent {
            self.socks_at(|net, rt| net.udp_wait(id, rt))?;
        }
        Ok(sent)
    }

    /// Closes the socket `id`: its descriptor now, its [`Task::NetClosed`] in the next CLOSE phase.
    pub(crate) fn udp_close(&self, id: u32) {
        self.net.borrow_mut().udp_close(id);
        self.core.borrow_mut().handles.close_sock(id);
    }
}

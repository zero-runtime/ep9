//! Worker threads: `new Worker(..)` of `node:worker_threads` (`worker/class.rs`, a port of node's). One
//! worker is one OS thread with a [`Runtime`] of its own: an isolate, a loop and a loader.
//!
//! ```text
//!  the thread of the parent                                the thread "ep9-worker-<id>"
//!  open_worker() a loop handle H, the thread id, a Link
//!  start_worker(H, ..) clones { publicPort, workerData,
//!           environmentData } into a Message ────────────► Runtime::new_worker (the isolate is made here)
//!                                                          Link::publish(TerminateHandle, Waker)
//!  POLL: Task::Wake(H) ─► deliver() ─► worker/class.rs ◄─  Event::Online, then turn 0 and the loop
//!        Online ─► 'online'   Error ─► 'error'        ◄──  Event::Error: an uncaught error, a clone
//!                                                          its own workers end, the runtime drops
//!        Exit ─► join the thread; 'exit'              ◄──  Event::Exit(code), the last one
//!  stop_worker(H) Link::stop: a mark, TerminateHandle::terminate, Waker::wake
//!  both ways     Event::Text / Down::Input, Event::More / Down::More: the standard streams (`worker/stdio.rs`)
//!  Down          the Inbox of a runtime and its control handle, with no reference: questions of the parent,
//!                messages of `postMessageToThread` (`worker/threads.rs`)
//! ```
//!
//! What crosses the threads: the queues of the ports (`crate::port`), one [`Link`] per worker (Rust data,
//! no JS value: H22, H40 rule 3), and the `TerminateHandle` and the `Waker` in it. The start record is a
//! [`Message`]; the worker reads it at its first load of `node:worker_threads` ([`take_self`]), so a worker
//! that never asks runs no JS for it.
//!
//! The end of a runtime stops and joins its workers ([`stop_all`]), before the process exits: also those
//! with `unref()`, also from a worker with workers of its own.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod class;
pub(crate) mod exec_argv;
pub(crate) mod stdio;
pub(crate) mod threads;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ep9_vm::{
    Args, Cx, ErrorKind, InterruptHandle, Isolate, JsObject, JsResult, Local, TerminateHandle,
};

use super::async_hooks::scope::{self, Held};
use super::process::{self, SharedEnv, Sharing};
use super::stdio::Outs;
use super::worker_threads as ports;
use super::{SharedNumbers, TestOptions, get, shared};
use crate::clone::{self, Wire};
use crate::keep;
use crate::loop_::{Idle, Signal, Source, Waker};
use crate::module;
use crate::options::{Entry, EntryKind, RuntimeOptions};
use crate::port::{GroupNames, Message};
use crate::runtime::Runtime;
use crate::state::{self, Cwd, Folder, Shared};
use threads::{Inbox, Threads};

pub(super) use class::{
    assign_environment_data, data_of, exports_of, get_environment_data_on, make,
    make_resource_limits, set_environment_data_on,
};

/// The `K.mods` key of the record of `worker/class.rs`. Not a module id.
pub(super) const RECORD: &str = "ep9:worker";
/// The `K.mods` key of the record of `errors/serdes.rs`. Not a module id.
pub(super) const ERRORS: &str = "ep9:error_serdes";

/// The file name of the text of a worker with `eval: true` (node's name).
pub(crate) const EVAL_NAME: &str = "[worker eval]";

/// How long the end of a runtime waits for its workers. A termination reaches JS code (also a loop of
/// calls of builtins: `ep9_vm` looks for it at the end of each one), `Atomics.wait`, a RegExp and the wait
/// of a loop in a few ms. Two kinds of work can take longer: one call of the system that does not return,
/// and one long step of the engine with no look inside, for example `<` on two strings of 16 MB, a long rope
/// as a key, `toUpperCase` of 8 MB, `eval` of a large text or a spread of a large object.
const END_LIMIT: Duration = Duration::from_secs(2);

/// The smallest and the largest stack of a worker thread in MiB (`resourceLimits.stackSizeMb`). The
/// frames of a build without optimization are several times larger.
const STACK_MIB: (usize, usize) = (if cfg!(debug_assertions) { 16 } else { 2 }, 4096);

// ---- the limit of the heap -----------------------------------------------------------------------------

thread_local! {
    /// The worker of this thread, for [`near_limit`]: its terminate handle, and whether the heap was full.
    static LIMITED: RefCell<Option<TerminateHandle>> = const { RefCell::new(None) };
    static FULL: Cell<bool> = const { Cell::new(false) };
}

/// The room that a worker gets at its limit, so that it can come to the place where it stops.
const LAST_ROOM: usize = 32 << 20;

/// The room that a worker gets with a snapshot of `--heapsnapshot-near-heap-limit`.
const SNAPSHOT_ROOM: usize = 1 << 20;

/// `HeapConfig::near_limit` of a worker with `resourceLimits`: the worker ends with ERR_WORKER_OUT_OF_MEMORY.
fn near_limit(committed: usize, limit: usize) -> usize {
    if !FULL.get() && super::v8::near_limit(committed) {
        // (node gives the heap more room for each snapshot, and takes it back)
        return limit.saturating_add(SNAPSHOT_ROOM);
    }
    LIMITED.with_borrow(|t| match t {
        Some(terminate) if !FULL.replace(true) => {
            terminate.terminate_promptly();
            limit.saturating_add(LAST_ROOM)
        }
        _ => limit,
    })
}

/// The smallest heap of a worker in MB.
const SMALL_HEAP: f64 = 12.0;

/// The bytes that `resourceLimits` gives to the heap: `maxOldGenerationSizeMb`, node's "maximum size of the main heap".
/// This heap keeps young and old objects in one place, so `maxYoungGenerationSizeMb` has no part of its own.
fn heap_limit([_, old, ..]: [f64; 4]) -> Option<usize> {
    (old > 0.0).then(|| (old.max(SMALL_HEAP) * f64::from(1 << 20)) as usize)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic on another thread leaves each of these values whole.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---- the link --------------------------------------------------------------------------------------

/// What a worker tells its parent.
enum Event {
    /// The runtime is made; the entry runs now.
    Online,
    /// An uncaught error: the value of `serializeError` (`errors/serdes.rs`).
    Error(Wire),
    /// An uncaught error that nobody could write.
    Unserializable,
    /// Chunks that the worker wrote to stdout (1) or stderr (2); `None` is the end of the stream.
    Text {
        fd: u8,
        chunks: Vec<Option<Vec<u8>>>,
    },
    /// `process.stdin` of the worker wants more.
    More,
    /// The answer to a question ([`threads::Question`]) by its number.
    Answer(u32, Vec<f64>),
    /// The thread ends; `failed` says why.
    Exit { code: i32, failed: Option<Failed> },
}

impl Event {
    /// Its mark is a [`Source::First`], and there is one for each ([`take`]).
    fn is_end(&self) -> bool {
        matches!(
            self,
            Event::Error(_) | Event::Unserializable | Event::Exit { .. }
        )
    }
}

/// Why a worker ended with an error that its program did not throw.
pub(crate) enum Failed {
    /// It could not make its runtime.
    Init(String),
    /// Its heap reached the limit of `resourceLimits`.
    Memory,
}

/// The one object that a worker and its parent share.
struct Link {
    state: Mutex<LinkState>,
    /// The end of the worker: [`LinkState::ended`].
    end: Condvar,
    /// The parent has asked the worker to end. It stays.
    stop: AtomicBool,
    /// The start of the worker and the idle time of its loop ([`crate::loop_::Loop::idle`]).
    times: Mutex<Option<(Instant, Arc<Idle>)>>,
    /// What the parent and other threads send to the worker.
    inbox: Arc<Inbox>,
}

struct LinkState {
    events: VecDeque<Event>,
    /// The loop handle of the parent.
    signal: Signal,
    /// While the worker has an isolate.
    stopper: Option<(TerminateHandle, Waker, InterruptHandle)>,
    /// The writer of stdin (0, in the parent), stdout (1) or stderr (2) waits for a [`Event::More`] or a
    /// [`threads::Down::More`].
    wants: [bool; 3],
    /// The time of [`Event::Exit`].
    ended: Option<Instant>,
}

impl Link {
    fn new(signal: Signal) -> Link {
        Link {
            state: Mutex::new(LinkState {
                events: Default::default(),
                signal,
                stopper: None,
                wants: [false; 3],
                ended: None,
            }),
            end: Condvar::new(),
            stop: AtomicBool::new(false),
            times: Mutex::new(None),
            inbox: Arc::default(),
        }
    }

    fn push(&self, event: Event) {
        let mut st = lock(&self.state);
        // (one mark for each event: [`take`])
        let source = match event.is_end() {
            false => Source::Async,
            true => Source::First,
        };
        if let Event::Exit { .. } = event {
            st.ended = Some(Instant::now());
            self.end.notify_all();
        }
        st.events.push_back(event);
        st.signal.send_from(source);
    }

    /// The worker wrote `chunk` to stdout (1) or stderr (2); `None`: the end. `wants`: its stream waits for
    /// [`threads::Down::More`]. Chunks that wait for the same turn of the parent go together.
    fn text(&self, fd: u8, chunk: Option<Vec<u8>>, wants: bool) {
        let mut st = lock(&self.state);
        if wants && let Some(w) = st.wants.get_mut(usize::from(fd)) {
            *w = true;
        }
        match st.events.back_mut() {
            Some(Event::Text { fd: of, chunks }) if *of == fd => chunks.push(chunk),
            _ => {
                let chunks: Vec<Option<Vec<u8>>> = vec![chunk];
                st.events.push_back(Event::Text { fd, chunks });
            }
        }
        st.signal.send();
    }

    /// The reader of stream `fd` wants more; true if its writer waits for that.
    fn more(&self, fd: usize) -> bool {
        let mut st = lock(&self.state);
        st.wants.get_mut(fd).is_some_and(std::mem::take)
    }

    /// The parent asks the worker to end: at once if it has an isolate, else before its entry runs.
    fn stop(&self) {
        let st = lock(&self.state);
        self.stop.store(true, Ordering::Release);
        if let Some((terminate, waker, _)) = &st.stopper {
            terminate.terminate_promptly();
            waker.wake();
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// The worker has an isolate now. False: the parent has asked it to end already.
    fn publish(&self, iso: &Isolate, waker: Waker) -> bool {
        let mut st = lock(&self.state);
        if self.stopped() {
            return false;
        }
        st.stopper = Some((iso.terminate_handle(), waker, iso.interrupt_handle()));
        true
    }

    /// The isolate of the worker goes away.
    fn unpublish(&self) {
        lock(&self.state).stopper = None;
    }

    /// Waits for the end of the worker, not longer than `until`. False: it still runs.
    fn wait(&self, until: Instant) -> bool {
        let mut st = lock(&self.state);
        while st.ended.is_none() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            (st, _) = self
                .end
                .wait_timeout(st, left)
                .unwrap_or_else(PoisonError::into_inner);
        }
        true
    }
}

// ---- the state of a runtime --------------------------------------------------------------------------

/// The part of a runtime that knows of threads (`Shared::workers`).
pub(crate) struct State {
    /// The settings that a worker gets from this runtime.
    seed: RuntimeOptions,
    /// The threads of the program.
    threads: Arc<Threads>,
    /// This runtime is a worker.
    me: Option<Me>,
    /// When this runtime started.
    born: Instant,
    /// What other threads send to this runtime.
    inbox: Arc<Inbox>,
    /// The loop handle of `inbox`. It has a reference while a write of a worker to its standard streams waits.
    control: Cell<Option<u32>>,
    /// `SHARE_ENV`.
    pub(super) sharing: Sharing,
    /// How many of its streams wait.
    waits: Cell<u32>,
    /// The workers of this runtime that have not ended, by their loop handles.
    children: RefCell<BTreeMap<u32, Child>>,
}

struct Child {
    link: Arc<Link>,
    id: u32,
    thread: Option<JoinHandle<()>>,
    /// The 'exit' event has run; the handle closes.
    gone: bool,
    /// `ref()` and `unref()`.
    refed: bool,
    /// How many of its streams hold the loop.
    waits: u32,
}

/// The name and the value of a variable of the environment.
type Pair = (String, String);

/// What a worker knows of itself.
pub(crate) struct Me {
    link: Arc<Link>,
    id: u32,
    name: String,
    /// The entry file as the parent named it (`process.argv[1]`).
    file: Option<PathBuf>,
    /// The start of the program: the zero of `process.hrtime()`, `process.uptime()` and
    /// `performance.now()` in all its threads.
    start: Instant,
    /// The numbers of the open files of the program.
    files: SharedNumbers,
    /// The writes to stdout and stderr of the program.
    outs: Outs,
    /// The current directory of the program.
    cwd: Arc<Folder>,
    /// `resourceLimits`, in the order of `worker/class.rs`.
    limits: [f64; 4],
    env: Vec<Pair>,
    exec_argv: Vec<String>,
    /// `{ publicPort, workerData, environmentData }`, until `self()` reads it.
    data: RefCell<Option<Message>>,
    names: GroupNames,
    threads: Arc<Threads>,
    /// The parent has a stream for `process.stdin`.
    has_stdin: bool,
    /// The environment that it has with its parent.
    shared_env: Option<Arc<SharedEnv>>,
    /// The files that it leaves open close with it.
    track_fds: bool,
}

impl State {
    pub(crate) fn new(opts: &RuntimeOptions, me: Option<Me>) -> State {
        State {
            seed: RuntimeOptions {
                entry: Entry::Eval {
                    code: String::new(),
                    kind: EntryKind::Script,
                },
                argv: Default::default(),
                cwd: None,
                port: None,
                // (a worker runs its own file, never the files of `--test`)
                tests: TestOptions {
                    test: false,
                    ..opts.tests.clone()
                },
                units: None,
                load_stats: false,
                facts_out: None,
                stdio: opts.stdio.clone(),
                heap: opts.heap.clone(),
                // (a worker opens no debugger of its own)
                inspect: None,
                node: Arc::clone(&opts.node),
                ..*opts
            },
            threads: me
                .as_ref()
                .map_or_else(Arc::default, |m| Arc::clone(&m.threads)),
            inbox: me
                .as_ref()
                .map_or_else(Arc::default, |m| Arc::clone(&m.link.inbox)),
            control: Cell::default(),
            sharing: Sharing::new(me.as_ref().and_then(|m| m.shared_env.clone())),
            waits: Cell::default(),
            born: Instant::now(),
            me,
            children: RefCell::default(),
        }
    }

    /// The id of this thread; 0 for the main thread.
    pub(crate) fn thread_id(&self) -> u32 {
        self.me.as_ref().map_or(0, |me| me.id)
    }

    /// The threads of the program.
    pub(crate) fn threads(&self) -> Arc<Threads> {
        Arc::clone(&self.threads)
    }

    /// This runtime is a worker.
    pub(crate) fn is_worker(&self) -> bool {
        self.me.is_some()
    }

    /// The program has made a worker, on any thread.
    pub(crate) fn any(&self) -> bool {
        self.threads.any()
    }

    /// This runtime is a worker that ends with no `terminate()` of its parent.
    pub(crate) fn ends_itself(&self) -> bool {
        self.me.as_ref().is_some_and(|m| !m.link.stopped())
    }

    /// The groups of BroadcastChannel that this runtime shares with its parent.
    pub(crate) fn names(&self) -> GroupNames {
        self.me
            .as_ref()
            .map(|m| m.names.clone())
            .unwrap_or_default()
    }

    /// The start of the program (`ProcInfo::start`).
    pub(crate) fn start(&self) -> Instant {
        self.me.as_ref().map_or(self.born, |m| m.start)
    }

    /// The time of that start, in ms since 1970; the first thread that asks makes it.
    pub(crate) fn time_origin(&self, make: impl FnOnce() -> f64) -> f64 {
        self.threads.time_origin(make)
    }

    /// The numbers of the open files of the program.
    pub(crate) fn files(&self) -> SharedNumbers {
        self.me
            .as_ref()
            .map(|m| m.files.clone())
            .unwrap_or_default()
    }

    /// The writes to stdout and stderr of the program.
    pub(crate) fn outs(&self) -> Option<Outs> {
        self.me.as_ref().map(|m| m.outs.clone())
    }

    /// `process.cwd()`: a worker has that of the program, also after a `process.chdir` of the main thread.
    pub(crate) fn cwd(&self, base: &Path) -> Cwd {
        match &self.me {
            Some(m) => Cwd::of(Arc::clone(&m.cwd)),
            None => Cwd::new(base.to_path_buf()),
        }
    }

    /// `process.argv[1]` of a worker with an entry file.
    pub(crate) fn file(&self) -> Option<&Path> {
        self.me.as_ref()?.file.as_deref()
    }

    /// `process.env` of a worker.
    pub(super) fn env(&self) -> Option<&[Pair]> {
        self.me.as_ref().map(|m| m.env.as_slice())
    }

    /// `process.execArgv` of a worker (empty on the main thread).
    pub(super) fn exec_argv(&self) -> &[String] {
        self.me.as_ref().map_or(&[], |m| m.exec_argv.as_slice())
    }

    /// The loop handle `id` is a worker of this runtime.
    pub(crate) fn has(&self, id: u32) -> bool {
        self.children.borrow().contains_key(&id)
    }

    /// The exit code of a worker whose run ended with `status` (node: any i32, not its low 8 bits). A
    /// `terminate()` of the parent gives 1, also when the worker was about to end by itself.
    fn code(&self, exit: &crate::state::ExitState, status: u8) -> i32 {
        if let Some(code) = exit.stop.get() {
            return code;
        }
        if self.me.as_ref().is_some_and(|m| m.link.stopped()) {
            return 1;
        }
        exit.exit_code.get().unwrap_or(i32::from(status))
    }
}

/// The control handle of the runtime, for what other threads send ([`Inbox`]).
fn open_control(rt: &Shared) {
    if rt.workers.control.get().is_none()
        && let Some((id, signal)) = rt.lp.open_handle()
    {
        rt.lp.set_handle_ref(id, false);
        rt.workers.control.set(Some(id));
        rt.workers.inbox.open(signal);
    }
}

/// Asks every worker of the runtime to end, and does not wait.
pub(crate) fn ask_all(rt: &Shared) {
    for c in rt.workers.children.borrow().values() {
        c.link.stop();
    }
}

/// Stops every worker of the runtime and waits for their ends. False: one still runs after
/// [`END_LIMIT`] (a call into the system that does not return).
pub(crate) fn stop_all(rt: &Shared) -> bool {
    if rt.workers.children.borrow().is_empty() {
        return true;
    }
    ask_all(rt);
    let children = rt.workers.children.take();
    let until = Instant::now() + END_LIMIT;
    let mut all = true;
    let mut links: Vec<Arc<Link>> = Vec::with_capacity(children.len());
    for c in children.into_values() {
        if let Some(thread) = c.thread {
            if c.link.wait(until) {
                let _ = thread.join();
            } else {
                all = false;
            }
        }
        links.push(c.link);
    }
    if all || !cfg!(windows) {
        for link in &links {
            // (node drops what the loop of the parent did not see)
            stdio::last_texts(rt, link);
        }
    }
    all
}

// ---- the thread ----------------------------------------------------------------------------------------

/// A panic in a build that unwinds: the parent hears of the end, and does not wait for ever. (In a
/// release build a panic ends the process.)
struct Panics(Arc<Link>);

impl Drop for Panics {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.push(Event::Exit {
                code: 1,
                failed: Some(Failed::Init(
                    "the runtime panicked (this is an ep9 bug)".into(),
                )),
            });
        }
    }
}

/// The life of the thread of a worker.
fn run(opts: RuntimeOptions, me: Me) {
    let link = Arc::clone(&me.link);
    let _panics = Panics(Arc::clone(&link));
    let (code, failed) = life(opts, me);
    link.push(Event::Exit { code, failed });
}

fn life(mut opts: RuntimeOptions, me: Me) -> (i32, Option<Failed>) {
    opts.addons = crate::node::addon::enabled(opts.addons);
    let link = Arc::clone(&me.link);
    if let Entry::File(path) = &mut opts.entry {
        *path = entry_file(path, opts.addons);
    }
    let mut rt = match Runtime::new_worker(opts, me) {
        Ok(rt) => rt,
        Err(e) => return (1, Some(Failed::Init(e.to_string()))),
    };
    *lock(&link.times) = Some((Instant::now(), rt.shared().lp.idle()));
    open_control(rt.shared());
    let waker = rt.waker();
    FULL.set(false);
    LIMITED.set(Some(rt.isolate().terminate_handle()));
    let snapshots = rt.shared().node.whole("--heapsnapshot-near-heap-limit");
    super::v8::set_near_limit(snapshots.and_then(|n| n.try_into().ok()).unwrap_or(0));
    if !link.publish(rt.isolate(), waker) {
        // (node: a worker that had no isolate yet ends with 0)
        return (0, None);
    }
    link.push(Event::Online);
    // (node: the message that brings the entry runs it)
    rt.shared().lp.start_in_poll();
    let status = rt.run_main();
    link.unpublish();
    let code = rt.shared().workers.code(&rt.shared().exit, status);
    let _ = rt.isolate().with_cx(|cx| {
        threads::last_answers(cx, &link);
        Ok(())
    });
    rt.shared().workers.threads.leave(rt.shared());
    if rt
        .shared()
        .workers
        .me
        .as_ref()
        .is_some_and(|m| !m.track_fds)
    {
        rt.shared().files.leave_open();
    }
    // The memory of the isolate goes back, and its ports end, before the parent hears of the end.
    drop(rt);
    LIMITED.take();
    match FULL.get() {
        true => (1, Some(Failed::Memory)),
        false => (code, None),
    }
}

/// The file that `require` finds for the entry `path` (node: `Module._load`): the path, with an
/// extension, or the `main` or the index file of a folder. No file: `path` itself.
fn entry_file(path: &Path, addons: bool) -> PathBuf {
    if !path.is_file()
        && let Some(text) = path.to_str()
        && let Some(found) = module::required_file(text, addons)
    {
        return found;
    }
    path.to_path_buf()
}

// ---- the errors of a worker ------------------------------------------------------------------------------

/// The uncaught error `e` of this runtime goes to the parent, if this runtime is a worker (else nothing
/// happens: the runtime reports it). node's `workerOnGlobalUncaughtException` after the 'exit' event.
pub(crate) fn uncaught<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, e: Local<'s>) -> JsResult<()> {
    let Some(rt) = state::current() else {
        return Ok(());
    };
    let Some(me) = rt.workers.me.as_ref().filter(|_| !rt.exit.no_handler.get()) else {
        return Ok(());
    };
    // (before the parent hears of the error: a `terminate()` in its listener drops what still waits in JS)
    if let Err(t) = super::stdio::hand_over(cx, k) {
        cx.catch_exception(t)?;
    }
    let event = match serialized(cx, k, e) {
        Ok(wire) => Event::Error(wire),
        Err(t) => {
            // (a termination goes on)
            cx.catch_exception(t)?;
            Event::Unserializable
        }
    };
    me.link.push(event);
    Ok(())
}

/// The result `r` of the text or the CommonJS file that a worker starts with. In node it runs in a
/// listener of a message, and the error of such a listener is thrown by a tick: the ticks that wait go
/// first.
pub(crate) fn entry_ran<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    r: JsResult<()>,
) -> JsResult<()> {
    let Err(t) = r else { return Ok(()) };
    let rt = match state::current() {
        Some(rt) if rt.workers.is_worker() => rt,
        _ => return Err(t),
    };
    // (a termination goes on)
    let e = cx.catch_exception(t)?;
    let throw = cx.new_builtin_closure(host_throw, "", 0, e);
    let entry = cx.new_array();
    cx.create_data_property_index_or_throw(entry, 0, throw)?;
    keep::push_tick(cx, k, entry, &rt.ticks_maybe)
}

/// Throws its closure data.
pub(super) fn host_throw<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let e = cx.closure_data(args.callee());
    Err(cx.throw(e))
}

/// An `uncaughtException` listener of a worker threw: its error is the one that the parent gets, and the
/// code is 1 (node; the main thread ends with 7).
pub(crate) fn listener_threw(rt: &Shared) {
    if rt.workers.is_worker() && !rt.exit.exit_emitted.replace(true) {
        rt.exit.exit_code.set(Some(1));
    }
}

fn serialized<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, e: Local<'s>) -> JsResult<Wire> {
    let record = get(cx, k, ERRORS)?;
    let f = cx.get_v(record, "serializeError")?;
    let v = cx.call(f, Local::undefined(), &[e])?;
    Ok(clone::serialize(cx, k, v, None, None)?.wire)
}

/// The entry of the worker `iso` did not start: an error of `kind` goes to the parent. `at` is the place
/// in its stack.
pub(crate) fn no_entry(iso: &mut Isolate, kind: ErrorKind, message: &str, at: Option<&str>) {
    // (an error in here leaves the parent with the exit code alone)
    let _ = iso.with_cx(|cx| {
        let k = keep::of_global(cx)?;
        let t = cx.throw_error(kind, message);
        let e = cx.catch_exception(t)?;
        if let (Some(o), Some(at)) = (e.as_object(), at) {
            let name = cx.get(o, "name")?;
            let name = cx.to_rust_string(name)?;
            let stack = cx.new_string(&format!("{at}\n\n{name}: {message}"))?;
            cx.set_stack_value(o, stack.into());
        }
        uncaught(cx, k, e)
    });
}

/// [`no_entry`] for an entry file that is not there (node's CommonJS loader looks for it).
pub(crate) fn no_file(iso: &mut Isolate, path: &str) {
    let _ = iso.with_cx(|cx| {
        let k = keep::of_global(cx)?;
        let t = cx.throw_error(ErrorKind::Error, &format!("Cannot find module '{path}'"));
        let e = cx.catch_exception(t)?;
        if let Some(o) = e.as_object() {
            let code = cx.new_string("MODULE_NOT_FOUND")?;
            cx.create_data_property_or_throw(o, "code", code)?;
            let list = cx.new_array();
            cx.create_data_property_or_throw(o, "requireStack", list)?;
        }
        uncaught(cx, k, e)
    });
}

// ---- the parent: events ------------------------------------------------------------------------------------

/// What the parent does for one signal of a worker, in a turn of its own.
pub(crate) enum Work {
    /// One event.
    One(News),
    /// The end, with the events that nobody saw (node runs `kOnExit` in one callback, and it gives the
    /// messages that wait first).
    End {
        news: Vec<News>,
        code: i32,
        failed: Option<Failed>,
    },
}

/// An event that `worker/class.rs` gets.
pub(crate) struct News(Event);

/// The next event of the worker with the handle `id`: of those before its end, and if `end`, one of the end for one
/// mark of it. A loop that was busy until long after the end ([`crate::loop_::Loop::was_busy`]) gets all that is left
/// at once. After its end the thread is joined.
pub(crate) fn take(rt: &Shared, id: u32, end: bool) -> Option<Work> {
    let mut children = rt.workers.children.borrow_mut();
    let child = children.get_mut(&id).filter(|c| !c.gone)?;
    let mut events = {
        let mut st = lock(&child.link.state);
        let n = match st.ended {
            // (on Windows a loop that was busy comes to the first mark of the worker before the one of its end)
            Some(at) if rt.lp.was_busy(at) => st.events.len(),
            _ => usize::from(end || !st.events.front()?.is_end()).min(st.events.len()),
        };
        st.events.drain(..n).collect::<Vec<Event>>()
    };
    match events.pop()? {
        Event::Exit { code, failed } => {
            child.gone = true;
            if let Some(thread) = child.thread.take() {
                let _ = thread.join();
            }
            let news = events.into_iter().map(News).collect::<Vec<News>>();
            Some(Work::End { news, code, failed })
        }
        one => Some(Work::One(News(one))),
    }
}

impl Work {
    /// It used the mark of an end.
    pub(crate) fn is_end(&self) -> bool {
        match self {
            Work::One(news) => news.0.is_end(),
            Work::End { .. } => true,
        }
    }
}

/// How many events of the worker `id` wait.
pub(crate) fn waiting(rt: &Shared, id: u32) -> usize {
    let children = rt.workers.children.borrow();
    children
        .get(&id)
        .map_or(0, |c| lock(&c.link.state).events.len())
}

/// The events of the worker `id` that are left get another turn of the loop. (The end has its own mark. A mark for
/// nothing would come back here, so a loop that waits for a worker would run on and on.)
pub(crate) fn later(rt: &Shared, id: u32) {
    if let Some(c) = rt.workers.children.borrow().get(&id) {
        let st = lock(&c.link.state);
        if st.events.front().is_some_and(|e| !e.is_end()) {
            st.signal.send();
        }
    }
}

/// The handle `id` closed.
pub(crate) fn closed(rt: &Shared, id: u32) {
    rt.workers.children.borrow_mut().remove(&id);
}

/// The name and the data of an event for `worker/class.rs`.
pub(super) fn told<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    news: &News,
) -> JsResult<(Local<'s>, Local<'s>)> {
    let (name, data) = match &news.0 {
        Event::Online => ("online", Local::undefined()),
        Event::Error(wire) => ("error", clone::read(cx, k, wire, None, None)?),
        Event::Text { fd, chunks } => ("stdio", stdio::list_of(cx, k, *fd, chunks)?),
        Event::More => ("more", Local::undefined()),
        Event::Answer(number, list) => {
            let list = numbers(cx, list)?;
            let parts = [Local::number(f64::from(*number)), list];
            ("answer", cx.new_record(&parts).into())
        }
        Event::Unserializable | Event::Exit { .. } => ("unserializable", Local::undefined()),
    };
    Ok((cx.new_string(name)?.into(), data))
}

/// The callback of one [`Work`] of the handle `id`.
pub(crate) fn deliver<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    work: &Work,
) -> JsResult<()> {
    scope::run_held(cx, Held::Handle(id), |cx| match work {
        Work::One(news) => class::deliver_event(cx, k, id, news),
        Work::End { news, code, failed } => {
            shared(cx)?.lp.close_handle(id);
            scope::let_go(cx, Held::Handle(id));
            class::deliver_exit(cx, k, id, *code, news, failed.as_ref())
        }
    })
}

// ---- the Rust helpers of worker/class.rs and worker_threads.rs -------------------------------------

pub(super) enum StartKind {
    Classic,
    DataUrl,
    File,
}

pub(super) struct StartConfig {
    pub(super) kind: StartKind,
    pub(super) entry: String,
    pub(super) name: String,
    pub(super) argv: Vec<String>,
    pub(super) exec_argv: Vec<String>,
    /// `execArgv` is an option of the program, not that of its parent.
    pub(super) has_exec_argv: bool,
    /// `env` is an explicit object of the program (not inherited / `SHARE_ENV`).
    pub(super) has_env: bool,
    pub(super) env: Vec<Pair>,
    /// `env: SHARE_ENV`: one environment for the parent and the worker.
    pub(super) share_env: bool,
    /// `trackUnmanagedFds`: the files that the worker leaves open close with it.
    pub(super) track_fds: bool,
    pub(super) limits: [f64; 4],
    pub(super) has_stdin: bool,
}

pub(super) struct SelfInfo<'s> {
    pub(super) thread_id: u32,
    pub(super) thread_name: String,
    pub(super) limits: [f64; 4],
    pub(super) public_port: Local<'s>,
    pub(super) worker_data: Local<'s>,
    pub(super) environment_data: Local<'s>,
}

fn with_child<R>(
    cx: &mut Cx<'_>,
    id: Option<u32>,
    f: impl FnOnce(u32, &mut Child) -> R,
) -> JsResult<Option<R>> {
    let Some(id) = id else {
        return Ok(None);
    };
    let rt = shared(cx)?;
    let mut children = rt.workers.children.borrow_mut();
    Ok(children.get_mut(&id).map(|c| f(id, c)))
}

/// Opens a worker loop handle: `(handle, thread_id, default_stack_mib)`. The handle has no reference
/// before [`start_worker`]: a constructor that throws leaves nothing that keeps the loop alive.
pub(super) fn open_worker(cx: &mut Cx<'_>) -> JsResult<(u32, u32, f64)> {
    let rt = shared(cx)?;
    let Some((handle, signal)) = rt.lp.open_handle() else {
        return Err(cx.throw_range_error("ep9_rt: no number is left for a new Worker"));
    };
    let id = rt.workers.threads.next_id();
    if id == 1 {
        ep9_os::return_big_blocks();
    }
    open_control(&rt);
    let child = Child {
        link: Arc::new(Link::new(signal)),
        id,
        thread: None,
        gone: false,
        refed: false,
        waits: 0,
    };
    rt.workers.children.borrow_mut().insert(handle, child);
    rt.lp.set_handle_ref(handle, false);
    let stack = rt.workers.seed.stack_mib as f64;
    Ok((handle, id, stack))
}

/// A JS array of `list`.
pub(super) fn numbers<'s>(cx: &mut Cx<'s>, list: &[f64]) -> JsResult<Local<'s>> {
    let out = cx.new_array();
    for (i, v) in (0u64..).zip(list) {
        cx.create_data_property_index_or_throw(out, i, Local::number(*v))?;
    }
    Ok(out.into())
}

/// Clones `record` with `transfer_list` (a DataCloneError comes from here), then starts the thread.
/// Returns `Some(text)` if the OS refuses to spawn a thread.
pub(super) fn start_worker<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle_id: u32,
    cfg: StartConfig,
    port: Local<'s>,
    record: Local<'s>,
    transfer_list: Local<'s, JsObject>,
) -> JsResult<Option<String>> {
    // (a source that is no port: the buffers leave this isolate as bytes, as in a message)
    let source = Some(Local::undefined());
    let parcel = clone::serialize(cx, k, record, Some(transfer_list), source)?;
    let data = Message::new(parcel.wire, parcel.cargo);
    let port_id = ports::id_of(cx, k, port)?;

    let rt = shared(cx)?;
    let mut opts = rt.workers.seed.clone();
    let mut file = None;
    opts.entry = match cfg.kind {
        StartKind::Classic => Entry::Eval {
            code: cfg.entry,
            kind: EntryKind::Auto,
        },
        // (node's own form of a module that is no file)
        StartKind::DataUrl => Entry::Eval {
            code: format!("import {:?};", cfg.entry),
            kind: EntryKind::Module,
        },
        StartKind::File => {
            let path = PathBuf::from(cfg.entry);
            file = Some(path.clone());
            Entry::File(path)
        }
    };
    opts.argv = cfg.argv;
    opts.cwd = Some(rt.proc.cwd.to_path_buf());
    let [.., stack] = cfg.limits;
    if stack > 0.0 {
        // (the cast of a huge number is the largest usize)
        opts.stack_mib = (stack.ceil() as usize).clamp(STACK_MIB.0, STACK_MIB.1);
    }
    if let Some(limit) = heap_limit(cfg.limits) {
        opts.heap.max_heap_bytes = limit.min(opts.heap.max_heap_bytes);
        opts.heap.near_limit = Some(near_limit);
    }
    if cfg.has_exec_argv || cfg.has_env {
        let node = opts.node.of_worker(&cfg.exec_argv, &cfg.env);
        opts.source_maps = node.on("--enable-source-maps");
        opts.node = Arc::new(node);
    }
    if let Entry::Eval { kind, .. } = &mut opts.entry
        && *kind == EntryKind::Auto
    {
        *kind = opts.node.input_kind();
    }
    // (a worker never gets the right to load addons back: `seed` has what the command line says)
    opts.addons &= opts.node.on("--addons");
    let names = rt.threads.names();
    let (mut env, mut shared_env) = (cfg.env, None);
    if cfg.share_env {
        let common = process::share(cx, k, &rt, env)?;
        env = common.lock().clone();
        shared_env = Some(common);
    }
    let threads = Arc::clone(&rt.workers.threads);
    threads.enter_main(&rt);
    if let Some(port_id) = port_id
        && rt.workers.children.borrow().contains_key(&handle_id)
    {
        rt.lp.set_worker_port(handle_id, port_id);
    }

    let started = {
        let mut children = rt.workers.children.borrow_mut();
        children.get_mut(&handle_id).map(|child| {
            let me = Me {
                link: Arc::clone(&child.link),
                id: child.id,
                name: cfg.name,
                file,
                start: rt.proc.start,
                files: rt.files.numbers(),
                outs: rt.stdio.outs(),
                cwd: rt.proc.cwd.folder(),
                limits: cfg.limits,
                env,
                exec_argv: cfg.exec_argv,
                data: RefCell::new(Some(data)),
                names,
                threads,
                has_stdin: cfg.has_stdin,
                shared_env,
                track_fds: cfg.track_fds,
            };
            me.threads.enter(child.id, &child.link.inbox);
            std::thread::Builder::new()
                .name(format!("ep9-worker-{}", child.id))
                .stack_size(opts.stack_mib.saturating_mul(1 << 20))
                .spawn(move || run(opts, me))
                .map(|thread| child.thread = Some(thread))
        })
    };
    match started {
        Some(Err(e)) => Ok(Some(e.to_string())),
        _ => {
            hold_worker(&rt, handle_id, |c| c.refed = true);
            Ok(None)
        }
    }
}

/// The thread did not start: close its loop handle.
pub(super) fn abort_worker(cx: &mut Cx<'_>, id: u32) -> JsResult<()> {
    if let Some(id) = with_child(cx, Some(id), |id, child| {
        child.gone = true;
        id
    })? {
        shared(cx)?.lp.close_handle(id);
    }
    Ok(())
}

/// Asks the worker `id` to stop.
pub(super) fn stop_worker(cx: &mut Cx<'_>, id: Option<u32>) -> JsResult<()> {
    with_child(cx, id, |_, child| child.link.stop())?;
    Ok(())
}

/// Changes what holds the loop for the worker `id`: its reference, and the streams that wait.
fn hold_worker(rt: &Shared, id: u32, f: impl FnOnce(&mut Child)) {
    let holds = rt.workers.children.borrow_mut().get_mut(&id).map(|c| {
        f(c);
        c.refed || c.waits > 0
    });
    if let Some(holds) = holds {
        rt.lp.set_handle_ref(id, holds);
    }
}

/// Sets or clears the loop reference on worker `id`.
pub(super) fn set_worker_ref(cx: &mut Cx<'_>, id: Option<u32>, refed: bool) -> JsResult<()> {
    if let Some(id) = id {
        hold_worker(&*shared(cx)?, id, |c| c.refed = refed);
    }
    Ok(())
}

/// `handle.hasRef()`; `None` once the handle of the worker is closed.
pub(super) fn has_ref(rt: &Shared, id: u32) -> Option<bool> {
    let children = rt.workers.children.borrow();
    children.get(&id).map(|c| c.refed)
}

/// node's `drainMessagePort`: the messages that wait go to the listeners now, one after the other,
/// with no tick and no promise job between them. The end of the other side closes the port.
pub(super) fn drain_port<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    port: Local<'s>,
) -> JsResult<()> {
    if let Some(id) = ports::id_of(cx, k, port)? {
        let rt = shared(cx)?;
        let failed = Cell::new(false);
        for _ in 0..ports::limit(&rt, id) {
            let Some(message) = ports::next_forced(&rt, id) else {
                break;
            };
            ports::deliver(cx, k, id, &message, &failed)?;
        }
    }
    Ok(())
}

/// `(start, idle)` of the loop of a worker in ms.
pub(super) fn worker_idle(cx: &mut Cx<'_>, id: Option<u32>) -> JsResult<(f64, f64)> {
    let link = with_child(cx, id, |_, child| Arc::clone(&child.link))?;
    let times = link.and_then(|link| lock(&link.times).clone());
    match times {
        Some((started, idle)) => {
            let origin = shared(cx)?.proc.start;
            let start = started.saturating_duration_since(origin);
            Ok((start.as_secs_f64() * 1000.0, idle.ms()))
        }
        None => Ok((0.0, 0.0)),
    }
}

/// What the parent gave this worker (`None` in the main thread). The first call reads the data of
/// the parent.
pub(super) fn take_self<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Option<SelfInfo<'s>>> {
    let (thread_id, thread_name, limits, data) = {
        let rt = shared(cx)?;
        let Some(me) = &rt.workers.me else {
            return Ok(None);
        };
        (
            me.id,
            me.name.clone(),
            me.limits,
            me.data.borrow_mut().take(),
        )
    };
    let (public_port, worker_data, environment_data) = match data {
        Some(m) => match ports::read_message(cx, k, &m)?.as_object() {
            Some(o) => (
                cx.get(o, "publicPort")?,
                cx.get(o, "workerData")?,
                cx.get(o, "environmentData")?,
            ),
            None => (Local::undefined(), Local::undefined(), Local::undefined()),
        },
        None => (Local::undefined(), Local::undefined(), Local::undefined()),
    };
    Ok(Some(SelfInfo {
        thread_id,
        thread_name,
        limits,
        public_port,
        worker_data,
        environment_data,
    }))
}

// ---- process in a worker ---------------------------------------------------------------------------------------

/// Changes the new object `process` to the one of a worker (`process/worker.rs`); nothing in the
/// main thread.
pub(super) fn set_process<'s>(
    cx: &mut Cx<'s>,
    _k: Local<'s, JsObject>,
    process: Local<'s, JsObject>,
) -> JsResult<()> {
    let exec_argv: Vec<String> = {
        let rt = shared(cx)?;
        let Some(me) = &rt.workers.me else {
            return Ok(());
        };
        me.exec_argv.clone()
    };
    super::process::apply_worker(cx, process, &exec_argv)
}

#[cfg(test)]
mod tests;

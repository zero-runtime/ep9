//! Worker threads: `new Worker(..)` of `node:worker_threads` (`lib/worker.js`, a port of node's). One
//! worker is one OS thread with a [`Runtime`] of its own: an isolate, a loop and a loader.
//!
//! ```text
//!  the thread of the parent                                the thread "ep9-worker-<id>"
//!  open()   a loop handle H, the thread id, a Link
//!  start(H, ..)  clones { publicPort, workerData,
//!           environmentData } into a Message ────────────► Runtime::new_worker (the isolate is made here)
//!                                                          Link::publish(TerminateHandle, Waker)
//!  POLL: Task::Wake(H) ─► deliver() ─► lib/worker.js  ◄──  Event::Online, then turn 0 and the loop
//!        Online ─► 'online'   Error ─► 'error'        ◄──  Event::Error: an uncaught error, a clone
//!                                                          its own workers end, the runtime drops
//!        Exit ─► join the thread; 'exit'              ◄──  Event::Exit(code), the last one
//!  stop(H)  Link::stop: a mark, TerminateHandle::terminate, Waker::wake
//! ```
//!
//! What crosses the threads: the queues of the ports (`crate::port`), one [`Link`] per worker (Rust data,
//! no JS value: H22, H40 rule 3), and the `TerminateHandle` and the `Waker` in it. The start record is a
//! [`Message`]; the worker reads it at its first load of `node:worker_threads` (`self()`), so a worker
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

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, IntrinsicId, Isolate, JsObject, JsResult, Local,
    PropertyDescriptor, TerminateHandle,
};

use super::stdio::Outs;
use super::worker_threads as ports;
use super::{
    SharedNumbers, event_target, get, host_load, object_of, perf_hooks, run_lib, shared, util,
};
use crate::clone::{self, Wire};
use crate::keep;
use crate::loop_::{Idle, Signal, Source, Waker};
use crate::module;
use crate::options::{Entry, EntryKind, RuntimeOptions};
use crate::port::{GroupNames, Message};
use crate::runtime::Runtime;
use crate::state::{self, Cwd, Folder, Shared};

/// The `K.mods` key of the record of `lib/worker.js`. Not a module id.
pub(super) const RECORD: &str = "ep9:worker";
/// The `K.mods` key of the record of `lib/error_serdes.js`. Not a module id.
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

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic on another thread leaves each of these values whole.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---- the link --------------------------------------------------------------------------------------

/// What a worker tells its parent.
enum Event {
    /// The runtime is made; the entry runs now.
    Online,
    /// An uncaught error: the value of `serializeError` (`lib/error_serdes.js`).
    Error(Wire),
    /// An uncaught error that nobody could write.
    Unserializable,
    /// The thread ends; `failed` says why it could not make its runtime.
    Exit { code: i32, failed: Option<String> },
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
}

struct LinkState {
    events: Vec<Event>,
    /// The loop handle of the parent.
    signal: Signal,
    /// While the worker has an isolate.
    stopper: Option<(TerminateHandle, Waker)>,
    ended: bool,
}

impl Link {
    fn new(signal: Signal) -> Link {
        Link {
            state: Mutex::new(LinkState {
                events: Default::default(),
                signal,
                stopper: None,
                ended: false,
            }),
            end: Condvar::new(),
            stop: AtomicBool::new(false),
            times: Mutex::new(None),
        }
    }

    fn push(&self, event: Event) {
        let mut st = lock(&self.state);
        st.ended = matches!(event, Event::Exit { .. });
        st.events.push(event);
        st.signal.send_from(match st.ended {
            true => Source::First,
            false => Source::Async,
        });
        if st.ended {
            self.end.notify_all();
        }
    }

    /// The parent asks the worker to end: at once if it has an isolate, else before its entry runs.
    fn stop(&self) {
        let st = lock(&self.state);
        self.stop.store(true, Ordering::Release);
        if let Some((terminate, waker)) = &st.stopper {
            terminate.terminate_promptly();
            waker.wake();
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// The worker has an isolate now. False: the parent has asked it to end already.
    fn publish(&self, terminate: TerminateHandle, waker: Waker) -> bool {
        let mut st = lock(&self.state);
        if self.stopped() {
            return false;
        }
        st.stopper = Some((terminate, waker));
        true
    }

    /// The isolate of the worker goes away.
    fn unpublish(&self) {
        lock(&self.state).stopper = None;
    }

    /// Waits for the end of the worker, not longer than `until`. False: it still runs.
    fn wait(&self, until: Instant) -> bool {
        let mut st = lock(&self.state);
        while !st.ended {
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
    /// The newest thread id of the program; the main thread is 0.
    last_id: Arc<AtomicU32>,
    /// This runtime is a worker.
    me: Option<Me>,
    /// The workers of this runtime that have not ended, by their loop handles.
    children: RefCell<BTreeMap<u32, Child>>,
}

struct Child {
    link: Arc<Link>,
    id: u32,
    thread: Option<JoinHandle<()>>,
    /// The 'online' event has run.
    online: bool,
    /// The 'exit' event has run; the handle closes.
    gone: bool,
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
    /// `resourceLimits`, in the order of `lib/worker.js`.
    limits: [f64; 4],
    env: Vec<Pair>,
    exec_argv: Vec<String>,
    /// `{ publicPort, workerData, environmentData }`, until `self()` reads it.
    data: RefCell<Option<Message>>,
    names: GroupNames,
    last_id: Arc<AtomicU32>,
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
                units: None,
                load_stats: false,
                stdio: opts.stdio.clone(),
                heap: opts.heap.clone(),
                // (a worker opens no debugger of its own)
                inspect: None,
                ..*opts
            },
            last_id: me
                .as_ref()
                .map_or_else(Arc::default, |m| Arc::clone(&m.last_id)),
            me,
            children: RefCell::default(),
        }
    }

    /// This runtime is a worker.
    pub(crate) fn is_worker(&self) -> bool {
        self.me.is_some()
    }

    /// The program has made a worker, on any thread.
    pub(crate) fn any(&self) -> bool {
        self.last_id.load(Ordering::Relaxed) > 0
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
        self.me.as_ref().map_or_else(Instant::now, |m| m.start)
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
    for c in children.into_values() {
        if let Some(thread) = c.thread {
            if c.link.wait(until) {
                let _ = thread.join();
            } else {
                all = false;
            }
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
                failed: Some("the runtime panicked (this is an ep9 bug)".into()),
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

fn life(mut opts: RuntimeOptions, me: Me) -> (i32, Option<String>) {
    let link = Arc::clone(&me.link);
    if let Entry::File(path) = &mut opts.entry {
        *path = entry_file(path);
    }
    let mut rt = match Runtime::new_worker(opts, me) {
        Ok(rt) => rt,
        Err(e) => return (1, Some(e.to_string())),
    };
    *lock(&link.times) = Some((Instant::now(), rt.shared().lp.idle()));
    let terminate = rt.isolate().terminate_handle();
    if !link.publish(terminate, rt.waker()) {
        // (node: a worker that had no isolate yet ends with 0)
        return (0, None);
    }
    link.push(Event::Online);
    // (node: the message that brings the entry runs it)
    rt.shared().lp.start_in_poll();
    let status = rt.run_main();
    link.unpublish();
    let code = rt.shared().workers.code(&rt.shared().exit, status);
    // The memory of the isolate goes back, and its ports end, before the parent hears of the end.
    drop(rt);
    (code, None)
}

/// The file that `require` finds for the entry `path` (node: `Module._load`): the path, with an
/// extension, or the `main` or the index file of a folder. No file: `path` itself.
fn entry_file(path: &Path) -> PathBuf {
    if !path.is_file()
        && let Some(text) = path.to_str()
        && let Some(found) = module::required_file(text)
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
    let Some(me) = &rt.workers.me else {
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
fn host_throw<'s>(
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
            let hidden = PropertyDescriptor::data(stack.into(), true, false, true);
            cx.define_property_or_throw(o, "stack", hidden)?;
        }
        uncaught(cx, k, e)
    });
}

/// The names of a text with `eval: true`, after `cjs::install_eval`: `__filename`, `module.id` and
/// `module.filename` have [`EVAL_NAME`].
pub(crate) fn name_eval(cx: &mut Cx<'_>, cwd: &Path) -> JsResult<()> {
    let name = cx.new_string(EVAL_NAME)?;
    let path = cx.new_string(&cwd.join(EVAL_NAME).display().to_string())?;
    let g = cx.global();
    cx.set(g, "__filename", name, true)?;
    if let Some(module) = cx.get(g, "module")?.as_object() {
        cx.set(module, "id", name, true)?;
        cx.set(module, "filename", path, true)?;
    }
    Ok(())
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

/// What the parent does for one signal of a worker.
pub(crate) enum Work {
    /// One event: a turn of its own.
    One(News),
    /// The messages that wait.
    Drain,
    /// The end, with the events that nobody saw: one turn (node runs `kOnExit` in one callback, and it
    /// gives the messages that wait first).
    End {
        news: Vec<News>,
        code: i32,
        failed: Option<String>,
    },
}

/// An event that `lib/worker.js` gets.
pub(crate) struct News(Event);

/// The events of the worker with the handle `id`, in order. After its end the thread is joined.
pub(crate) fn take(rt: &Shared, id: u32) -> Vec<Work> {
    let mut works: Vec<Work> = Vec::new();
    let mut children = rt.workers.children.borrow_mut();
    let Some(child) = children.get_mut(&id).filter(|c| !c.gone) else {
        return works;
    };
    let mut events = std::mem::take(&mut lock(&child.link.state).events);
    let last = events.pop();
    let mut news = events.into_iter().map(News).collect::<Vec<News>>();
    match last {
        Some(Event::Exit { code, failed }) => {
            child.gone = true;
            if let Some(thread) = child.thread.take() {
                let _ = thread.join();
            }
            if child.online && !news.is_empty() {
                // The parent was not busy since 'online', and the worker had an error and ended within
                // one POLL. In node the end takes longer than that, so the error has a callback of its
                // own.
                works.push(Work::Drain);
                works.extend(news.drain(..).map(Work::One));
            }
            works.push(Work::End { news, code, failed });
        }
        Some(last) => {
            child.online = true;
            news.push(News(last));
            works.extend(news.into_iter().map(Work::One));
        }
        None => {}
    }
    works
}

/// The handle `id` closed.
pub(crate) fn closed(rt: &Shared, id: u32) {
    rt.workers.children.borrow_mut().remove(&id);
}

/// The name and the data of an event for `lib/worker.js`.
fn told<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    news: &News,
) -> JsResult<(Local<'s>, Local<'s>)> {
    let (name, data) = match &news.0 {
        Event::Online => ("online", Local::undefined()),
        Event::Error(wire) => (
            "error",
            clone::read(cx, k, &wire.bytes, &wire.sabs, None, None)?,
        ),
        Event::Unserializable | Event::Exit { .. } => ("unserializable", Local::undefined()),
    };
    Ok((cx.new_string(name)?.into(), data))
}

/// Calls the function `name` of `lib/worker.js`.
fn call<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    name: &str,
    args: &[Local<'s>],
) -> JsResult<()> {
    let record = get(cx, k, RECORD)?;
    let f = cx.get_v(record, name)?;
    cx.call(f, Local::undefined(), args)?;
    Ok(())
}

/// The callback of one [`Work`] of the handle `id`.
pub(crate) fn deliver<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    work: &Work,
) -> JsResult<()> {
    let handle = Local::number(f64::from(id));
    match work {
        Work::One(news) => {
            let (name, data) = told(cx, k, news)?;
            call(cx, k, "event", &[handle, name, data])
        }
        Work::Drain => call(cx, k, "drain", &[handle]),
        Work::End { news, code, failed } => {
            shared(cx)?.lp.close_handle(id);
            let list = cx.new_array();
            let mut at = 0;
            for one in news {
                let (name, data) = told(cx, k, one)?;
                cx.create_data_property_index_or_throw(list, at, name)?;
                cx.create_data_property_index_or_throw(list, at + 1, data)?;
                at += 2;
            }
            let failed = match failed {
                Some(text) => cx.new_string(text)?.into(),
                None => Local::undefined(),
            };
            let args = [handle, Local::int32(*code), list.into(), failed];
            call(cx, k, "exit", &args)
        }
    }
}

// ---- the host functions of lib/worker.js ----------------------------------------------------------------------

/// The handle id in the first argument, and its worker.
fn child_of<'s, R>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    f: impl FnOnce(u32, &mut Child) -> R,
) -> JsResult<Option<R>> {
    let Some(id) = args.get(0).as_number() else {
        return Ok(None);
    };
    let id = id as u32;
    let rt = shared(cx)?;
    let mut children = rt.workers.children.borrow_mut();
    Ok(children.get_mut(&id).map(|c| f(id, c)))
}

/// `n.open()`: `[handle, thread id, MiB of the stack of a worker]`. The handle has no reference before
/// [`host_start`]: a constructor that throws leaves nothing that keeps the loop alive.
fn host_open<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let Some((handle, signal)) = rt.lp.open_handle() else {
        return Err(cx.throw_range_error("ep9_rt: no number is left for a new Worker"));
    };
    let id = rt.workers.last_id.fetch_add(1, Ordering::Relaxed) + 1;
    if id == 1 {
        ep9_os::return_big_blocks();
    }
    let child = Child {
        link: Arc::new(Link::new(signal)),
        id,
        thread: None,
        online: false,
        gone: false,
    };
    rt.workers.children.borrow_mut().insert(handle, child);
    rt.lp.set_handle_ref(handle, false);
    let stack = rt.workers.seed.stack_mib as f64;
    numbers(cx, &[f64::from(handle), f64::from(id), stack])
}

/// A JS array of `list`.
fn numbers<'s>(cx: &mut Cx<'s>, list: &[f64]) -> JsResult<Local<'s>> {
    let out = cx.new_array();
    for (i, v) in (0u64..).zip(list) {
        cx.create_data_property_index_or_throw(out, i, Local::number(*v))?;
    }
    Ok(out.into())
}

/// The strings of the JS array `o[name]` (`lib/worker.js` made them).
fn strings<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, name: &str) -> JsResult<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    if let Some(list) = cx.get(o, name)?.as_object() {
        for i in 0..clone::array_len(cx, list)? {
            let v = cx.get_index(list, i)?;
            out.push(cx.to_rust_string(v)?);
        }
    }
    Ok(out)
}

/// `n.start(handle, options, record, transferList)`: clones the record (a DataCloneError comes from
/// here), then starts the thread. The text of the error if the system gives no thread.
fn host_start<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    let (Some(o), Some(list)) = (args.get(1).as_object(), args.get(3).as_object()) else {
        return Err(cx.throw_type_error("ep9_rt: a bad call of the start of a worker"));
    };
    // (a source that is no port: the buffers leave this isolate as bytes, as in a message)
    let source = Some(Local::undefined());
    let parcel = clone::serialize(cx, k, args.get(2), Some(list), source)?;
    let data = Message::new(parcel.wire, parcel.cargo);

    let text = |cx: &mut Cx<'s>, name: &str| {
        let v = cx.get(o, name)?;
        cx.to_rust_string(v)
    };
    let (kind, entry, name) = (text(cx, "kind")?, text(cx, "entry")?, text(cx, "name")?);
    let mut env: Vec<Pair> = Vec::new();
    let mut pairs = strings(cx, o, "env")?.into_iter();
    while let (Some(key), Some(value)) = (pairs.next(), pairs.next()) {
        env.push((key, value));
    }
    let mut limits = [-1.0; 4];
    if let Some(list) = cx.get(o, "limits")?.as_object() {
        for (i, limit) in (0u64..).zip(&mut limits) {
            *limit = cx.get_index(list, i)?.as_number().unwrap_or(-1.0);
        }
    }

    let rt = shared(cx)?;
    let mut opts = rt.workers.seed.clone();
    let mut file = None;
    opts.entry = match kind.as_str() {
        "classic" => Entry::Eval {
            code: entry,
            kind: EntryKind::Auto,
        },
        // (node's own form of a module that is no file)
        "data-url" => Entry::Eval {
            code: format!("import {entry:?};"),
            kind: EntryKind::Module,
        },
        _ => {
            let path = PathBuf::from(entry);
            file = Some(path.clone());
            Entry::File(path)
        }
    };
    opts.argv = strings(cx, o, "argv")?;
    opts.cwd = Some(rt.proc.cwd.to_path_buf());
    let [.., stack] = limits;
    if stack > 0.0 {
        // (the cast of a huge number is the largest usize)
        opts.stack_mib = (stack.ceil() as usize).clamp(STACK_MIB.0, STACK_MIB.1);
    }
    let exec_argv = strings(cx, o, "execArgv")?;
    let names = rt.threads.names();
    let last_id = Arc::clone(&rt.workers.last_id);

    let started = child_of(cx, &args, |_, child| {
        let me = Me {
            link: Arc::clone(&child.link),
            id: child.id,
            name,
            file,
            start: rt.proc.start,
            files: rt.files.numbers(),
            outs: rt.stdio.outs(),
            cwd: rt.proc.cwd.folder(),
            limits,
            env,
            exec_argv,
            data: RefCell::new(Some(data)),
            names,
            last_id,
        };
        std::thread::Builder::new()
            .name(format!("ep9-worker-{}", child.id))
            .stack_size(opts.stack_mib.saturating_mul(1 << 20))
            .spawn(move || run(opts, me))
            .map(|thread| child.thread = Some(thread))
    })?;
    match started {
        Some(Err(e)) => Ok(cx.new_string(&e.to_string())?.into()),
        _ => set_ref(cx, &args, true),
    }
}

/// `n.abort(handle)`: the thread did not start.
fn host_abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(id) = child_of(cx, &args, |id, child| {
        child.gone = true;
        id
    })? {
        shared(cx)?.lp.close_handle(id);
    }
    Ok(Local::undefined())
}

/// `n.stop(handle)`.
fn host_stop<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    child_of(cx, &args, |_, child| child.link.stop())?;
    Ok(Local::undefined())
}

fn host_ref<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_ref(cx, &args, true)
}

fn host_unref<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_ref(cx, &args, false)
}

fn set_ref<'s>(cx: &mut Cx<'s>, args: &Args<'s>, refed: bool) -> JsResult<Local<'s>> {
    if let Some(id) = child_of(cx, args, |id, _| id)? {
        shared(cx)?.lp.set_handle_ref(id, refed);
    }
    Ok(Local::undefined())
}

/// `n.drain(port)`: node's `drainMessagePort`: the messages that wait go to the listeners now, one after
/// the other, with no tick and no promise job between them. The end of the other side closes the port.
fn host_drain<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    if let Some(id) = ports::id_of(cx, k, args.get(0))? {
        let rt = shared(cx)?;
        let failed = Cell::new(false);
        for _ in 0..ports::limit(&rt, id) {
            let Some(message) = ports::next_forced(&rt, id) else {
                break;
            };
            ports::deliver(cx, k, id, &message, &failed)?;
        }
    }
    Ok(Local::undefined())
}

/// `n.idle(handle)`: `[start, idle]` of the loop of a worker in ms.
fn host_idle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let link = child_of(cx, &args, |_, child| Arc::clone(&child.link))?;
    let times = link.and_then(|link| lock(&link.times).clone());
    match times {
        Some((started, idle)) => {
            let origin = shared(cx)?.proc.start;
            let start = started.saturating_duration_since(origin);
            numbers(cx, &[start.as_secs_f64() * 1000.0, idle.ms()])
        }
        None => numbers(cx, &[0.0, 0.0]),
    }
}

/// `n.self()`: `{ threadId, threadName, limits, publicPort, workerData, environmentData }` in a worker,
/// undefined in the main thread. The first call reads the data of the parent.
pub(super) fn host_self<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    let rt = shared(cx)?;
    let Some(me) = &rt.workers.me else {
        return Ok(Local::undefined());
    };
    let data = me.data.borrow_mut().take();
    let o = match data {
        Some(m) => match ports::read_message(cx, k, &m)?.as_object() {
            Some(o) => o,
            None => cx.new_object(),
        },
        None => cx.new_object(),
    };
    cx.create_data_property_or_throw(o, "threadId", Local::number(f64::from(me.id)))?;
    let name = cx.new_string(&me.name)?;
    cx.create_data_property_or_throw(o, "threadName", name)?;
    let limits = numbers(cx, &me.limits)?;
    cx.create_data_property_or_throw(o, "limits", limits)?;
    Ok(o.into())
}

/// `n.serialize(v)` of `lib/error_serdes.js` (node: `v8.serialize`): the bytes in an ArrayBuffer.
fn host_serialize<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    let wire = clone::serialize(cx, k, args.get(0), None, None)?.wire;
    if !wire.sabs.is_empty() {
        let text = clone::cannot_clone("#<SharedArrayBuffer>");
        return Err(clone::data_clone_error(cx, k, &text));
    }
    let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let buffer = cx.allocate_array_buffer(proto, wire.bytes.len() as u64, None)?;
    cx.write_buffer_bytes(buffer, 0, &wire.bytes)?;
    Ok(buffer.into())
}

/// `n.deserialize(buffer)`.
fn host_deserialize<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    let len = cx.array_buffer_byte_length(args.get(0))?;
    let mut bytes: Vec<u8> = Vec::new();
    cx.read_buffer_bytes(args.get(0), 0, len, &mut bytes)?;
    clone::read(cx, k, &bytes, &[], None, None)
}

/// Makes `K.mods["ep9:worker"]`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 12] = [
        ("load", 1, host_load),
        ("errors", 0, event_target::host_errors),
        ("process", 0, event_target::host_process),
        ("open", 0, host_open),
        ("start", 4, host_start),
        ("abort", 1, host_abort),
        ("stop", 1, host_stop),
        ("ref", 1, host_ref),
        ("unref", 1, host_unref),
        ("drain", 1, host_drain),
        ("idle", 1, host_idle),
        ("elu", 4, perf_hooks::elu),
    ];
    let n = object_of(cx, &table, k.into())?;
    let io = get(cx, k, ports::RECORD)?;
    let f = run_lib(cx, "node:internal/worker", include_str!("lib/worker.js"))?;
    cx.call(f, Local::undefined(), &[io, n.into()])
}

/// Makes `K.mods["ep9:error_serdes"]`.
pub(super) fn make_errors<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 2] = [
        ("serialize", 1, host_serialize),
        ("deserialize", 1, host_deserialize),
    ];
    let n = object_of(cx, &table, k.into())?;
    let inspect = cx.new_builtin_closure(util::util_inspect, "inspect", 2, Local::undefined());
    cx.create_data_property_or_throw(n, "inspect", inspect)?;
    let f = run_lib(
        cx,
        "node:internal/error_serdes",
        include_str!("lib/error_serdes.js"),
    )?;
    cx.call(f, Local::undefined(), &[n.into()])
}

// ---- process in a worker ---------------------------------------------------------------------------------------

/// Changes the new object `process` to the one of a worker (`lib/worker_process.js`); nothing in the main
/// thread.
pub(super) fn set_process<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    process: Local<'s>,
) -> JsResult<()> {
    let rt = shared(cx)?;
    let Some(me) = &rt.workers.me else {
        return Ok(());
    };
    let table: [(&str, u32, HostFn); 1] = [("errors", 0, event_target::host_errors)];
    let n = object_of(cx, &table, k.into())?;
    let list = cx.new_array();
    for (i, arg) in (0u64..).zip(&me.exec_argv) {
        let arg = cx.new_string(arg)?;
        cx.create_data_property_index_or_throw(list, i, arg)?;
    }
    cx.create_data_property_or_throw(n, "execArgv", list)?;
    let f = run_lib(
        cx,
        "node:internal/process/worker_thread_only",
        include_str!("lib/worker_process.js"),
    )?;
    cx.call(f, Local::undefined(), &[process, n.into()])?;
    Ok(())
}

#[cfg(test)]
mod tests;

//! Work beside JS: thread-safe functions and async work.
//!
//! ```text
//!  any thread                                      the thread of the runtime
//!  napi_call_threadsafe_function(id, data)
//!    TABLE: id ─► Arc<ThreadFn>
//!    lock: push, Signal ─────────► the loop ─► next(handle): one item ─► Job ─► run: one turn for each
//!  napi_release_... (the last one, or abort) ────► close_handle ─► closed(handle) ─► Job: the queue goes back
//!                                                  with a NULL env, the finalizer, the end of the record
//!
//!  napi_queue_async_work ─► POOL ─► execute(env, data) on a thread of the pool
//!                                   Done list, Signal ─► next(handle) ─► Job: complete(env, status, data)
//! ```
//!
//! Only [`ThreadFn`], [`Done`] and the pool are touched by other threads. They hold no value of JS and no
//! address of the engine: pointers of the addon ([`Sent`]), counts and queues.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::Duration;

use ep9_vm::{Cx, GlobalId, JsResult, Local, Throw};

use crate::call::{guarded, into_module};
use crate::env::{AddonState, Env, need_id, ptr_id};
use crate::fail::{Fail, Res};
use crate::refs;
use crate::seam::Resource;
use crate::slab::{Kind, Slab, SlabId};
use crate::types::{CallJs, Complete, Data, EnvPtr, Execute, Finalize, Id, Status};

/// A pointer of the addon on its way through ep9. ep9 never reads through it, so any thread may carry it; the
/// addon takes care of what is behind it.
#[derive(Clone, Copy)]
pub(crate) struct Sent<T>(pub(crate) T);

// SAFETY: see above.
unsafe impl<T> Send for Sent<T> {}
// SAFETY: see above.
unsafe impl<T> Sync for Sent<T> {}

impl<T> Sent<T> {
    pub(crate) fn get(self) -> T {
        self.0
    }
}

/// Tells the loop of the runtime to look at a handle; from any thread.
pub(crate) type Signal = Box<dyn Fn() + Send + Sync>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // No code of ours panics with the lock; and then the program ends (release).
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---- thread-safe functions ----------------------------------------------------------------------

/// `napi_threadsafe_function`: the part that every thread uses.
pub(crate) struct ThreadFn {
    context: Sent<Data>,
    /// `max_queue_size`; 0: no limit.
    room: usize,
    signal: Signal,
    inner: Mutex<Inner>,
    /// The queue has room again, or the function closes.
    free: Condvar,
}

struct Inner {
    queue: VecDeque<Sent<Data>>,
    /// The threads that use it.
    threads: usize,
    state: Life,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Life {
    Open,
    /// It takes no more calls.
    Closing,
    /// Its finalizer has run. The record stays until the last thread has let it go.
    Closed,
}

/// The thread-safe functions of the process.
static TABLE: RwLock<Slab<Arc<ThreadFn>>> = RwLock::new(Slab::new(Kind::ThreadFn));

fn find(id: Id) -> Result<Arc<ThreadFn>, Status> {
    let table = TABLE.read().unwrap_or_else(PoisonError::into_inner);
    let f = table.get(ptr_id(id)).cloned();
    f.ok_or(Status::INVALID_ARG)
}

fn forget(id: SlabId) {
    let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
    table.remove(id);
}

pub(crate) fn context(id: Id) -> Result<Data, Status> {
    Ok(find(id)?.context.0)
}

/// `ThreadSafeFunction::Push` of node.
pub(crate) fn push(id: Id, data: Data, wait: bool) -> Result<(), Status> {
    let f = find(id)?;
    let mut inner = lock(&f.inner);
    while f.room > 0 && inner.queue.len() >= f.room && inner.state == Life::Open {
        if !wait {
            return Err(Status::QUEUE_FULL);
        }
        inner = f.free.wait(inner).unwrap_or_else(PoisonError::into_inner);
    }
    if inner.state == Life::Open {
        // The loop takes calls until it finds none (or asks for one more pass, `again`): who puts the first one
        // in wakes it.
        let first = inner.queue.is_empty();
        inner.queue.push_back(Sent(data));
        drop(inner);
        if first {
            (f.signal)();
        }
        return Ok(());
    }
    // A call of a function that closes counts as the release of this thread.
    leave(id, inner)?;
    Err(Status::CLOSING)
}

/// One thread fewer uses the function `id`. The last one takes the record of a closed function with it.
fn leave(id: Id, mut inner: MutexGuard<'_, Inner>) -> Result<(), Status> {
    if inner.threads == 0 {
        return Err(Status::INVALID_ARG);
    }
    inner.threads -= 1;
    let last = inner.threads == 0 && inner.state == Life::Closed;
    drop(inner);
    if last {
        forget(ptr_id(id));
    }
    Ok(())
}

pub(crate) fn acquire(id: Id) -> Result<(), Status> {
    let f = find(id)?;
    let mut inner = lock(&f.inner);
    if inner.state != Life::Open {
        return Err(Status::CLOSING);
    }
    inner.threads += 1;
    Ok(())
}

/// `ThreadSafeFunction::Release` of node.
pub(crate) fn release(id: Id, abort: bool) -> Result<(), Status> {
    let f = find(id)?;
    let mut inner = lock(&f.inner);
    let ends = inner.threads == 1 || abort;
    let tell = inner.threads > 0 && ends && inner.state == Life::Open;
    if tell && abort {
        inner.state = Life::Closing;
        f.free.notify_all();
    }
    leave(id, inner)?;
    if tell {
        (f.signal)();
    }
    Ok(())
}

/// The part of a thread-safe function that only the runtime uses.
struct Side {
    id: SlabId,
    f: Arc<ThreadFn>,
    env: &'static Env,
    func: Option<GlobalId>,
    resource: Option<Resource>,
    call: Option<CallJs>,
    finalizer: Option<Finalize>,
    finalize_data: Data,
    /// `close_handle` was called.
    closes: bool,
}

/// What `napi_create_threadsafe_function` gets.
pub(crate) struct NewThreadFn<'s> {
    pub(crate) func: Option<Local<'s>>,
    pub(crate) resource: Option<Resource>,
    pub(crate) room: usize,
    pub(crate) threads: usize,
    pub(crate) finalizer: Option<Finalize>,
    pub(crate) finalize_data: Data,
    pub(crate) context: Data,
    pub(crate) call: Option<CallJs>,
}

/// The thread-safe functions and the async work of one runtime.
pub(crate) struct Threads {
    /// By the handles of the loop.
    functions: std::cell::RefCell<HashMap<u32, Side>>,
    works: std::cell::RefCell<Slab<Work>>,
    done: std::cell::RefCell<Option<(u32, Arc<Done>)>>,
    /// The work that the pool has.
    away: std::cell::Cell<usize>,
}

impl Default for Threads {
    fn default() -> Threads {
        Threads {
            functions: Default::default(),
            works: std::cell::RefCell::new(Slab::new(Kind::Work)),
            done: Default::default(),
            away: Default::default(),
        }
    }
}

pub(crate) fn new_function<'s>(
    cx: &mut Cx<'s>,
    env: &'static Env,
    n: NewThreadFn<'s>,
) -> Res<SlabId> {
    let st = env.st();
    let (handle, signal) = st.host.open_handle().ok_or(Fail::FULL)?;
    let f = Arc::new(ThreadFn {
        context: Sent(n.context),
        room: n.room,
        signal,
        inner: Mutex::new(Inner {
            queue: VecDeque::new(),
            threads: n.threads,
            state: Life::Open,
        }),
        free: Condvar::new(),
    });
    let id = {
        let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
        table.insert(Arc::clone(&f))
    };
    let Some(id) = id else {
        st.host.close_handle(handle);
        return Err(Fail::FULL);
    };
    let side = Side {
        id,
        f,
        env,
        func: n.func.map(|v| cx.new_global(v)),
        resource: n.resource,
        call: n.call,
        finalizer: n.finalizer,
        finalize_data: n.finalize_data,
        closes: false,
    };
    st.threads.functions.borrow_mut().insert(handle, side);
    st.life.add_thread_fn(handle);
    env.users.set(env.users.get() + 1);
    Ok(id)
}

/// `napi_ref_threadsafe_function`, `napi_unref_threadsafe_function`.
pub(crate) fn set_ref(env: &Env, id: Id, refed: bool) -> Res {
    let id = need_id(id)?;
    let st = env.st();
    let handle = {
        let functions = st.threads.functions.borrow();
        functions.iter().find(|(_, s)| s.id == id).map(|(h, _)| *h)
    };
    st.host.set_handle_ref(handle.ok_or(Fail::ARG)?, refed);
    Ok(())
}

// ---- async work ---------------------------------------------------------------------------------

/// `napi_async_work`.
struct Work {
    env: &'static Env,
    execute: Execute,
    complete: Option<Complete>,
    data: Data,
    resource: Option<Resource>,
    /// The pool has it, or its end is on the way.
    queued: bool,
    /// The addon deleted it while the pool had it.
    deleted: bool,
}

/// The work of one runtime that the pool has finished.
struct Done {
    list: Mutex<VecDeque<(SlabId, Status)>>,
    /// For the end of the runtime, which waits without the loop.
    more: Condvar,
    signal: Signal,
}

impl Done {
    fn push(&self, work: SlabId, status: Status) {
        lock(&self.list).push_back((work, status));
        self.more.notify_one();
        (self.signal)();
    }
}

struct Item {
    execute: Execute,
    env: Sent<EnvPtr>,
    data: Sent<Data>,
    work: SlabId,
    done: Arc<Done>,
}

/// The threads that run async work: one pool for the process, as in libuv.
struct Pool {
    queue: VecDeque<Item>,
    threads: usize,
    /// Threads that wait for work.
    idle: usize,
}

static POOL: Mutex<Pool> = Mutex::new(Pool {
    queue: VecDeque::new(),
    threads: 0,
    idle: 0,
});
static MORE: Condvar = Condvar::new();

/// The most threads of the pool: `UV_THREADPOOL_SIZE`, 1 to 1,024, as libuv reads it; else 4.
fn pool_size() -> usize {
    let set = std::env::var("UV_THREADPOOL_SIZE").ok();
    let set = set.map(|v| v.trim().parse::<usize>().unwrap_or(1));
    set.unwrap_or(4).clamp(1, 1024)
}

/// The stack of a thread of the pool: libuv takes the limit of the process, 8 MiB on most systems.
const POOL_STACK: usize = 8 << 20;

fn pool_thread() {
    let mut pool = lock(&POOL);
    loop {
        let Some(item) = pool.queue.pop_front() else {
            pool.idle += 1;
            pool = MORE.wait(pool).unwrap_or_else(PoisonError::into_inner);
            pool.idle -= 1;
            continue;
        };
        drop(pool);
        // SAFETY: the function that the addon gave for its `data`; it may run on any thread. The env that it
        // gets is refused on this thread by every function (`env::current`).
        guarded(|| unsafe { (item.execute)(item.env.0, item.data.0) });
        item.done.push(item.work, Status::OK);
        pool = lock(&POOL);
    }
}

pub(crate) fn new_work(
    env: &'static Env,
    execute: Execute,
    complete: Option<Complete>,
    data: Data,
    resource: Option<Resource>,
) -> Res<SlabId> {
    let work = Work {
        env,
        execute,
        complete,
        data,
        resource,
        queued: false,
        deleted: false,
    };
    let id = env.st().threads.works.borrow_mut().insert(work);
    id.ok_or(Fail::FULL)
}

pub(crate) fn queue_work(env: &Env, id: Id) -> Res {
    let (id, st) = (need_id(id)?, env.st());
    let threads = &st.threads;
    let mut works = threads.works.borrow_mut();
    let work = works.get_mut(id).ok_or(Fail::ARG)?;
    if work.queued || work.deleted {
        return Err(Status::GENERIC_FAILURE.into());
    }
    let done = match &mut *threads.done.borrow_mut() {
        Some((_, done)) => Arc::clone(done),
        none => {
            let (handle, signal) = st.host.open_handle().ok_or(Fail::FULL)?;
            // What keeps the loop alive is the work, not the handle.
            st.host.set_handle_ref(handle, false);
            let done = Arc::new(Done {
                list: Mutex::default(),
                more: Condvar::new(),
                signal,
            });
            *none = Some((handle, Arc::clone(&done)));
            done
        }
    };
    let item = Item {
        execute: work.execute,
        env: Sent(work.env.as_ptr()),
        data: Sent(work.data),
        work: id,
        done,
    };
    let mut pool = lock(&POOL);
    pool.queue.push_back(item);
    if pool.idle < pool.queue.len() && pool.threads < pool_size() {
        let name = format!("ep9-napi-{}", pool.threads + 1);
        let thread = std::thread::Builder::new()
            .name(name)
            .stack_size(POOL_STACK);
        match thread.spawn(pool_thread) {
            Ok(_) => pool.threads += 1,
            // The threads that are there do it.
            Err(_) if pool.threads > 0 => {}
            Err(_) => {
                pool.queue.pop_back();
                return Err(Fail::FULL);
            }
        }
    }
    drop(pool);
    MORE.notify_one();
    work.queued = true;
    threads.away.set(threads.away.get() + 1);
    st.host.hold();
    Ok(())
}

pub(crate) fn cancel_work(env: &Env, id: Id) -> Res {
    let id = need_id(id)?;
    let queued = {
        let works = env.st().threads.works.borrow();
        works.get(id).ok_or(Fail::ARG)?.queued
    };
    let mut pool = lock(&POOL);
    let at = pool
        .queue
        .iter()
        .position(|i| i.work == id && core::ptr::eq(i.env.0, env.as_ptr()));
    let item = at.and_then(|i| pool.queue.remove(i));
    drop(pool);
    match item {
        Some(item) => {
            item.done.push(id, Status::CANCELLED);
            Ok(())
        }
        None if queued => Err(Status::GENERIC_FAILURE.into()),
        None => Err(Fail::ARG),
    }
}

/// node frees a work at once, also one that the pool has; here such a one ends after its `complete`.
pub(crate) fn delete_work(cx: &mut Cx<'_>, env: &Env, id: Id) -> Res {
    let (id, st) = (need_id(id)?, env.st());
    let mut works = st.threads.works.borrow_mut();
    let work = works.get_mut(id).ok_or(Fail::ARG)?;
    if work.queued {
        work.deleted = true;
        return Ok(());
    }
    let resource = work.resource;
    works.remove(id);
    drop(works);
    end_resource(cx, st, resource);
    Ok(())
}

// ---- the resources of node:async_hooks ----------------------------------------------------------

/// Runs `f` in the context of `of` (node: `CallbackScope`). The exception of `f` stays as it is.
pub(crate) fn in_resource<'s, T, E: From<Throw>>(
    cx: &mut Cx<'s>,
    st: &AddonState,
    of: Option<Resource>,
    f: impl FnOnce(&mut Cx<'s>) -> Result<T, E>,
) -> Result<T, E> {
    let before = st.host.enter(cx, of)?;
    let out = f(cx);
    if let Some(before) = before {
        st.host.leave(cx, before, out.is_err())?;
    }
    out
}

fn end_resource(cx: &mut Cx<'_>, st: &AddonState, of: Option<Resource>) {
    if let Some(of) = of {
        st.host.resource_ended(cx, of);
    }
}

// ---- the turns of the runtime -------------------------------------------------------------------

/// A callback of an addon that the loop owes; it runs in a turn of its own ([`run`]).
pub struct Job(What);

enum What {
    Call { handle: u32, data: Data },
    End { handle: u32 },
    Complete { work: SlabId, status: Status },
}

/// The next job of the handle `handle`, after its signal. None: the loop goes on.
pub fn next_job(handle: u32) -> Option<Job> {
    let st = AddonState::current()?;
    let threads = &st.threads;
    if let Some((h, done)) = &*threads.done.borrow()
        && *h == handle
    {
        let (work, status) = lock(&done.list).pop_front()?;
        return Some(Job(What::Complete { work, status }));
    }
    // `DispatchOne` of node.
    let mut functions = threads.functions.borrow_mut();
    let side = functions.get_mut(&handle)?;
    let f = Arc::clone(&side.f);
    let mut inner = lock(&f.inner);
    let mut data = None;
    if inner.state == Life::Open {
        data = inner.queue.pop_front();
        if data.is_some() && f.room > 0 {
            f.free.notify_one();
        }
        if inner.queue.is_empty() && inner.threads == 0 {
            inner.state = Life::Closing;
            f.free.notify_all();
        }
    }
    let close = inner.state != Life::Open && !side.closes;
    drop(inner);
    if close {
        side.closes = true;
        st.host.close_handle(handle);
    }
    let Sent(data) = data?;
    Some(Job(What::Call { handle, data }))
}

/// The loop took enough jobs of `handle` in one pass: the rest comes in the next one.
pub fn again(handle: u32) {
    if let Some(st) = AddonState::current() {
        if let Some((h, done)) = &*st.threads.done.borrow()
            && *h == handle
        {
            return (done.signal)();
        }
        if let Some(side) = st.threads.functions.borrow().get(&handle) {
            (side.f.signal)();
        }
    }
}

/// The handle `handle` is closed.
pub fn closed(handle: u32) -> Option<Job> {
    let st = AddonState::current()?;
    let known = st.threads.functions.borrow().contains_key(&handle);
    known.then_some(Job(What::End { handle }))
}

/// Runs `job` in a turn. `Err`: the program ends.
pub fn run(cx: &mut Cx<'_>, job: Job) -> JsResult<()> {
    let Some(st) = AddonState::current_for(cx) else {
        return Ok(());
    };
    match job.0 {
        What::Call { handle, data } => call(cx, st, handle, data),
        What::End { handle } => end_function(cx, st, handle),
        What::Complete { work, status } => complete(cx, st, work, status),
    }
}

fn call(cx: &mut Cx<'_>, st: &AddonState, handle: u32, data: Data) -> JsResult<()> {
    let of = {
        let functions = st.threads.functions.borrow();
        functions.get(&handle).and_then(|s| s.resource)
    };
    in_resource(cx, st, of, |cx| call_in(cx, st, handle, data))
}

fn call_in<'s>(cx: &mut Cx<'s>, st: &AddonState, handle: u32, data: Data) -> JsResult<()> {
    let (env, call_js, func, context) = {
        let functions = st.threads.functions.borrow();
        let Some(s) = functions.get(&handle) else {
            return Ok(());
        };
        (s.env, s.call, s.func, s.f.context.0)
    };
    let func = func.and_then(|g| cx.global_value(g));
    let top = st.handle_top(cx);
    let thrown = match call_js {
        Some(f) => {
            let handle = match func {
                Some(func) => st.handle(cx, func).unwrap_or(core::ptr::null_mut()),
                None => core::ptr::null_mut(),
            };
            // SAFETY: the function pointer that the addon gave, with its context and its data, on the thread
            // of the env.
            let done = into_module(cx, env, |env| unsafe { f(env, handle, context, data) });
            done.map(|((), thrown)| thrown)
        }
        None if !st.js_allowed.get() => Ok(None),
        None => match func.map(|func| cx.call(func, Local::undefined(), &[])) {
            Some(Err(t)) => cx.catch_exception(t).map(Some),
            _ => Ok(None),
        },
    };
    st.handle_cut(cx, top);
    match thrown? {
        Some(e) => report(cx, env, e),
        None => Ok(()),
    }
}

/// An exception of a callback that no JS called. For a module below version 10 it is a warning, if the user
/// does not ask for more (node: `CallbackIntoModule<false>`).
fn report<'s>(cx: &mut Cx<'s>, env: &Env, error: Local<'s>) -> JsResult<()> {
    let host = &env.st().host;
    if env.version >= 10 || host.old_errors_are_uncaught() {
        return host.uncaught(cx, error);
    }
    host.warn(
        cx,
        "DEP0168",
        "Uncaught Node-API callback exception detected, please run node with option \
         --force-node-api-uncaught-exceptions-policy=true to handle those exceptions properly.",
    )
}

/// `ThreadSafeFunction::Finalize` of node.
fn end_function(cx: &mut Cx<'_>, st: &AddonState, handle: u32) -> JsResult<()> {
    let side = st.threads.functions.borrow_mut().remove(&handle);
    let Some(side) = side else { return Ok(()) };
    st.life.remove_thread_fn(handle);
    let context = side.f.context.0;
    let rest = core::mem::take(&mut lock(&side.f.inner).queue);
    if let Some(f) = side.call {
        for Sent(data) in rest {
            let (env, func) = (core::ptr::null_mut(), core::ptr::null_mut());
            // SAFETY: as in `call`. Without an env the addon only frees the data.
            let _ = into_module(cx, side.env, |_| unsafe { f(env, func, context, data) });
        }
    }
    let ended = match side.finalizer {
        Some(f) => in_resource(cx, st, side.resource, |cx| {
            match refs::finalizer_in(cx, side.env, f, side.finalize_data, context)? {
                Some(e) => report(cx, side.env, e),
                None => Ok(()),
            }
        }),
        None => Ok(()),
    };
    end_resource(cx, st, side.resource);
    if let Some(g) = side.func {
        cx.drop_global(g);
    }
    let last = {
        let mut inner = lock(&side.f.inner);
        inner.state = Life::Closed;
        inner.threads == 0
    };
    if last {
        forget(side.id);
    }
    let users = side.env.users.get() - 1;
    side.env.users.set(users);
    if users == 0 && side.env.ended.get() {
        refs::end_env(cx, st, side.env);
    }
    ended
}

fn complete(cx: &mut Cx<'_>, st: &AddonState, id: SlabId, status: Status) -> JsResult<()> {
    let threads = &st.threads;
    threads.away.set(threads.away.get().saturating_sub(1));
    st.host.release();
    let (env, f, data, resource) = {
        let mut works = threads.works.borrow_mut();
        let Some(w) = works.get_mut(id) else {
            return Ok(());
        };
        // `complete` can queue it again, and mostly deletes it.
        w.queued = false;
        (w.env, w.complete, w.data, w.resource)
    };
    let mut ended = Ok(());
    if let Some(f) = f {
        ended = in_resource(cx, st, resource, |cx| {
            let top = st.handle_top(cx);
            // SAFETY: the function pointer that the addon gave with its data, on the thread of the env.
            let done = into_module(cx, env, |env| unsafe { f(env, status, data) });
            st.handle_cut(cx, top);
            match done?.1 {
                Some(e) => st.host.uncaught(cx, e),
                None => Ok(()),
            }
        });
    }
    let mut works = threads.works.borrow_mut();
    let gone = works.get(id).is_some_and(|w| w.deleted && !w.queued);
    if gone {
        works.remove(id);
    }
    drop(works);
    if gone {
        end_resource(cx, st, resource);
    }
    ended
}

// ---- the end of the runtime ---------------------------------------------------------------------

/// How long the end of a runtime sleeps before it looks at the thread-safe functions again.
const LOOK: Duration = Duration::from_millis(2);
/// The calls of one thread-safe function in one round of that end, as in a turn of node (`kMaxIterationCount`): threads
/// that call without a pause must not keep the runtime alive. The function takes no more calls after its hook.
const CALLS: usize = 999;

/// Waits for the work that the pool has, and runs each `complete`. JS does not run any more. The calls of thread-safe
/// functions go on meanwhile, as in the loop that node runs here: an `execute` can wait for room in the queue of one,
/// or for what its call does.
pub(crate) fn finish_works(cx: &mut Cx<'_>, st: &AddonState) {
    loop {
        let handles: Vec<u32> = st.threads.functions.borrow().keys().copied().collect();
        for handle in handles {
            for _ in 0..CALLS {
                let Some(job) = next_job(handle) else { break };
                let _ = run(cx, job);
            }
            // The event loop is no longer running here, so any TSFN whose handle was scheduled to close
            // (e.g. aborted after accepting an item, or closed right before shutdown) must be finalized
            // now to return queued items with NULL args before waiting on pool threads. `end_function`
            // removes `handle` from `functions` and `life.hooks`, so it runs at most once.
            let needs_end = st
                .threads
                .functions
                .borrow()
                .get(&handle)
                .is_some_and(|side| side.closes);
            if needs_end {
                let _ = end_function(cx, st, handle);
            }
        }
        if st.threads.away.get() == 0 {
            return;
        }
        let Some(done) = done_of(st) else { return };
        let list = lock(&done.list);
        let list = done.more.wait_timeout_while(list, LOOK, |l| l.is_empty());
        let next = list.unwrap_or_else(PoisonError::into_inner).0.pop_front();
        if let Some((work, status)) = next {
            let _ = complete(cx, st, work, status);
        }
    }
}

/// Waits until the pool has done all work of the runtime. No `complete` runs.
pub(crate) fn wait_for_works(st: &AddonState) {
    let Some(done) = done_of(st) else { return };
    let mut list = lock(&done.list);
    while list.len() < st.threads.away.get() {
        list = done.more.wait(list).unwrap_or_else(PoisonError::into_inner);
    }
}

fn done_of(st: &AddonState) -> Option<Arc<Done>> {
    let done = st.threads.done.borrow();
    done.as_ref().map(|(_, d)| Arc::clone(d))
}

/// The runtime went away: no thread-safe function of it takes a call any more, any already-accepted items
/// are returned through their custom `call_js_cb(NULL, NULL, context, data)` (with JS callbacks and
/// finalizers suppressed), and each record ends with its last thread.
pub(crate) fn close_functions(st: &AddonState) {
    st.js_allowed.set(false);
    let mut pending: Vec<(CallJs, Data, VecDeque<Sent<Data>>)> = Vec::new();
    for side in st.threads.functions.borrow().values() {
        let (rest, forget_id) = {
            let mut inner = lock(&side.f.inner);
            let was_open = inner.state != Life::Closed;
            inner.state = Life::Closed;
            let rest = core::mem::take(&mut inner.queue);
            let forget_id = was_open && inner.threads == 0;
            (rest, forget_id)
        };
        side.f.free.notify_all();
        if forget_id {
            forget(side.id);
        }
        if let Some(f) = side.call
            && !rest.is_empty()
        {
            pending.push((f, side.f.context.0, rest));
        }
    }
    for (f, context, rest) in pending {
        for Sent(data) in rest {
            crate::env::without_cx(|| {
                // SAFETY: `call_js_cb` given by the addon for this TSFN; NULL env/js_cb signals shutdown
                // so the addon can free `data` or unblock waiting producers without running JS.
                unsafe { f(core::ptr::null_mut(), core::ptr::null_mut(), context, data) }
            });
        }
    }
}

/// The cleanup hook of a thread-safe function: it takes no more calls. The function that ends it.
pub(crate) fn stop_function(st: &AddonState, handle: u32) {
    if let Some(side) = st.threads.functions.borrow().get(&handle) {
        lock(&side.f.inner).state = Life::Closing;
        side.f.free.notify_all();
    }
}

/// The end of the function that [`stop_function`] stopped.
pub(crate) fn finish_function(cx: &mut Cx<'_>, st: &AddonState, handle: u32) {
    let _ = end_function(cx, st, handle);
}

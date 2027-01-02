//! What a callback takes with it from the place that gave it, and what is there again while it runs: the context
//! of `AsyncLocalStorage` and the async ids (node's `AsyncWrap::MakeCallback` and `InternalCallbackScope`,
//! `src/api/callback.cc`).
//!
//! ```text
//!  let kept = scope::keep(cx, "TCPWRAP", resource)?;    a source of callbacks is made. undefined: nothing to keep
//!  scope::run(cx, kept, |cx| ..call the function..)?;   each time that it calls
//!  scope::over(cx, kept);                               it calls no more: the `destroy` hooks
//!
//!  scope::hold(cx, Held::Handle(id), "TCPWRAP", resource)?;     the same for a source that Rust knows by a number:
//!  scope::run_held(cx, Held::Handle(id), |cx| ..)?;             nothing to store
//!  scope::let_go(cx, Held::Handle(id));
//!
//!  let f = scope::bind(cx, "WRITEWRAP", f)?;                      one function: it runs in the context of now
//!  let f = scope::bind_once(cx, "WRITEWRAP", f)?;                 the same for a request: over after its one call
//! ```
//!
//! - `kept` is a JS value (undefined, or a record that no program gets): it stands in the JS object or record of the
//!   source, so the collector sees it.
//! - Promises, `await` and `queueMicrotask` need nothing: the engine takes the context with them (`Cx::async_context`).
//! - While no code has loaded `node:async_hooks` ([`State::is_on`]) there is no context and nobody reads an id: `keep`
//!   tests one field and makes nothing. A timer has ids all the same (`+timeout` is one): [`State::now`] has those of
//!   the timer that runs, for a callback that loads the module.
//! - After a throw at the top of a turn the context and the ids stay: an `uncaughtException` listener sees those of the
//!   callback that threw, as in node. [`clean`] comes before the ticks and jobs of the turn.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use ep9_vm::{Args, Cx, GlobalId, JsArray, JsResult, Local};

use super::Item;
use super::hooks::{self, Event};
use crate::node::crypto::calls;
use crate::node::crypto::data::Data;
use crate::node::shared;
use crate::state::{self, Shared};

thread_local! {
    /// A runtime of this thread has loaded the module: the first test of the ways that each tick, job and turn takes.
    static LOADED: Cell<bool> = const { Cell::new(false) };
}

/// Whether [`State::is_on`] can be true. The usual world: false.
#[inline(always)]
pub(crate) fn may_be_on() -> bool {
    LOADED.get()
}

/// The id of a resource, and the id of the one that made it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ids {
    pub(crate) id: f64,
    pub(crate) trigger: f64,
}

impl Ids {
    const NONE: Ids = Ids {
        id: 0.0,
        trigger: 0.0,
    };
}

/// What Rust knows of the async ids and hooks of a runtime (`Shared::hooks`; node's `Environment::AsyncHooks`).
pub(crate) struct State {
    /// The last id given out. The main script has 1.
    last: Cell<f64>,
    /// The ids of the code that runs, and those below.
    now: Cell<Ids>,
    stack: RefCell<Vec<Ids>>,
    /// The record of `node:async_hooks` ([`Item`]), once a program loaded it.
    record: Cell<Option<GlobalId>>,
    pub(crate) counts: hooks::Counts,
    /// The lists of `v8.promiseHooks`, while one has a hook.
    pub(super) program: Cell<Option<GlobalId>>,
    /// What the sources of [`hold`] keep: each a root of a record of [`keep`].
    held: RefCell<HashMap<Held, GlobalId>>,
    /// How often `AsyncLocalStorage.prototype.disable` changed a frame in its place.
    pub(super) disabled: Cell<u32>,
    /// The runtime makes a source of its own that no program is to see ([`quiet`]).
    quiet: Cell<bool>,
}

impl Default for State {
    fn default() -> State {
        State {
            last: Cell::new(1.0),
            now: Cell::new(Ids::NONE),
            stack: RefCell::default(),
            record: Cell::new(None),
            counts: hooks::Counts::default(),
            program: Cell::new(None),
            held: RefCell::default(),
            disabled: Cell::new(0),
            quiet: Cell::new(false),
        }
    }
}

impl State {
    /// `newAsyncId()`.
    pub(crate) fn next_id(&self) -> f64 {
        let id = self.last.get() + 1.0;
        self.last.set(id);
        id
    }

    /// `executionAsyncId()` and `triggerAsyncId()`.
    pub(crate) fn now(&self) -> Ids {
        self.now.get()
    }

    /// The ids of a new resource that the code of now makes.
    pub(crate) fn next(&self) -> Ids {
        if self.quiet.get() {
            return Ids::NONE;
        }
        let trigger = self.now.get().id;
        let id = self.next_id();
        Ids { id, trigger }
    }

    /// The count of scopes that are open.
    pub(super) fn depth(&self) -> usize {
        self.stack.borrow().len()
    }

    fn push(&self, ids: Ids) {
        self.stack.borrow_mut().push(self.now.replace(ids));
    }

    fn pop(&self) {
        let below = self.stack.borrow_mut().pop();
        self.now.set(below.unwrap_or(Ids::NONE));
    }

    /// The module is loaded: the code of now is in a scope from here on.
    pub(super) fn set_record(&self, record: GlobalId) {
        LOADED.set(true);
        self.record.set(Some(record));
        if self.depth() == 0 && self.now.get() != Ids::NONE {
            self.push(self.now.replace(Ids::NONE));
        }
    }

    /// A program has loaded `node:async_hooks`: there can be a context, and ids and hooks count.
    #[inline]
    pub(crate) fn is_on(&self) -> bool {
        self.record.get().is_some()
    }

    /// The record of `node:async_hooks`: `None` while no code has loaded it.
    #[inline]
    pub(super) fn record<'s>(&self, cx: &Cx<'s>) -> Option<Data<'s>> {
        self.record
            .get()
            .and_then(|g| cx.global_value(g))
            .and_then(Data::from)
    }

    /// The ids of the main script, whose scope is open from the start of a CommonJS entry to its end ([`leave_main`]).
    pub(crate) fn enter_main(&self) {
        let main = Ids {
            id: 1.0,
            trigger: 0.0,
        };
        match self.is_on() {
            true => self.push(main),
            false => self.now.set(main),
        }
    }
}

/// The items of the record that [`keep`] makes: the context, the id, the id of the maker, the resource. The one of
/// [`wrap`] has the entry behind them.
const KEPT: usize = 4;
const ID: u64 = 1;

/// What a callback keeps, read.
#[derive(Clone, Copy)]
pub(crate) struct KeptScope<'s> {
    /// The context: an object or undefined.
    pub(crate) frame: Local<'s>,
    pub(crate) ids: Ids,
    /// What `executionAsyncResource()` gives. undefined: a new object at the first call.
    pub(crate) resource: Local<'s>,
}

impl<'s> KeptScope<'s> {
    /// Of 4 values, not of an array: a timer that calls back has them in registers, and one that goes through
    /// memory waits for its own stores.
    #[inline(always)]
    pub(crate) fn new(
        frame: Local<'s>,
        id: Local<'s>,
        trigger: Local<'s>,
        resource: Local<'s>,
    ) -> KeptScope<'s> {
        KeptScope {
            frame: match frame.is_object() {
                true => frame,
                false => Local::undefined(),
            },
            ids: Ids {
                id: id.as_number().unwrap_or(0.0),
                trigger: trigger.as_number().unwrap_or(0.0),
            },
            resource,
        }
    }

    /// No context, no ids.
    fn none() -> KeptScope<'s> {
        let none = Local::undefined();
        KeptScope::new(none, none, none, none)
    }

    /// The record of [`keep`], read; `None` for undefined.
    fn read(cx: &Cx<'s>, record: Local<'s>) -> Option<KeptScope<'s>> {
        let mut items = [Local::undefined(); KEPT];
        let whole = record.is_object() && cx.dense_items(record, 0, &mut items) == KEPT;
        let [frame, id, trigger, resource] = items;
        whole.then(|| KeptScope::new(frame, id, trigger, resource))
    }
}

/// What a new callback of the kind `kind` (node's name of the resource) takes with it, for [`run`]: the context of now
/// and new ids. undefined if there is nothing to keep. `resource` is the object that a hook gets, or undefined. The
/// `init` hooks run.
#[inline]
pub(crate) fn keep<'s>(cx: &mut Cx<'s>, kind: &str, resource: Local<'s>) -> JsResult<Local<'s>> {
    if !must_keep() {
        return Ok(Local::undefined());
    }
    keep_of(cx, kind, resource, true)
}

/// [`keep`]; without `strong` the record does not hold `resource`, and the call that opens it gets it again.
pub(crate) fn keep_of<'s>(
    cx: &mut Cx<'s>,
    kind: &str,
    resource: Local<'s>,
    strong: bool,
) -> JsResult<Local<'s>> {
    if !must_keep() {
        return Ok(Local::undefined());
    }
    let rt = shared(cx)?;
    let mut items = new_items(cx, &rt, kind, resource)?;
    if !strong {
        items[KEPT - 1] = Local::undefined();
    }
    Ok(cx.new_record(&items).into())
}

/// The start of [`run`] for code that no closure can hold (`napi_open_callback_scope`). `resource`: the object for
/// `executionAsyncResource()`, if the record has none. Gives what [`close`] puts back; `None`: no program asks.
#[cfg(feature = "napi")]
pub(crate) fn open<'s>(
    cx: &mut Cx<'s>,
    kept: Local<'s>,
    resource: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    if !may_be_on() {
        return Ok(None);
    }
    let rt = shared(cx)?;
    if !rt.hooks.is_on() {
        return Ok(None);
    }
    let mut kept = KeptScope::read(cx, kept).unwrap_or_else(KeptScope::none);
    if kept.resource.is_undefined() {
        kept.resource = resource;
    }
    enter(cx, &rt, &kept).map(Some)
}

/// The end of what [`open`] began. `threw`: with no `after` hooks, and no code runs.
#[cfg(feature = "napi")]
pub(crate) fn close<'s>(cx: &mut Cx<'s>, prior: Local<'s>, threw: bool) -> JsResult<()> {
    let rt = shared(cx)?;
    if !threw {
        return leave(cx, &rt, prior);
    }
    cx.swap_async_context(prior);
    drop_top(cx, &rt)
}

/// `entry`, an Array `[fn, ...args]`, with what it takes with it: itself, or a record that [`unwrap`] opens.
#[inline]
pub(crate) fn wrap<'s>(
    cx: &mut Cx<'s>,
    kind: &str,
    entry: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsArray>> {
    match must_keep() {
        true => wrap_on(cx, kind, entry),
        false => Ok(entry),
    }
}

#[inline(never)]
fn wrap_on<'s>(
    cx: &mut Cx<'s>,
    kind: &str,
    entry: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsArray>> {
    let rt = shared(cx)?;
    let resource = match rt.hooks.counts.has(Event::Init) && kind == "TickObject" {
        true => hooks::tick_object(cx, entry)?,
        false => Local::undefined(),
    };
    let [frame, id, trigger, resource] = new_items(cx, &rt, kind, resource)?;
    Ok(cx.new_record(&[frame, id, trigger, resource, entry.into()]))
}

/// The two parts of a record of [`wrap`]; `None` for any other value. (A plain entry has a function in front.)
#[inline]
pub(crate) fn unwrap<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> Option<(KeptScope<'s>, Local<'s>)> {
    match may_be_on() {
        true => unwrap_on(cx, v),
        false => None,
    }
}

#[inline(never)]
fn unwrap_on<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> Option<(KeptScope<'s>, Local<'s>)> {
    if !state::with_current(|rt| rt.hooks.is_on())? {
        return None;
    }
    let mut items = [Local::undefined(); KEPT + 1];
    let whole = v.is_object()
        && cx.array_length(v) == Some(items.len() as u64)
        && cx.dense_items(v, 0, &mut items) == items.len();
    let [frame, id, trigger, resource, entry] = items;
    if !whole || frame.is_callable() || entry.as_array().is_none() {
        return None;
    }
    Some((KeptScope::new(frame, id, trigger, resource), entry))
}

#[inline]
fn must_keep() -> bool {
    may_be_on() && keeps()
}

#[inline(never)]
fn keeps() -> bool {
    state::with_current(|rt| rt.hooks.is_on() && !rt.hooks.quiet.get()).unwrap_or(false)
}

fn new_items<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    kind: &str,
    mut resource: Local<'s>,
) -> JsResult<[Local<'s>; KEPT]> {
    let ids = rt.hooks.next();
    let frame = cx.async_context();
    if rt.hooks.counts.has(Event::Init) {
        if resource.is_undefined() {
            resource = cx.new_object().into();
        }
        hooks::init(cx, rt, ids, kind, resource, false)?;
    }
    let (id, trigger) = (Local::number(ids.id), Local::number(ids.trigger));
    Ok([frame, id, trigger, resource])
}

/// Runs `f` with what [`keep`] gave. The hooks `before` and `after` run around it. A throw at the top of a turn leaves
/// the context for the listener that gets the error (module docs); one inside of other code does not.
pub(crate) fn run<'s, T>(
    cx: &mut Cx<'s>,
    kept: Local<'s>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<T>,
) -> JsResult<T> {
    let kept = match KeptScope::read(cx, kept) {
        Some(kept) => kept,
        None if cx.async_context().is_undefined() => return f(cx),
        None => KeptScope::none(),
    };
    let rt = shared(cx)?;
    run_kept(cx, &rt, &kept, f)
}

/// [`run`] for a source that has the parts in fields of its own (a timer, an entry of [`wrap`]).
#[inline]
pub(crate) fn run_kept<'s, T>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    kept: &KeptScope<'s>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<T>,
) -> JsResult<T> {
    // (no module: the ids are there for one that `f` loads)
    let (depth, prior) = match rt.hooks.is_on() {
        true => (rt.hooks.depth(), enter(cx, rt, kept)?),
        false => {
            rt.hooks.now.set(kept.ids);
            (0, Local::undefined())
        }
    };
    let out = f(cx);
    if !rt.hooks.is_on() && out.is_ok() {
        rt.hooks.now.set(Ids::NONE);
        return out;
    }
    match out {
        Ok(v) => {
            leave(cx, rt, prior)?;
            Ok(v)
        }
        Err(t) if depth == 0 => Err(t),
        Err(t) => {
            let at = cx.thrown_at();
            let e = cx.catch_exception(t)?;
            leave(cx, rt, prior)?;
            Err(cx.throw_again(e, at))
        }
    }
}

/// The start of a callback: its context, its ids, the `before` hooks. Gives the context to put back with [`leave`].
pub(crate) fn enter<'s>(cx: &mut Cx<'s>, rt: &Shared, kept: &KeptScope<'s>) -> JsResult<Local<'s>> {
    let prior = cx.swap_async_context(kept.frame);
    push(cx, rt, kept.ids, kept.resource)?;
    Ok(prior)
}

/// The end of a callback that did not throw.
pub(crate) fn leave<'s>(cx: &mut Cx<'s>, rt: &Shared, prior: Local<'s>) -> JsResult<()> {
    pop(cx, rt)?;
    cx.swap_async_context(prior);
    Ok(())
}

/// The list of the resources of the open scopes, the outermost first.
fn resources<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Data<'s>> {
    match Data::from(d.item(cx, Item::Resources)) {
        Some(list) => Ok(list),
        None => Err(calls::type_error(cx, "ep9_rt: async_hooks has no list")),
    }
}

/// `emitBefore(asyncId, triggerAsyncId, resource)`.
pub(super) fn push<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    ids: Ids,
    resource: Local<'s>,
) -> JsResult<()> {
    push_of(cx, rt, ids, resource, false)
}

/// [`push`]; `of_promise`: the resource is a promise.
pub(super) fn push_of<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    ids: Ids,
    resource: Local<'s>,
    of_promise: bool,
) -> JsResult<()> {
    rt.hooks.push(ids);
    let Some(d) = rt.hooks.record(cx) else {
        return Ok(());
    };
    let at = rt.hooks.depth() as u64 - 1;
    resources(cx, d)?.put(cx, at, resource)?;
    if rt.hooks.counts.has(Event::Before) && ids.id != 0.0 {
        hooks::emit(cx, rt, Event::Before, ids.id, of_promise)?;
    }
    Ok(())
}

/// `emitAfter(asyncId)`.
pub(super) fn pop(cx: &mut Cx<'_>, rt: &Shared) -> JsResult<()> {
    let id = rt.hooks.now().id;
    if rt.hooks.counts.has(Event::After) && id != 0.0 {
        hooks::emit(cx, rt, Event::After, id, false)?;
    }
    drop_top(cx, rt)
}

/// `popAsyncContext(asyncId)`.
pub(super) fn drop_top(cx: &mut Cx<'_>, rt: &Shared) -> JsResult<()> {
    rt.hooks.pop();
    if let Some(d) = rt.hooks.record(cx) {
        let at = rt.hooks.depth() as u64;
        resources(cx, d)?.put(cx, at, Local::undefined())?;
    }
    Ok(())
}

/// A source of callbacks that Rust knows by a number.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Held {
    /// A handle of the loop (`Loop::open_handle`): a child process, a port, a worker, a signal.
    Handle(u32),
    /// A standard stream (`node/stdio.rs`).
    Stream(u32),
    /// A socket or a server of `node:net` (`node/net/handle.rs`).
    Socket(u32),
    /// The connect of such a socket: its request has a context of its own.
    Connect(u32),
}

/// [`keep`] for `source`, until [`let_go`].
pub(crate) fn hold<'s>(
    cx: &mut Cx<'s>,
    source: Held,
    kind: &str,
    resource: impl Into<Local<'s>>,
) -> JsResult<()> {
    let kept = keep(cx, kind, resource.into())?;
    if kept.is_undefined() {
        return Ok(());
    }
    let root = cx.new_global(kept);
    let old = shared(cx)?.hooks.held.borrow_mut().insert(source, root);
    if let Some(old) = old {
        cx.drop_global(old);
    }
    Ok(())
}

/// [`run`] for `source`: plain if it holds nothing.
pub(crate) fn run_held<'s, T>(
    cx: &mut Cx<'s>,
    source: Held,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<T>,
) -> JsResult<T> {
    let root = state::with_current(|rt| rt.hooks.held.borrow().get(&source).copied()).flatten();
    let kept = root.and_then(|root| cx.global_value(root));
    run(cx, kept.unwrap_or(Local::undefined()), f)
}

/// The source calls no more ([`over`]). It may run now.
pub(crate) fn let_go(cx: &mut Cx<'_>, source: Held) {
    let root = state::with_current(|rt| rt.hooks.held.borrow_mut().remove(&source)).flatten();
    if let Some(root) = root {
        if let Some(kept) = cx.global_value(root) {
            over(cx, kept);
        }
        cx.drop_global(root);
    }
}

/// `f`, or a function that runs `f` with its `this` and its arguments in the context of now (node's
/// `bindAsyncResource`).
pub(crate) fn bind<'s>(cx: &mut Cx<'s>, kind: &str, f: Local<'s>) -> JsResult<Local<'s>> {
    let kept = keep(cx, kind, Local::undefined())?;
    if kept.is_undefined() {
        return Ok(f);
    }
    let parts = cx.new_record(&[kept, f]);
    let bound = cx.new_builtin_closure(run_bound, "", 0, parts);
    let rt = shared(cx)?;
    if rt.hooks.counts.has(Event::Destroy)
        && let Some(d) = rt.hooks.record(cx)
        && let Some(id) = KeptScope::read(cx, kept).map(|kept| kept.ids.id)
    {
        hooks::watch(cx, d, bound.into(), id, Local::undefined())?;
    }
    Ok(bound.into())
}

fn run_bound<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Data::of(cx, &args)?;
    let (kept, f) = (parts.item(cx, 0_u64), parts.item(cx, 1_u64));
    run(cx, kept, |cx| cx.call_args(f, this, args.rest(0)))
}

/// [`bind`] for the callback of a request, which is called once: then the request is over ([`over`]).
pub(crate) fn bind_once<'s>(cx: &mut Cx<'s>, kind: &str, f: Local<'s>) -> JsResult<Local<'s>> {
    let kept = keep(cx, kind, Local::undefined())?;
    if kept.is_undefined() {
        return Ok(f);
    }
    let parts = cx.new_record(&[kept, f]);
    Ok(cx.new_builtin_closure(run_once, "", 0, parts).into())
}

fn run_once<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let kept = Data::of(cx, &args)?.item(cx, 0_u64);
    let out = run_bound(cx, this, args, new_target);
    over(cx, kept);
    out
}

/// Runs `f`, which makes a timer or an operation that is a part of another source (the polls of `fs.watchFile`): it gets
/// no context and no ids, and no hook hears of it.
pub(crate) fn quiet<'s, T>(
    cx: &mut Cx<'s>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<T>,
) -> JsResult<T> {
    let before = shared(cx)?.hooks.quiet.replace(true);
    let out = f(cx);
    if let Some(rt) = state::current() {
        rt.hooks.quiet.set(before);
    }
    out
}

/// The `init` hooks for a resource that has its ids and its context in fields of its own (a timer).
pub(crate) fn made<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    ids: Ids,
    kind: &str,
    resource: Local<'s>,
) -> JsResult<()> {
    match rt.hooks.counts.has(Event::Init) && ids != Ids::NONE {
        true => hooks::init(cx, rt, ids, kind, resource, false),
        false => Ok(()),
    }
}

/// [`over`] for such a resource.
pub(crate) fn gone(cx: &mut Cx<'_>, rt: &Shared, id: f64) {
    if rt.hooks.counts.has(Event::Destroy) {
        hooks::destroy(cx, rt, id);
    }
}

/// The source of `kept` calls no more: the `destroy` hooks run in the CHECK phase of the loop.
pub(crate) fn over<'s>(cx: &mut Cx<'s>, kept: Local<'s>) {
    if let Some(rt) = state::current()
        && rt.hooks.counts.has(Event::Destroy)
        && let Some(record) = kept.as_object()
        && let Some(id) = cx.dense_element(record, ID)
    {
        hooks::destroy(cx, &rt, id.as_number().unwrap_or(0.0));
    }
}

/// The end of the main script that did not throw, if it loaded no module that asks.
pub(crate) fn leave_main() {
    state::with_current(|rt| {
        if !rt.hooks.is_on() {
            rt.hooks.now.set(Ids::NONE);
        }
    });
}

/// The context and the ids of a turn go: its ticks and jobs start with none.
#[inline]
pub(crate) fn clean(cx: &mut Cx<'_>, rt: &Shared) {
    if !cx.async_context().is_undefined() {
        cx.swap_async_context(Local::undefined());
    }
    rt.hooks.now.set(Ids::NONE);
    if rt.hooks.is_on() {
        rt.hooks.stack.borrow_mut().clear();
    }
}

/// An `uncaughtException` listener took the error of a callback: its `after` hooks run (node's
/// `onGlobalUncaughtException`), and its context goes.
#[cold]
pub(crate) fn after_caught(cx: &mut Cx<'_>) -> JsResult<()> {
    let Some(rt) = state::current() else {
        return Ok(());
    };
    if rt.hooks.counts.has(Event::After) {
        while rt.hooks.depth() != 0 {
            pop(cx, &rt)?;
        }
    }
    clean(cx, &rt);
    Ok(())
}

/// `executionAsyncResource()`.
pub(super) fn resource<'s>(cx: &mut Cx<'s>, rt: &Shared, d: Data<'s>) -> JsResult<Local<'s>> {
    let depth = rt.hooks.depth() as u64;
    if depth == 0 {
        return Ok(d.item(cx, Item::TopResource));
    }
    let list = resources(cx, d)?;
    let own = list.item(cx, depth - 1);
    if !own.is_undefined() {
        return Ok(own);
    }
    // (a callback that was made before the module was loaded, or whose source has no object to show)
    let own = match rt.hooks.now().id == 1.0 {
        true => d.item(cx, Item::TopResource),
        false => cx.new_object().into(),
    };
    list.put(cx, depth - 1, own)?;
    Ok(own)
}

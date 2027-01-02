//! `createHook`, and the calls of its functions (node's `lib/internal/async_hooks.js`).
//!
//! ```text
//!  init             when a resource is made     scope.rs, resource.rs, node/timers.rs
//!  before, after    around each callback        scope.rs
//!  destroy          the ids wait in a list; it is emptied before the next immediate runs, or in the CHECK phase
//!  promiseResolve   promises only
//! ```
//!
//! Promises: `enable` sets the promise hook of the engine ([`on_promise`]), which gives each promise its ids at its first
//! event. A program without a hook has none, and nothing of a promise costs more.
//!
//! While functions of hooks run, a hook that comes or goes changes a copy of the list, which takes the place of the list
//! after them. An error of a hook ends the process, as in node.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::{Cell, RefCell};

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, PromiseEvent};

use super::scope::{self, Ids};
use super::{Data, FILE, Item, calls, proto_for};
use crate::node::errors::{self, Code, validate};
use crate::node::{get, inspect, shared, sys};
use crate::state::Shared;

/// The functions of a hook, in node's order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Event {
    Init,
    Before,
    After,
    Destroy,
    PromiseResolve,
}

const EVENTS: [(Event, Item, &str); 5] = [
    (Event::Init, Item::Init, "init"),
    (Event::Before, Item::Before, "before"),
    (Event::After, Item::After, "after"),
    (Event::Destroy, Item::Destroy, "destroy"),
    (
        Event::PromiseResolve,
        Item::PromiseResolve,
        "promiseResolve",
    ),
];

/// How many functions the hooks that are on have for each event; the calls that are open; the ids whose `destroy` waits.
#[derive(Default)]
pub(crate) struct Counts {
    now: Cell<[u32; EVENTS.len()]>,
    /// The counts of `Item::NextHooks`.
    next: Cell<[u32; EVENTS.len()]>,
    open: Cell<u32>,
    dead: RefCell<Vec<f64>>,
    /// The immediate that empties `dead`.
    turn: Cell<u32>,
    /// `wantPromiseHook`: a hook that hears of promises was turned on, and not all hooks are off.
    promises: Cell<bool>,
    /// The promise hook of the engine is on for the hooks of this file.
    listens: Cell<bool>,
    /// Whether a new promise gets its ids at once, and whether the collector tells of its end: what the hooks wanted at
    /// the last `updatePromiseHookMode()`.
    of_new: Cell<[bool; 2]>,
}

/// node calls the `destroy` hooks in a job if so many ids wait: a long loop with no turn would keep all of them.
const MANY_DEAD: usize = 16384;

impl Counts {
    #[inline]
    pub(crate) fn has(&self, event: Event) -> bool {
        self.now.get().get(event as usize).is_some_and(|&n| n != 0)
    }

    /// An id waits for its `destroy` hooks.
    pub(crate) fn waits(&self) -> bool {
        !self.dead.borrow().is_empty()
    }

    /// The immediate `id` of the loop is the one for [`run_destroyed`].
    pub(crate) fn takes(&self, id: u32) -> bool {
        id != 0 && self.turn.get() == id
    }
}

fn class(t: &mut HostTable) {
    t.file(FILE);
    t.class("AsyncHook", 1, new_hook);
    t.method("enable", 0, enable);
    t.method("disable", 0, disable);
}

pub(super) fn make<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let class = cx.new_host_class(class, d.value(), None)?;
    d.put(cx, Item::AsyncHook, class)?;
    let freed = calls::closure(cx, freed, "", 1, d.value());
    let proto = cx.intrinsic(IntrinsicId::FinalizationRegistryPrototype);
    let registry = cx.new_finalization_registry(proto, freed);
    d.put(cx, Item::Registry, registry)
}

// ---- class AsyncHook -----------------------------------------------------------------------------

pub(super) fn create_hook<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let class = d.item(cx, Item::AsyncHook);
    calls::construct(cx, class, &[args.get(0)])
}

fn new_hook<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let proto = proto_for(cx, new_target, "AsyncHook")?;
    let given = args.get(0);
    if given.is_undefined_or_null() {
        let (what, is) = match given.is_null() {
            true => ("object null", "null"),
            false => ("undefined", "undefined"),
        };
        let text = format!("Cannot destructure property 'init' of '{what}' as it is {is}.");
        return Err(calls::type_error(cx, &text));
    }
    let mut functions = [Local::undefined(); EVENTS.len()];
    for (f, (_, _, name)) in functions.iter_mut().zip(EVENTS) {
        *f = calls::read(cx, given, name)?;
    }
    let track = calls::read(cx, given, "trackPromises")?;
    for (f, (_, _, name)) in functions.iter().zip(EVENTS) {
        if !f.is_undefined() && !f.is_callable() {
            let what = format!("hook.{name}");
            return Err(errors::throw_with(cx, Code::AsyncCallback, &[&what]));
        }
    }
    if !track.is_undefined() {
        validate::boolean(cx, track, "trackPromises".into())?;
    }
    let o = cx.new_object_with_proto(proto);
    for (f, (_, item, _)) in functions.iter().zip(EVENTS) {
        let key = d.key(cx, item)?;
        cx.write_prop(o.into(), key, *f)?;
    }
    let none = track.as_bool() == Some(false);
    if none && functions.last().is_some_and(|f| f.is_callable()) {
        let why = "must not be false when promiseResolve is enabled";
        return Err(errors::invalid_arg_value(
            cx,
            &"trackPromises".into(),
            track,
            &why.into(),
        ));
    }
    let key = d.key(cx, Item::NoPromiseHook)?;
    cx.write_prop(o.into(), key, Local::boolean(none))?;
    Ok(o.into())
}

/// `getHookArrays()`: the list that `enable` and `disable` change, and if it is the next one.
fn list_to_change<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    d: Data<'s>,
) -> JsResult<(Local<'s, JsArray>, bool)> {
    let counts = &rt.hooks.counts;
    let now = list(cx, d, Item::Hooks)?;
    if counts.open.get() == 0 {
        return Ok((now, false));
    }
    if let Some(next) = d.item(cx, Item::NextHooks).as_array() {
        return Ok((next, true));
    }
    let next = cx.new_record(&[]);
    for i in 0..cx.array_length(now).unwrap_or(0) {
        let hook = cx.dense_element(now, i).unwrap_or(Local::undefined());
        cx.create_data_property_index_or_throw(next, i, hook)?;
    }
    d.put(cx, Item::NextHooks, next)?;
    counts.next.set(counts.now.get());
    Ok((next, true))
}

fn list<'s>(cx: &mut Cx<'s>, d: Data<'s>, item: Item) -> JsResult<Local<'s, JsArray>> {
    match d.item(cx, item).as_array() {
        Some(list) => Ok(list),
        None => Err(calls::type_error(cx, "ep9_rt: async_hooks has no list")),
    }
}

fn find<'s>(cx: &Cx<'s>, list: Local<'s, JsArray>, hook: Local<'s>) -> Option<u64> {
    let n = cx.array_length(list).unwrap_or(0);
    (0..n).find(|&i| {
        cx.dense_element(list, i)
            .is_some_and(|h| h.is_same_bits(&hook))
    })
}

/// Counts the functions of `hook` in or out.
fn count<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    d: Data<'s>,
    hook: Local<'s>,
    next: bool,
    come: bool,
) -> JsResult<()> {
    let mut has = [false; EVENTS.len()];
    for (has, (_, item, _)) in has.iter_mut().zip(EVENTS) {
        let key = d.key(cx, item)?;
        let f = cx.read_prop(hook, key)?;
        *has = cx.to_boolean(f);
    }
    let counts = &rt.hooks.counts;
    let cell = if next { &counts.next } else { &counts.now };
    let mut all = cell.get();
    for (n, has) in all.iter_mut().zip(has) {
        let by = u32::from(has);
        *n = match come {
            true => n.wrapping_add(by),
            false => n.saturating_sub(by),
        };
    }
    cell.set(all);
    Ok(())
}

fn enable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, rt) = (Data::of(cx, &args)?, shared(cx)?);
    let (list, next) = list_to_change(cx, &rt, d)?;
    if find(cx, list, this).is_some() {
        return Ok(this);
    }
    count(cx, &rt, d, this, next, true)?;
    let end = cx.array_length(list).unwrap_or(0);
    cx.create_data_property_index_or_throw(list, end, this)?;
    let key = d.key(cx, Item::NoPromiseHook)?;
    let none = cx.read_prop(this, key)?;
    if !cx.to_boolean(none) {
        let counts = &rt.hooks.counts;
        counts.promises.set(true);
        let destroy = counts.has(Event::Destroy);
        counts
            .of_new
            .set([counts.has(Event::Init) || destroy, destroy]);
        counts.listens.set(true);
        cx.set_promise_hook(Some(promise_hook));
    }
    Ok(this)
}

fn disable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, rt) = (Data::of(cx, &args)?, shared(cx)?);
    let (list, next) = list_to_change(cx, &rt, d)?;
    let Some(at) = find(cx, list, this) else {
        return Ok(this);
    };
    let counts = &rt.hooks.counts;
    let had = if next { &counts.next } else { &counts.now }.get() != [0; EVENTS.len()];
    count(cx, &rt, d, this, next, false)?;
    let end = cx.array_length(list).unwrap_or(0);
    for i in at + 1..end {
        let hook = cx.dense_element(list, i).unwrap_or(Local::undefined());
        cx.set_dense_item(list, i - 1, hook);
    }
    cx.set(list, "length", Local::number((end - 1) as f64), true)?;
    let counts = &rt.hooks.counts;
    let left = if next { &counts.next } else { &counts.now }.get();
    if had && left == [0; EVENTS.len()] {
        // Later: the job of a promise may run now, and its end is to be heard.
        counts.promises.set(false);
        let job = cx.new_builtin_closure(stop_promise_hook, "", 0, Local::undefined());
        cx.enqueue_job(job, Local::undefined())?;
    }
    Ok(this)
}

/// `disablePromiseHookIfNecessary()`.
fn stop_promise_hook<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    if !rt.hooks.counts.promises.get() {
        rt.hooks.counts.listens.set(false);
        if rt.hooks.program.get().is_none() {
            cx.set_promise_hook(None);
        }
    }
    Ok(Local::undefined())
}

/// `v8.promiseHooks`: the events of promises go to `lists` too; `None`: no list has a hook.
pub(in crate::node) fn tell_program<'s>(cx: &mut Cx<'s>, lists: Option<Local<'s>>) -> JsResult<()> {
    let rt = shared(cx)?;
    if let Some(old) = rt.hooks.program.take() {
        cx.drop_global(old);
    }
    if let Some(lists) = lists {
        rt.hooks.program.set(Some(cx.new_global(lists)));
    }
    let on = lists.is_some() || rt.hooks.counts.listens.get();
    cx.set_promise_hook(on.then_some(promise_hook as ep9_vm::PromiseHook));
    Ok(())
}

// ---- the calls -----------------------------------------------------------------------------------

/// The `init` hooks for a new resource (`emitInitNative`).
pub(super) fn init<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    ids: Ids,
    kind: &str,
    resource: Local<'s>,
    of_promise: bool,
) -> JsResult<()> {
    let kind = cx.new_string(kind)?;
    let args = [
        Local::number(ids.id),
        kind.into(),
        Local::number(ids.trigger),
        resource,
    ];
    call_all(cx, rt, Event::Init, &args, of_promise)
}

/// The hooks of another event for the resource `id` (`emitHook`).
pub(super) fn emit(
    cx: &mut Cx<'_>,
    rt: &Shared,
    event: Event,
    id: f64,
    of_promise: bool,
) -> JsResult<()> {
    call_all(cx, rt, event, &[Local::number(id)], of_promise)
}

fn call_all<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    event: Event,
    args: &[Local<'s>],
    of_promise: bool,
) -> JsResult<()> {
    let Some(d) = rt.hooks.record(cx) else {
        return Ok(());
    };
    let open = &rt.hooks.counts.open;
    open.set(open.get() + 1);
    let ran = call_each(cx, d, event, args, of_promise);
    open.set(open.get() - 1);
    if let Err(t) = ran {
        let e = cx.catch_exception(t)?;
        let ended = fatal(cx, d, e);
        if ended.is_err() {
            // (the process ends, but a promise hook can hear of more before the next poll)
            rt.hooks.counts.now.set(Default::default());
            rt.hooks.counts.next.set(Default::default());
        }
        return ended;
    }
    if open.get() == 0 && !d.item(cx, Item::NextHooks).is_undefined() {
        let next = d.item(cx, Item::NextHooks);
        d.put(cx, Item::Hooks, next)?;
        d.put(cx, Item::NextHooks, Local::undefined())?;
        rt.hooks.counts.now.set(rt.hooks.counts.next.get());
    }
    Ok(())
}

fn call_each<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    event: Event,
    args: &[Local<'s>],
    of_promise: bool,
) -> JsResult<()> {
    let hooks = list(cx, d, Item::Hooks)?;
    let item = EVENTS
        .iter()
        .find(|(e, ..)| *e == event)
        .map_or(Item::Init, |(_, item, _)| *item);
    let key = d.key(cx, item)?;
    let mut i = 0;
    while let Some(hook) = cx.dense_element(hooks, i) {
        i += 1;
        let f = cx.read_prop(hook, key)?;
        if !f.is_callable() {
            continue;
        }
        if of_promise {
            let none = d.key(cx, Item::NoPromiseHook)?;
            let none = cx.read_prop(hook, none)?;
            if cx.to_boolean(none) {
                continue;
            }
        }
        cx.call(f, hook, args)?;
    }
    Ok(())
}

/// `fatalError(e)`: the stack of the error of a hook goes to stderr, and the process ends with 1.
#[cold]
fn fatal<'s>(cx: &mut Cx<'s>, d: Data<'s>, e: Local<'s>) -> JsResult<()> {
    let mut stack = Local::undefined();
    if !e.is_undefined_or_null() {
        stack = calls::read(cx, e, "stack")?;
    }
    let text = match stack.is_string() {
        true => cx.to_rust_string(stack)?,
        false => {
            let shown = inspect::inspect(cx, e, 2)?;
            format!("Error: {shown}")
        }
    };
    sys::raw_debug_line(cx, &text)?;
    let Some(k) = d.item(cx, Item::Keep).as_object() else {
        return Ok(());
    };
    let process = get(cx, k, "node:process")?;
    let exit = calls::read(cx, process, "exit")?;
    calls::call_as(cx, exit, process, "process.exit", &[Local::int32(1)])?;
    Ok(())
}

/// The resource of a tick for a hook, from its entry `[fn, ...args]`: `{ callback, args }`.
pub(super) fn tick_object<'s>(cx: &mut Cx<'s>, entry: Local<'s, JsArray>) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    let callback = cx.dense_element(entry, 0).unwrap_or(Local::undefined());
    cx.create_data_property_or_throw(o, "callback", callback)?;
    let n = cx.array_length(entry).unwrap_or(0);
    let mut args = Local::undefined();
    if n > 1 {
        let list = cx.new_array();
        for i in 1..n {
            let v = cx.dense_element(entry, i).unwrap_or(Local::undefined());
            cx.create_data_property_index_or_throw(list, i - 1, v)?;
        }
        args = list.into();
    }
    cx.create_data_property_or_throw(o, "args", args)?;
    Ok(o.into())
}

// ---- promises ------------------------------------------------------------------------------------

fn promise_hook<'s>(
    cx: &mut Cx<'s>,
    event: PromiseEvent,
    p: Local<'s, JsObject>,
    parent: Local<'s>,
) {
    if let Some(rt) = crate::state::current()
        && let Some(lists) = rt.hooks.program.get()
        && let Some(lists) = cx.global_value(lists)
    {
        if let Err(t) = crate::node::v8::tell_hooks(cx, lists, event, p, parent) {
            let _ = cx.catch_exception(t);
        }
        if !rt.hooks.counts.listens.get() {
            return;
        }
    }
    if let Err(t) = on_promise(cx, event, p, parent) {
        // `call_all` takes the errors of the hooks, so this is a frozen promise, which gets no ids, or a termination,
        // which goes on by itself.
        let _ = cx.catch_exception(t);
    }
}

/// `promiseInitHook`, `promiseInitHookWithDestroyTracking`, `destroyTracking`, `promiseBeforeHook`, `promiseAfterHook`
/// and `promiseResolveHook`.
fn on_promise<'s>(
    cx: &mut Cx<'s>,
    event: PromiseEvent,
    p: Local<'s, JsObject>,
    parent: Local<'s>,
) -> JsResult<()> {
    let rt = shared(cx)?;
    let (Some(d), counts) = (rt.hooks.record(cx), &rt.hooks.counts) else {
        return Ok(());
    };
    match event {
        PromiseEvent::Init => {
            let [ids, destroy] = counts.of_new.get();
            if !ids {
                return Ok(());
            }
            let ids = track(cx, &rt, d, p, parent)?;
            if counts.has(Event::Init) {
                init(cx, &rt, ids, "PROMISE", p.into(), true)?;
            }
            if destroy {
                watch(cx, d, p, ids.id, Local::undefined())?;
            }
            Ok(())
        }
        PromiseEvent::Before => {
            let ids = track(cx, &rt, d, p, Local::undefined())?;
            scope::push_of(cx, &rt, ids, p.into(), true)
        }
        PromiseEvent::After => {
            let ids = track(cx, &rt, d, p, Local::undefined())?;
            if counts.has(Event::After) {
                emit(cx, &rt, Event::After, ids.id, true)?;
            }
            // (not if the job turned the hook on: its start was not heard)
            match rt.hooks.now().id == ids.id {
                true => scope::drop_top(cx, &rt),
                false => Ok(()),
            }
        }
        PromiseEvent::Resolve if counts.has(Event::PromiseResolve) => {
            let ids = track(cx, &rt, d, p, Local::undefined())?;
            emit(cx, &rt, Event::PromiseResolve, ids.id, true)
        }
        PromiseEvent::Resolve => Ok(()),
    }
}

/// `trackPromise(promise, parent)`: the ids of `p`, new ones at its first event. They are properties of the promise, as
/// in node.
fn track<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    d: Data<'s>,
    p: Local<'s, JsObject>,
    parent: Local<'s>,
) -> JsResult<Ids> {
    let (id_key, trigger_key) = (d.key(cx, Item::AsyncId)?, d.key(cx, Item::TriggerId)?);
    let id = cx.read_prop(p.into(), id_key)?.as_number().unwrap_or(0.0);
    if id != 0.0 {
        let trigger = cx.read_prop(p.into(), trigger_key)?;
        let trigger = trigger.as_number().unwrap_or(0.0);
        return Ok(Ids { id, trigger });
    }
    let trigger = match parent.is_object() {
        true => match cx.read_prop(parent, id_key)?.as_number() {
            Some(id) => id,
            None => {
                let id = rt.hooks.next_id();
                cx.write_prop(parent, id_key, Local::number(id))?;
                id
            }
        },
        false => rt.hooks.now().id,
    };
    let id = rt.hooks.next_id();
    cx.write_prop(p.into(), id_key, Local::number(id))?;
    cx.write_prop(p.into(), trigger_key, Local::number(trigger))?;
    Ok(Ids { id, trigger })
}

// ---- destroy -------------------------------------------------------------------------------------

/// `emitDestroy(asyncId)`: the hooks get the id later. The loop does not wait for them.
pub(super) fn destroy(cx: &mut Cx<'_>, rt: &Shared, id: f64) {
    if !rt.hooks.counts.has(Event::Destroy) || id <= 0.0 || id.is_nan() {
        return;
    }
    let waiting = {
        let mut dead = rt.hooks.counts.dead.borrow_mut();
        dead.push(id);
        dead.len()
    };
    if waiting == 1 {
        let turn = rt.lp.next_id();
        rt.lp.add_immediate(turn);
        rt.lp.set_immediate_ref(turn, false);
        rt.hooks.counts.turn.set(turn);
    }
    if waiting == MANY_DEAD {
        let job = cx.new_builtin_closure(destroyed_job, "", 0, Local::undefined());
        // (no error comes: the queue has no limit)
        let _ = cx.enqueue_job(job, Local::undefined());
    }
}

fn destroyed_job<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    run_destroyed(cx, &rt)?;
    Ok(Local::undefined())
}

/// The `destroy` hooks of all ids that wait (node's `DestroyAsyncIdsCallback`).
#[inline]
pub(crate) fn run_destroyed(cx: &mut Cx<'_>, rt: &Shared) -> JsResult<()> {
    while rt.hooks.counts.waits() {
        for id in rt.hooks.counts.dead.take() {
            emit(cx, rt, Event::Destroy, id, false)?;
        }
    }
    Ok(())
}

/// `registerDestroyHook(resource, id, told)`: when the collector freed `resource`, the hooks get its id, if
/// `told.destroyed` is not true.
pub(super) fn watch<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    resource: Local<'s, JsObject>,
    id: f64,
    told: Local<'s>,
) -> JsResult<()> {
    let registry = d.item(cx, Item::Registry);
    let held = cx.new_record(&[Local::number(id), told]);
    cx.finalization_registry_register(registry, resource, held, Local::undefined())
}

fn freed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, rt) = (Data::of(cx, &args)?, shared(cx)?);
    let Some(held) = Data::from(args.get(0)) else {
        return Ok(Local::undefined());
    };
    let (id, told) = (held.item(cx, 0_u64), held.item(cx, 1_u64));
    if !told.is_undefined() {
        let key = d.key(cx, Item::KeyDestroyed)?;
        let told = cx.read_prop(told, key)?;
        if cx.to_boolean(told) {
            return Ok(Local::undefined());
        }
    }
    destroy(cx, &rt, id.as_number().unwrap_or(0.0));
    Ok(Local::undefined())
}

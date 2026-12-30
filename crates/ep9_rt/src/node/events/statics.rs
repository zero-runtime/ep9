//! The static members of `EventEmitter` that are functions: `once`, `addAbortListener`,
//! `getEventListeners`, `getMaxListeners`, `listenerCount`, `setMaxListeners`. They take an EventEmitter or
//! an EventTarget; the class EventTarget is the record of `event_target/`, made when a value is no
//! EventEmitter, as node's lazy require.

use ep9_vm::{
    Args, Cx, HostKey, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, ObjectClass,
    PromiseCapability, PropAttrs, PropertyDescriptor, ReadSite, Rest, WellKnownSymbol,
};

use super::data::{Data, Item};
use super::emitter::{call, closure, invoke, max_of, new_this, old_closure, read};
use super::errors;
use crate::node::event_target;

/// Read site for `target.listeners` in `events.getEventListeners` (index 22; 0..=5 belong to
/// `emitter.rs`, 6..=21 to `node/stream/data.rs`).
static SITE_LISTENERS: ReadSite = ReadSite::new(22, "listeners");

// `node/event_target/target.rs` reads `Item::DefaultMax` from `node:events`'s closure record
// when `EventEmitter.defaultMaxListeners` is untouched; keep these indices in sync.
const _: () = assert!(Item::Class as usize == 29);
const _: () = assert!(Item::DefaultMax as usize == 30);
const _: () = assert!(super::data::ITEMS == 36);

const EITHER: [&str; 2] = ["EventEmitter", "EventTarget"];

/// Item `i` of the state of a closure.
#[inline(never)]
pub(super) fn state_item<'s>(cx: &Cx<'s>, state: Local<'s, JsArray>, i: u64) -> Local<'s> {
    cx.dense_element(state, i).unwrap_or(Local::undefined())
}

/// The state of the closure that runs.
#[inline(never)]
pub(super) fn state_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsArray>> {
    match cx.closure_data(args.callee()).as_array() {
        Some(state) => Ok(state),
        None => Err(cx.throw_type_error("ep9_rt: a function of node:events with no state")),
    }
}

/// `new Promise(..)` with its functions.
#[inline(never)]
pub(super) fn new_promise<'s>(cx: &mut Cx<'s>) -> JsResult<PromiseCapability<'s>> {
    let class: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::Promise);
    cx.new_promise_capability(class)
}

// ---- an EventEmitter or an EventTarget ---------------------------------------------------------------------

/// `typeof o[name] === 'function'`.
#[inline(never)]
fn has_method<'s>(cx: &mut Cx<'s>, o: Local<'s>, name: &'static str) -> JsResult<bool> {
    let f = read(cx, o, name)?;
    Ok(f.is_callable())
}

/// The record of `event_target/`, and whether `v` is an EventTarget.
#[inline(never)]
fn is_event_target<'s>(cx: &mut Cx<'s>, d: Data<'s>, v: Local<'s>) -> JsResult<Option<Local<'s>>> {
    let record = errors::module(cx, d, event_target::EVENT_TARGET)?;
    let f = read(cx, record, "isEventTarget")?;
    let is = call(cx, f, &[v])?;
    Ok(cx.to_boolean(is).then_some(record))
}

/// `target[kEvents]?.get(type)`.
#[inline(never)]
fn root_of<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    target: Local<'s>,
    ty: Local<'s>,
) -> JsResult<Local<'s>> {
    let events = read(cx, record, "kEvents")?;
    let key = cx.to_property_key(events)?;
    let map = cx.get_v(target, key)?;
    if map.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    // (the map is not the program's: no `get` that it replaced)
    let root = cx.collection_get(map, ObjectClass::Map, ty)?;
    Ok(root.unwrap_or(Local::undefined()))
}

/// `v?.[name]`.
#[inline(never)]
fn get_if<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &'static str) -> JsResult<Local<'s>> {
    match v.is_undefined_or_null() {
        true => Ok(Local::undefined()),
        false => read(cx, v, name),
    }
}

pub(super) fn get_event_listeners_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (target, ty) = (args.get(0), args.get(1));
    if let Some(f) = cx.read_site(&SITE_LISTENERS, target) {
        if f.is_callable() {
            return cx.call(f, target, &[ty]);
        }
        let keep = d.item(cx, Item::Keep);
        match event_target::target::get_event_listeners_fast(cx, keep, target, ty)? {
            event_target::target::FastListeners::Done(list) => return Ok(list),
            event_target::target::FastListeners::Resume(list, handler) => {
                return finish_event_listeners(cx, list, handler);
            }
            event_target::target::FastListeners::Fallback => {}
        }
    } else if has_method(cx, target, "listeners")? {
        let key = cx.key("listeners");
        return invoke(cx, target, key, "emitterOrTarget.listeners", &[ty]);
    }
    let Some(record) = is_event_target(cx, d, target)? else {
        return Err(errors::arg_type(cx, "emitter", &EITHER, target));
    };
    let root = root_of(cx, record, target, ty)?;
    let list = cx.new_array();
    let handler = get_if(cx, root, "next")?;
    finish_event_listeners(cx, list, handler)
}

#[inline(never)]
fn finish_event_listeners<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    mut handler: Local<'s>,
) -> JsResult<Local<'s>> {
    while !get_if(cx, handler, "listener")?.is_undefined() {
        cx.poll_interrupt()?;
        // (a weak listener is held by a WeakRef)
        let mut listener = read(cx, handler, "listener")?;
        let weak = get_if(cx, listener, "deref")?;
        if cx.to_boolean(weak) {
            let key = cx.key("deref");
            listener = invoke(cx, listener, key, "handler.listener.deref", &[])?;
        }
        let key = cx.key("push");
        invoke(cx, list.into(), key, "listeners.push", &[listener])?;
        handler = read(cx, handler, "next")?;
    }
    Ok(list.into())
}

pub(super) fn get_max_listeners_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let target = args.get(0);
    if get_if(cx, target, "getMaxListeners")?.is_callable() {
        return max_of(cx, d, target);
    }
    if !target.is_undefined_or_null() {
        let key = d.key(cx, Item::MaxOfTarget)?;
        if cx.get_v(target, key)?.is_number() {
            return cx.get_v(target, key);
        }
    }
    Err(errors::arg_type(cx, "emitter", &EITHER, target))
}

pub(super) fn listener_count_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (target, ty) = (args.get(0), args.get(1));
    if has_method(cx, target, "listenerCount")? {
        let key = cx.key("listenerCount");
        return invoke(cx, target, key, "emitterOrTarget.listenerCount", &[ty]);
    }
    let Some(record) = is_event_target(cx, d, target)? else {
        return Err(errors::arg_type(cx, "emitter", &EITHER, target));
    };
    let root = root_of(cx, record, target, ty)?;
    let size = get_if(cx, root, "size")?;
    Ok(match size.is_undefined_or_null() {
        true => Local::int32(0),
        false => size,
    })
}

/// `setMaxListeners(n = defaultMaxListeners, ...eventTargets)`.
pub(super) fn set_max_listeners_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = match args.get(0) {
        n if n.is_undefined() => d.item(cx, Item::DefaultMax),
        n => n,
    };
    errors::check_count(cx, d, n, "setMaxListeners")?;
    let targets = args.rest(1);
    if targets.is_empty() {
        d.put(cx, Item::DefaultMax, n);
        return Ok(Local::undefined());
    }
    for target in targets.iter() {
        if is_event_target(cx, d, target)?.is_some() {
            let key = d.key(cx, Item::MaxOfTarget)?;
            cx.put(target, key, n)?;
            let key = d.key(cx, Item::MaxOfTargetWarned)?;
            cx.put(target, key, Local::boolean(false))?;
        } else if has_method(cx, target, "setMaxListeners")? {
            let key = cx.key("setMaxListeners");
            invoke(cx, target, key, "target.setMaxListeners", &[n])?;
        } else {
            return Err(errors::arg_type(cx, "eventTargets", &EITHER, target));
        }
    }
    Ok(Local::undefined())
}

/// `{ __proto__: null, once: true, [kResistStopPropagation]: true }`, frozen for `addAbortListener`.
#[inline(never)]
fn once_flags<'s>(cx: &mut Cx<'s>, d: Data<'s>, frozen: bool) -> JsResult<Local<'s>> {
    let record = errors::module(cx, d, event_target::EVENT_TARGET)?;
    let resist = read(cx, record, "kResistStopPropagation")?;
    let keys = [cx.key("once"), cx.to_property_key(resist)?];
    let flags = cx.new_object_with_proto(Local::null());
    for key in keys {
        let on = PropertyDescriptor {
            value: Some(Local::boolean(true)),
            get: None,
            set: None,
            writable: Some(!frozen),
            enumerable: Some(true),
            configurable: Some(!frozen),
        };
        cx.define_property_or_throw(flags, key, on)?;
    }
    if frozen {
        cx.prevent_extensions(flags)?;
    }
    Ok(flags.into())
}

/// node's `eventTargetAgnosticAddListener`, with the flags of [`once_flags`] or none.
#[inline(never)]
pub(super) fn listen<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    emitter: Local<'s>,
    (event, listener): (Local<'s>, Local<'s>),
    once: bool,
) -> JsResult<()> {
    if has_method(cx, emitter, "on")? {
        let (key, what) = match once {
            true => ("once", "emitter.once"),
            false => ("on", "emitter.on"),
        };
        let key = cx.key(key);
        invoke(cx, emitter, key, what, &[event, listener])?;
    } else if has_method(cx, emitter, "addEventListener")? {
        let flags = match once {
            true => once_flags(cx, d, false)?,
            false => Local::undefined(),
        };
        let key = cx.key("addEventListener");
        let list = [event, listener, flags];
        invoke(cx, emitter, key, "emitter.addEventListener", &list)?;
    } else {
        return Err(errors::arg_type(cx, "emitter", &["EventEmitter"], emitter));
    }
    Ok(())
}

/// node's `eventTargetAgnosticRemoveListener`.
#[inline(never)]
pub(super) fn unlisten<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    emitter: Local<'s>,
    event: Local<'s>,
    listener: Local<'s>,
) -> JsResult<()> {
    if has_method(cx, emitter, "removeListener")? {
        let key = d.key(cx, Item::KeyRemoveListener)?;
        invoke(
            cx,
            emitter,
            key,
            "emitter.removeListener",
            &[event, listener],
        )?;
    } else if has_method(cx, emitter, "removeEventListener")? {
        let key = cx.key("removeEventListener");
        let list = [event, listener, Local::undefined()];
        invoke(cx, emitter, key, "emitter.removeEventListener", &list)?;
    } else {
        return Err(errors::arg_type(cx, "emitter", &["EventEmitter"], emitter));
    }
    Ok(())
}

/// The option `signal` with node's checks: an AbortSignal that is not aborted, or undefined.
#[inline(never)]
pub(super) fn signal_option<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    if options.is_undefined() {
        return Ok(options);
    }
    errors::check_object(cx, d, options, "options")?;
    let signal = read(cx, options, "signal")?;
    errors::check_signal(cx, d, signal, "options.signal")?;
    if !signal.is_undefined() {
        let aborted = read(cx, signal, "aborted")?;
        if cx.to_boolean(aborted) {
            let reason = read(cx, signal, "reason")?;
            let e = errors::abort_error(cx, d, reason)?;
            return Err(cx.throw(e));
        }
    }
    Ok(signal)
}

// ---- once ------------------------------------------------------------------------------------------------------

/// The places of the state of a promise of `once`: the closure data of its 3 listeners.
mod once {
    pub(super) const DATA: u64 = 0;
    pub(super) const EMITTER: u64 = 1;
    pub(super) const EVENT: u64 = 2;
    pub(super) const SIGNAL: u64 = 3;
    pub(super) const RESOLVE: u64 = 4;
    pub(super) const REJECT: u64 = 5;
    pub(super) const RESOLVER: u64 = 6;
    pub(super) const ON_ERROR: u64 = 7;
    pub(super) const ON_ABORT: u64 = 8;
}

/// `async function once(emitter, name, options)`: a promise for the arguments of the next `name`.
pub(super) fn once<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    // (the promise of the async function; its result is the inner promise, so it settles 2 jobs later)
    let outer = new_promise(cx)?;
    match once_steps(cx, d, args) {
        Ok(inner) => call(cx, outer.resolve, &[inner])?,
        Err(t) => {
            let e = cx.catch_exception(t)?;
            call(cx, outer.reject, &[e])?
        }
    };
    Ok(outer.promise.into())
}

fn once_steps<'s>(cx: &mut Cx<'s>, d: Data<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let (emitter, event) = (args.get(0), args.get(1));
    let signal = signal_option(cx, d, args.get(2))?;
    let inner = new_promise(cx)?;
    let u = Local::undefined();
    let state = cx.new_record(&[
        d.value(),
        emitter,
        event,
        signal,
        inner.resolve,
        inner.reject,
        u,
        u,
        u,
    ]);
    if let Err(t) = once_listeners(cx, d, state, (emitter, event, signal)) {
        let e = cx.catch_exception(t)?;
        call(cx, inner.reject, &[e])?;
    }
    Ok(inner.promise.into())
}

fn once_listeners<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    state: Local<'s, JsArray>,
    (emitter, event, signal): (Local<'s>, Local<'s>, Local<'s>),
) -> JsResult<()> {
    let on_error = closure(cx, once_failed, ("errorListener", 1), state.into());
    let resolver = closure(cx, once_came, ("resolver", 0), state.into());
    cx.set_dense_item(state, once::ON_ERROR, on_error);
    cx.set_dense_item(state, once::RESOLVER, resolver);
    // (before the first listener is on: an emitter can call it at once, and it takes this one away)
    let mut on_abort = Local::undefined();
    if !signal.is_undefined() {
        on_abort = old_closure(cx, abort_table, state)?;
        cx.set_dense_item(state, once::ON_ABORT, on_abort);
    }
    listen(cx, d, emitter, (event, resolver), true)?;
    let error = d.item(cx, Item::KeyError);
    // An EventTarget has no 'error' event with a rule of its own.
    if !cx.is_strictly_equal(event, error) && has_method(cx, emitter, "once")? {
        let key = cx.key("once");
        invoke(cx, emitter, key, "emitter.once", &[error, on_error])?;
    }
    if !signal.is_undefined() {
        let abort = cx.key("abort").value();
        listen(cx, d, signal, (abort, on_abort), true)?;
    }
    Ok(())
}

/// `function abortListener() {}` of node's `once`: the signal of a program gets it.
fn abort_table(t: &mut HostTable) {
    t.file(super::FILE);
    t.method("f", 0, once_aborted)
        .named("abortListener")
        .constructs();
}

/// Takes the listener of the signal away, if there is a signal.
#[inline(never)]
fn drop_signal<'s>(cx: &mut Cx<'s>, d: Data<'s>, state: Local<'s, JsArray>) -> JsResult<()> {
    let signal = state_item(cx, state, once::SIGNAL);
    if signal.is_undefined() {
        return Ok(());
    }
    let abort = cx.key("abort").value();
    let on_abort = state_item(cx, state, once::ON_ABORT);
    unlisten(cx, d, signal, abort, on_abort)
}

#[inline(never)]
fn settle<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    how: u64,
    v: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = state_item(cx, state, how);
    call(cx, f, &[v])?;
    Ok(Local::undefined())
}

/// node's `errorListener(err)`.
fn once_failed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = state_of(cx, &args)?;
    let data = state_item(cx, state, once::DATA);
    let d = Data::from(cx, data)?;
    let emitter = state_item(cx, state, once::EMITTER);
    let list = [
        state_item(cx, state, once::EVENT),
        state_item(cx, state, once::RESOLVER),
    ];
    let key = d.key(cx, Item::KeyRemoveListener)?;
    invoke(cx, emitter, key, "emitter.removeListener", &list)?;
    drop_signal(cx, d, state)?;
    settle(cx, state, once::REJECT, args.get(0))
}

/// `[...args]`.
#[inline(never)]
pub(super) fn array_of<'s>(cx: &mut Cx<'s>, args: Rest<'s>) -> JsResult<Local<'s>> {
    let few = [args.get(0), args.get(1), args.get(2), args.get(3)];
    if let Some(few) = few.get(..args.len()) {
        return Ok(cx.create_array_from_list(few)?.into());
    }
    let list = cx.new_array();
    for (i, v) in args.iter().enumerate() {
        cx.create_data_property_index_or_throw(list, i as u64, v)?;
    }
    Ok(list.into())
}

/// node's `resolver(...args)`.
fn once_came<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = state_of(cx, &args)?;
    let data = state_item(cx, state, once::DATA);
    let d = Data::from(cx, data)?;
    let emitter = state_item(cx, state, once::EMITTER);
    if has_method(cx, emitter, "removeListener")? {
        let list = [
            d.item(cx, Item::KeyError),
            state_item(cx, state, once::ON_ERROR),
        ];
        let key = d.key(cx, Item::KeyRemoveListener)?;
        invoke(cx, emitter, key, "emitter.removeListener", &list)?;
    }
    drop_signal(cx, d, state)?;
    let list = array_of(cx, args.rest(0))?;
    settle(cx, state, once::RESOLVE, list)
}

/// node's `abortListener()` of `once`.
fn once_aborted<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = state_of(cx, &args)?;
    let this = match new_target.as_object() {
        Some(new_target) => new_this(cx, new_target)?,
        None => Local::undefined(),
    };
    let data = state_item(cx, state, once::DATA);
    let d = Data::from(cx, data)?;
    let emitter = state_item(cx, state, once::EMITTER);
    let (event, resolver) = (
        state_item(cx, state, once::EVENT),
        state_item(cx, state, once::RESOLVER),
    );
    unlisten(cx, d, emitter, event, resolver)?;
    let (error, on_error) = (
        d.item(cx, Item::KeyError),
        state_item(cx, state, once::ON_ERROR),
    );
    unlisten(cx, d, emitter, error, on_error)?;
    let signal = state_item(cx, state, once::SIGNAL);
    let reason = get_if(cx, signal, "reason")?;
    let e = errors::abort_error(cx, d, reason)?;
    settle(cx, state, once::REJECT, e)?;
    Ok(this)
}

// ---- addAbortListener ----------------------------------------------------------------------------------------------

/// `addAbortListener(signal, listener)` (`lib/internal/events/abort_listener.js`): `listener` runs once when
/// `signal` aborts, in a job if it is aborted already; the result disposes of the listener.
pub(super) fn add_abort_listener_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let listening = watch_signal(cx, d, args.get(0), args.get(1))?;
    let result = cx.new_object_with_proto(Local::null());
    let state = cx.new_record(&[Local::boolean(listening), args.get(0), args.get(1)]);
    cx.define_host_members(result, disposable, state)?;
    Ok(result.into())
}

fn disposable(t: &mut HostTable) {
    t.file(super::FILE_ABORT);
    t.method(HostKey::Symbol(WellKnownSymbol::DISPOSE), 0, dispose)
        .attrs(PropAttrs::ALL);
}

fn dispose<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = state_of(cx, &args)?;
    if state_item(cx, state, 0).as_bool() == Some(true) {
        let (signal, listener) = (state_item(cx, state, 1), state_item(cx, state, 2));
        unwatch_signal(cx, signal, listener)?;
    }
    Ok(Local::undefined())
}

/// The steps of [`add_abort_listener_body`]: whether `listener` is a listener of `signal` now.
#[inline(never)]
pub(super) fn watch_signal<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    signal: Local<'s>,
    listener: Local<'s>,
) -> JsResult<bool> {
    if signal.is_undefined() {
        return Err(errors::arg_type(cx, "signal", &["AbortSignal"], signal));
    }
    errors::check_signal(cx, d, signal, "signal")?;
    if !listener.is_callable() {
        return Err(errors::arg_type(cx, "listener", &["Function"], listener));
    }
    let aborted = read(cx, signal, "aborted")?;
    if cx.to_boolean(aborted) {
        let job = closure(cx, call_with_nothing, ("", 0), listener);
        cx.enqueue_job(job, Local::undefined())?;
        return Ok(false);
    }
    if d.item(cx, Item::AbortOptions).is_undefined() {
        let flags = once_flags(cx, d, true)?;
        d.put(cx, Item::AbortOptions, flags);
    }
    let abort = cx.key("abort").value();
    let flags = d.item(cx, Item::AbortOptions);
    let key = cx.key("addEventListener");
    let list = [abort, listener, flags];
    invoke(cx, signal, key, "signal.addEventListener", &list)?;
    Ok(true)
}

#[inline(never)]
pub(super) fn unwatch_signal<'s>(
    cx: &mut Cx<'s>,
    signal: Local<'s>,
    listener: Local<'s>,
) -> JsResult<()> {
    let abort = cx.key("abort").value();
    let key = cx.key("removeEventListener");
    let list = [abort, listener];
    invoke(cx, signal, key, "signal.removeEventListener", &list).map(|_| ())
}

/// `() => listener()`; the closure data is the listener.
fn call_with_nothing<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let listener = cx.closure_data(args.callee());
    call(cx, listener, &[])
}

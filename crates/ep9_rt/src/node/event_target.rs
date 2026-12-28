//! EventTarget, Event, CustomEvent, NodeEventTarget and MessageEvent (map M4 W6 piece P2 EVT;
//! also the EventTarget piece of map M4 W7, owner call O3): the lazy globals and the 3 internal
//! records that hold them.
//!
//! ```text
//!  first read or write of globalThis.EventTarget | Event | CustomEvent | MessageEvent
//!    get ─► node::get(K, "ep9:event_target" | "ep9:message_event") ─► the class ─► a data
//!           property of the global (writable, not enumerable, configurable: node's form);
//!           the global object keeps a fast shape (lazy_global.rs `settle`)
//!    set ─► the receiver is the global: the same data property, with the value; another
//!           receiver: node's [[Set]] of a writable data property on it (set_lazy)
//!  K.mods["ep9:errors"]         errors/ (node's NodeError codes and validators)
//!  K.mods["ep9:event_target"]   the host classes of event_target/ (node's
//!                               lib/internal/event_target.js in Rust) on node:events
//!    data.rs                    the record of the JS values that the functions need ([`Ev`])
//!    event.rs                   Event, CustomEvent
//!    listener.rs                the list of listeners of a type
//!    target.rs                  EventTarget, NodeEventTarget, the `on..` attributes
//!    js.rs                      steps of JS that they share
//!    fail.rs                    the errors, with the codes of errors/
//!  K.mods["ep9:message_event"]  lib/message_event.js (a port of undici's MessageEvent, node's
//!                               global) on the Event class of ep9:event_target
//!  node:events                  lib/events.js gets `n` = { eventTarget, errors, process,
//!                               queueMicrotask }
//!                               (events.once/on/getEventListeners/... with an EventTarget)
//! ```
//!
//! The ids `ep9:*` are not module ids: `require` and `import` cannot load them (the built-in
//! table of `module/builtin.rs` does not have them). CustomEvent and NodeEventTarget are made at the first
//! read of their members: most programs with an EventTarget need neither. AbortSignal (`abort.rs`) and
//! MessagePort (`worker_threads/io.rs`) use the record `Data` of `data.rs`; `lib/events.js` and
//! `lib/message_event.js` use the members of the records. A listener that throws is an uncaught exception on
//! the next tick (node's `emitUncaughtException`): the process 'uncaughtException' rule of `turn.rs`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

pub(crate) mod data;
pub(crate) mod event;
pub(crate) mod fail;
pub(crate) mod js;
mod listener;
pub(crate) mod target;

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostKey, HostTable, IntrinsicId, JsObject, JsResult, Local,
    PropertyDescriptor, WellKnownSymbol,
};

use super::{get, inspect, k_of, object_of, run_lib, settle, shared};
use data::{Data, Item};

/// The `K.mods` key of the error codes and validators (`errors/`).
pub(crate) const ERRORS: &str = "ep9:errors";
/// The `K.mods` key of the record of the event classes ([`make_classes`]).
pub(crate) const EVENT_TARGET: &str = "ep9:event_target";
/// The `K.mods` key of the record of `lib/message_event.js`.
pub(crate) const MESSAGE_EVENT: &str = "ep9:message_event";

/// The most depth that `n.inspect` passes on (node's `Infinity` is a deep inspect).
const MAX_INSPECT_DEPTH: f64 = 1000.0;

/// Makes the internal record `name` (one of the 3 keys above).
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, name: &str) -> JsResult<Local<'s>> {
    match name {
        ERRORS => Ok(super::errors::make(cx)?.into()),
        EVENT_TARGET => make_classes(cx, k),
        MESSAGE_EVENT => {
            let record = get(cx, k, EVENT_TARGET)?;
            let event = member(cx, record, "Event")?;
            let table: [(&str, u32, HostFn); 1] = [("inspect", 2, host_inspect)];
            let n = object_of(cx, &table, k.into())?;
            let f = run_lib(
                cx,
                "node:internal/deps/undici/undici",
                include_str!("lib/message_event.js"),
            )?;
            let made = cx.call(f, Local::undefined(), &[event, n.into()])?;
            super::worker_threads::link_message_event(cx, k, made)?;
            Ok(made)
        }
        _ => Err(cx.throw_type_error(&format!("ep9_rt: no internal record {name}"))),
    }
}

/// The file that a stack trace names.
const FILE: &str = "node:internal/event_target";
/// `Symbol.for('nodejs.util.inspect.custom')`.
pub(crate) const INSPECT: HostKey = HostKey::For("nodejs.util.inspect.custom");

/// The items of the record of the event classes ([`Data`]).
#[derive(Clone, Copy)]
pub(crate) enum Ev {
    // private names of an event
    Bits,
    Time,
    // symbols of an event
    Type,
    Target,
    Dispatched,
    Passive,
    Detail,
    Stop,
    TrustEvent,
    // symbols of a target
    Events,
    Max,
    MaxWarned,
    Handlers,
    IsEventTarget,
    IsNodeEventTarget,
    WeakHandler,
    ResistStopPropagation,
    NodeStyle,
    HybridDispatch,
    RemoveWeak,
    CreateEvent,
    NewListener,
    RemoveListener,
    // the classes, their prototypes and model objects
    Event,
    EventProto,
    LikeEvent,
    Custom,
    CustomProto,
    LikeCustom,
    EventTarget,
    TargetProto,
    LikeTarget,
    NodeEventTarget,
    LikeRoot,
    ListenerProto,
    LikeListener,
    LikeWeak,
    // names that a program can replace, and what they were
    KeyType,
    GetType,
    KeyPrevented,
    GetPrevented,
    KeyConstructor,
    KeyHandler,
    HasInstance,
    /// `[kNewListener]` and `[kRemoveListener]` of EventTarget.prototype and of AbortSignal.prototype.
    HookNew,
    HookRemove,
    SignalNew,
    SignalRemove,
    // node:events
    EventEmitter,
    GetDefaultMax,
    // the state of the weak listeners
    WeakRegistry,
    WeakMap,
    // lib/internal/abort_controller.js (`abort.rs`): undefined until its first use
    ControllerSignal,
    Brand,
    Aborted,
    Reason,
    Composite,
    Timeout,
    Following,
    ResultRef,
    Sources,
    Dependants,
    Signal,
    SignalProto,
    LikeSignal,
    /// A signal that another one follows (`abort.rs`, `followed_model`).
    LikeFollowed,
    KeyAbort,
    ControllerProto,
    LikeController,
    Branded,
    Persistent,
    ClearTimeouts,
    DependantGone,
    SourceGone,
    /// How many items a record has.
    Len,
}

impl Item for Ev {
    #[inline(always)]
    fn at(self) -> u64 {
        self as u64
    }
}

/// The item `i` as the key of a member of a table.
pub(crate) const fn item(i: Ev) -> HostKey {
    HostKey::Item(i as u32)
}

/// Makes the record of the event classes: node's `module.exports` of lib/internal/event_target.js. It has no
/// prototype.
fn make_classes<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let emitter = get(cx, k, "node:events")?;
    let d = Data::make::<{ Ev::Len as usize }>(cx);
    for (at, name) in [(Ev::Bits, "#bits"), (Ev::Time, "#timestamp")] {
        let name = cx.new_private_name(name);
        d.put(cx, at, name.value())?;
    }
    for (at, text) in [
        (Ev::Type, "type"),
        (Ev::Target, "kTarget"),
        (Ev::Dispatched, "kIsBeingDispatched"),
        (Ev::Passive, "kInPassiveListener"),
        (Ev::Detail, "detail"),
        (Ev::Stop, "kStop"),
        (Ev::TrustEvent, "kTrustEvent"),
        (Ev::Events, "kEvents"),
        (Ev::Handlers, "kHandlers"),
        (Ev::IsNodeEventTarget, "kIsNodeEventTarget"),
        (Ev::WeakHandler, "kWeak"),
        (Ev::ResistStopPropagation, "kResistStopPropagation"),
        (Ev::NodeStyle, "kIsNodeStyleListener"),
        (Ev::RemoveWeak, "kRemoveWeakListenerHelper"),
        (Ev::CreateEvent, "kCreateEvent"),
        (Ev::NewListener, "kNewListener"),
        (Ev::RemoveListener, "kRemoveListener"),
    ] {
        let text = cx.key(text).value();
        let symbol = cx.new_symbol(text)?;
        d.put(cx, at, symbol)?;
    }
    for (at, text) in [
        (Ev::IsEventTarget, "nodejs.event_target"),
        (Ev::HybridDispatch, "nodejs.internal.kHybridDispatch"),
    ] {
        let text = cx.new_string(text)?;
        let symbol = cx.symbol_for(text)?;
        d.put(cx, at, symbol)?;
    }
    for (at, name) in [
        (Ev::Max, "kMaxEventTargetListeners"),
        (Ev::MaxWarned, "kMaxEventTargetListenersWarned"),
    ] {
        let symbol = cx.get_v(emitter, name)?;
        d.put(cx, at, symbol)?;
    }
    d.put(cx, Ev::EventEmitter, emitter)?;
    if let Some(emitter) = emitter.as_object() {
        let own = cx.get_own_property(emitter, "defaultMaxListeners")?;
        let get = own.and_then(|own| own.get).unwrap_or(Local::undefined());
        d.put(cx, Ev::GetDefaultMax, get)?;
    }
    for (at, name) in [
        (Ev::KeyConstructor, "constructor"),
        (Ev::KeyHandler, "handler"),
    ] {
        let key = cx.key(name).value();
        d.put(cx, at, key)?;
    }
    let function = cx.intrinsic(IntrinsicId::FunctionPrototype);
    let key = cx.well_known_symbol(WellKnownSymbol::HAS_INSTANCE);
    let has_instance = cx.get(function, key)?;
    d.put(cx, Ev::HasInstance, has_instance)?;
    event::make(cx, d)?;
    listener::make(cx, d)?;
    target::make(cx, d)?;
    record_of(cx, d)
}

/// The members of node's `module.exports`, for the JS files that use them (`lib/events.js`,
/// `lib/message_event.js`, `lib/timers_promises.js`).
fn record_of<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
    let record = cx.new_object_with_proto(Local::null());
    let functions: [(&str, u32, HostFn); 4] = [
        ("defineEventHandler", 2, target::define_event_handler),
        ("initEventTarget", 1, target::host_init),
        ("initNodeEventTarget", 1, target::host_init),
        ("isEventTarget", 1, target::is_event_target),
    ];
    let mut members = [("", Local::undefined()); 13];
    let items = [
        ("Event", Ev::Event),
        ("EventTarget", Ev::EventTarget),
        ("kCreateEvent", Ev::CreateEvent),
        ("kNewListener", Ev::NewListener),
        ("kTrustEvent", Ev::TrustEvent),
        ("kRemoveListener", Ev::RemoveListener),
        ("kEvents", Ev::Events),
        ("kWeakHandler", Ev::WeakHandler),
        ("kResistStopPropagation", Ev::ResistStopPropagation),
    ];
    let mut slots = members.iter_mut();
    for ((name, at), slot) in items.into_iter().zip(slots.by_ref()) {
        *slot = (name, d.item(cx, at));
    }
    for ((name, length, f), slot) in functions.into_iter().zip(slots) {
        let f = cx.new_builtin_closure(f, name, length, d.value());
        *slot = (name, f.into());
    }
    for (name, v) in members {
        cx.create_data_property_or_throw(record, name, v)?;
    }
    cx.define_host_members(record, later_table, d.value())?;
    Ok(record.into())
}

/// The 2 classes that are made at the first read of the member.
fn later_table(t: &mut HostTable) {
    t.getter("CustomEvent", |cx, _, args, _| {
        let d = Data::of(cx, &args)?;
        Ok(event::custom_class(cx, d)?.into())
    })
    .enumerable();
    t.getter("NodeEventTarget", |cx, _, args, _| {
        let d = Data::of(cx, &args)?;
        target::node_class(cx, d)
    })
    .enumerable();
}

/// The record of the items of the realm of `k`, from the class that the record of [`make_classes`] has.
pub(crate) fn data_of<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Data<'s>> {
    let record = get(cx, k, EVENT_TARGET)?;
    let class = member(cx, record, "EventTarget")?;
    let data = class
        .as_function()
        .filter(|class| cx.runs_host(*class, target::new_target_class))
        .and_then(|class| Data::from(cx.closure_data(class)));
    match data {
        Some(d) => Ok(d),
        None => Err(cx.throw_type_error("ep9_rt: the record of the event classes is broken")),
    }
}

/// The `n` of `lib/events.js`: `eventTarget()` and `errors()` (the records, made at the first
/// call), `process()` (the warning of a listener leak) and `queueMicrotask(f)` (a VM job, as
/// node's internal queueMicrotask).
pub(crate) fn events_host<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let table: [(&str, u32, HostFn); 4] = [
        ("eventTarget", 0, host_event_target),
        ("errors", 0, host_errors),
        ("process", 0, host_process),
        ("queueMicrotask", 1, host_queue_microtask),
    ];
    object_of(cx, &table, k.into())
}

/// `record[name]`; a record that is not an object (user code can write `K.mods`) is a
/// `TypeError`.
fn member<'s>(cx: &mut Cx<'s>, record: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    match record.as_object() {
        Some(o) => cx.get(o, name),
        None => Err(cx.throw_type_error("ep9_rt: an internal record is not an object")),
    }
}

/// A lazy global: its name, the names of its getter and its setter (constant texts: the start of
/// each program makes them), and the getter.
pub(super) type LazyGlobal = ([&'static str; 3], HostFn);

/// The 3 names of the lazy global `$name`.
macro_rules! lazy_names {
    ($name:literal) => {
        [$name, concat!("get ", $name), concat!("set ", $name)]
    };
}
pub(crate) use lazy_names;

/// The lazy globals of this file. Each getter reads its class from its record.
const GLOBALS: [LazyGlobal; 4] = [
    (lazy_names!("EventTarget"), global_event_target),
    (lazy_names!("Event"), global_event),
    (lazy_names!("CustomEvent"), global_custom_event),
    (lazy_names!("MessageEvent"), global_message_event),
];

/// Defines the 4 lazy globals, the 2 of `abort.rs` and the 3 of `worker_threads.rs`: an accessor
/// (not enumerable, configurable) until the first read or the first write with the global as the
/// receiver; then node's data property (writable, not enumerable, configurable), and the global object keeps a fast shape
/// ([`settle`]). A write with another receiver lands on it ([`set_lazy`]).
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let more = super::abort::GLOBALS
        .into_iter()
        .chain(super::worker_threads::GLOBALS);
    for ([name, get, set], getter) in GLOBALS.into_iter().chain(more) {
        let g = cx.global();
        let get_fn = cx.new_builtin_closure(getter, get, 0, k);
        // One lookup of the atom, for the setter and for the define: each start does this.
        let key = cx.key(name);
        let set_fn = cx.new_builtin_closure(set_lazy, set, 1, key);
        cx.define_property_or_throw(
            g,
            key,
            PropertyDescriptor {
                value: None,
                get: Some(get_fn.into()),
                set: Some(set_fn.into()),
                writable: None,
                enumerable: Some(false),
                configurable: Some(true),
            },
        )?;
    }
    Ok(())
}

/// The getter of a lazy global `name`: its class from the record `key`, then a data property
/// (`web/fetch/mod.rs` uses it too).
pub(crate) fn global_value<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    name: &str,
    key: &str,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, args)?;
    let record = get(cx, k, key)?;
    let v = member(cx, record, name)?;
    settle(cx, name, PropertyDescriptor::data(v, true, false, true))?;
    Ok(v)
}

fn global_event_target<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "EventTarget", EVENT_TARGET)
}

fn global_event<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "Event", EVENT_TARGET)
}

fn global_custom_event<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "CustomEvent", EVENT_TARGET)
}

fn global_message_event<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "MessageEvent", MESSAGE_EVENT)
}

/// The setter of a lazy global (its closure data is the global's name). It does what `[[Set]]`
/// does with node's global, a writable data property (OrdinarySetWithOwnDescriptor, §10.1.9.2,
/// step 2), with the receiver (`this`):
///
/// ```text
/// receiver                       result
/// the global                     the global becomes a data property with the value
/// not an object                  nothing (step 2.b)
/// own accessor or read-only      nothing (step 2.d.i, 2.d.ii)
/// own writable data property     its value (step 2.d.iii: [[DefineOwnProperty]] { value })
/// no own property                CreateDataProperty on the receiver (step 2.e)
/// ```
///
/// So a write through an object that inherits from the global (or `Reflect.set` with another
/// receiver) never replaces the global, and the global stays lazy. Where node's `[[Set]]` gives
/// false, a setter cannot: `Reflect.set` gives true and strict code gets no TypeError (node:
/// false, a TypeError); the write does nothing, as in sloppy code. `web/fetch/mod.rs` uses it
/// too.
pub(crate) fn set_lazy<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let Some(s) = data.as_string() else {
        return Err(cx.throw_type_error("ep9_rt: a lazy global setter has no name"));
    };
    let name = cx.to_rust_string(s)?;
    let v = args.get(0);
    let Some(receiver) = this.as_object() else {
        return Ok(Local::undefined());
    };
    let g = cx.global();
    if cx.same_value(receiver, g) {
        settle(
            cx,
            name.as_str(),
            PropertyDescriptor::data(v, true, false, true),
        )?;
        return Ok(Local::undefined());
    }
    match cx.get_own_property(receiver, name.as_str())? {
        Some(own) if own.is_accessor() || own.writable == Some(false) => {}
        Some(_) => {
            let value_only = PropertyDescriptor {
                value: Some(v),
                ..PropertyDescriptor::default()
            };
            cx.define_own_property(receiver, name.as_str(), value_only)?;
        }
        None => {
            cx.create_data_property(receiver, name.as_str(), v)?;
        }
    }
    Ok(Local::undefined())
}

/// `n.now()`: the ms since the runtime started, with a fraction (node's `performance.now()`,
/// the `timeStamp` of an Event; `web/performance.rs` calls it after its receiver check).
pub(crate) fn host_now<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    Ok(Local::number(
        rt.proc.start.elapsed().as_secs_f64() * 1000.0,
    ))
}

/// `n.inspect(value, depth)`: the small inspect of `console` (node/inspect.rs) at `depth`.
fn host_inspect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = args.get(1).as_number().unwrap_or(2.0);
    let depth = if d.is_nan() {
        0.0
    } else {
        d.clamp(0.0, MAX_INSPECT_DEPTH)
    };
    let text = inspect::inspect(cx, args.get(0), depth as i32)?;
    Ok(cx.new_string(&text)?.into())
}

/// `n.process()`: the runtime's own process object (made at the first call).
pub(super) fn host_process<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    get(cx, k, "node:process")
}

/// `n.eventTarget()`: the record of the event classes.
pub(super) fn host_event_target<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    get(cx, k, EVENT_TARGET)
}

/// `n.errors()`: the record of `errors/classes.rs` (also in the `n` of `lib/process.js`).
pub(super) fn host_errors<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    get(cx, k, ERRORS)
}

/// `n.queueMicrotask(f)`: a job of the VM queue (as the global `queueMicrotask`, which user
/// code can replace).
fn host_queue_microtask<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = args.get(0);
    if !f.is_callable() {
        return Err(cx.throw_error(
            ErrorKind::TypeError,
            "ep9_rt: queueMicrotask needs a function",
        ));
    }
    cx.enqueue_job(f, Local::undefined())?;
    Ok(Local::undefined())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use crate::{ClockKind, Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

    /// node's block "Test listeners are held weakly" (test-eventtarget.js; not in the e2e port
    /// `web/test-eventtarget.js`): a listener added with `kWeakHandler` and a retainer that
    /// nothing else holds is freed by `gc()` in a later turn, so the dispatch after it does not
    /// call it. The run ends with status 0 in every build. The count is checked in release
    /// builds only: a debug ep9rt can keep the listener across `gc()` (the heap also scans the
    /// native stack, and the debug frame of the interpreter loop is large, so old words in it
    /// can still point at the listener; as in the realm test of `node::vm`). A WeakRef target
    /// may stay alive (ECMAScript allows it).
    #[test]
    fn a_weak_listener_is_not_called_after_gc() {
        let code = "const K = globalThis[Symbol.for('ep9.rt')];\n\
            void EventTarget;\n\
            const { kWeakHandler } = K.mods['ep9:event_target'];\n\
            const et = new EventTarget();\n\
            let called = 0;\n\
            et.addEventListener('foo', () => { called++; }, { [kWeakHandler]: {} });\n\
            setImmediate(() => { gc(); et.dispatchEvent(new Event('foo')); print('called', called); });\n";
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_string(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        };
        let status = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || Some(Runtime::new(opts).ok()?.run_main()))
            .ok()
            .and_then(|t| t.join().ok())
            .flatten();
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        assert_eq!(status, Some(0), "{out}");
        if cfg!(debug_assertions) {
            assert!(matches!(out.as_str(), "called 0\n" | "called 1\n"), "{out}");
        } else {
            assert_eq!(out, "called 0\n");
        }
    }
}

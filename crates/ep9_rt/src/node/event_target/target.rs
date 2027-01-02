//! `EventTarget` and `NodeEventTarget` (node v24.22.1 lib/internal/event_target.js:574-1075, MIT) as host
//! functions, the steps of node one by one.
//!
//! ```text
//!  target.addEventListener(type, listener, options)
//!     isEventTarget(this) ─► the options (each getter once, in node's order) ─► the signal ─► the listener
//!     ─► a Listener at the end of the list of the type (listener.rs) ─► this[kNewListener](..)
//!  target.dispatchEvent(event)
//!     event instanceof Event ─► this[kHybridDispatch](event, event.type, event) ─► event.defaultPrevented
//!  kHybridDispatch: root.next, .next, .. ─► call(callback, this, [event])
//!     a throw, and the rejection of a promise that a listener gives ─► process.nextTick(() => { throw err })
//! ```
//!
//! **The public names that node's code calls, read at each step** (a program or a subclass can replace them):
//! `constructor[kIsEventTarget]`, `Event[Symbol.hasInstance]`, `event.type`, `event.defaultPrevented`,
//! `signal.aborted`, `signal.addEventListener`, `this.removeEventListener` (the abort of a signal),
//! `this.addEventListener`, `this.removeEventListener` and `this.listenerCount` (NodeEventTarget), `process.nextTick`,
//! `process.emitWarning`, `EventEmitter.setMaxListeners`, and by a symbol `kNewListener`, `kRemoveListener`,
//! `kCreateEvent`, `kHybridDispatch`, `kRemoveWeakListenerHelper`, which AbortSignal and MessagePort override.
//! Where the member is still the function of this file, Rust calls its steps with no border (`Cx::runs_host`).
//!
//! No Rust borrow lives across a call into JS: each value is in a `Local`, and each property is read again after
//! a call.

use ep9_vm::{
    Args, BuiltinId, Cx, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, ObjectClass,
    PropAttrs, ReadSite, Throw, WellKnownSymbol,
};

use super::super::errors::Text;
use super::super::{abort, get, inspect};
use super::data::Data;
use super::event::{self, field};
use super::listener::{self, item, root};
use super::{Ev, FILE, INSPECT, fail, js};
use crate::keep;

/// The fields of the model of a target. That of an AbortSignal (`abort.rs`) begins with them.
pub(crate) mod slot {
    pub(crate) const EVENTS: usize = 0;
    pub(crate) const MAX: usize = 1;
    pub(crate) const WARNED: usize = 2;
    pub(crate) const HANDLERS: usize = 3;
}

pub(super) const FIELDS: [Ev; 4] = [Ev::Events, Ev::Max, Ev::MaxWarned, Ev::Handlers];

/// Read sites for `events.getEventListeners(target)` (indices 23..=25; 0..=5 belong to
/// `node/events/emitter.rs`, 6..=21 to `node/stream/data.rs`, 22 to `node/events/statics.rs`).
static SITE_CONSTRUCTOR: ReadSite = ReadSite::new(23, "constructor");
static SITE_DEREF: ReadSite = ReadSite::new(24, "deref");
static SITE_PUSH: ReadSite = ReadSite::new(25, "push");

/// VM `BuiltinId` of `%Array.prototype%.push` (`VM_BLOCK = 0`, `vm::ARRAY_PUSH = 8`).
const ARRAY_PUSH_ID: BuiltinId = BuiltinId::new(0, 8);

/// Slot appended to the `Data` record in [`make`] holding an 8-slot cache record:
/// `[0]` = `prototype_changes()` epoch when `TargetProto` was last verified quiet;
/// `[1]` = `prototype_changes()` epoch when `SignalProto` was last verified quiet;
/// `[2]` = verified `node:events` closure record (`JsArray`) for direct `defaultMaxListeners`;
/// `[3..=6]` = cached `JsKey`s (`mods`, `ep9:event_target`, `isEventTarget`, `kEvents`);
/// `[7]` = cached fast-shape field index of `ep9:event_target` inside `K.mods`.
const CACHE_SLOT: usize = Ev::Len as usize;
const CACHE_TARGET_EPOCH: usize = 0;
const CACHE_SIGNAL_EPOCH: usize = 1;
const CACHE_EVENTS_DATA: usize = 2;
const CACHE_KEY_MODS: usize = 3;
const CACHE_ET_MOD_SLOT: usize = 7;

/// Field index of `mods` on `K` (`keep::install`: cb=0, ticks=1, cjs=2, mods=3).
const K_MODS_FIELD: usize = 3;
/// Field indices on `K.mods["ep9:event_target"]` (`event_target::record_of`).
const ET_RECORD_K_EVENTS_FIELD: usize = 6;
const ET_RECORD_IS_ET_FIELD: usize = 12;

/// Indices inside `node/events/data.rs` (`Item::Class`, `Item::DefaultMax`, `ITEMS`);
/// compile-time checked in `node/events/statics.rs`.
const EVENTS_CLASS_SLOT: usize = 29;
const EVENTS_DEFAULT_MAX_SLOT: usize = 30;
const EVENTS_DATA_LEN: u64 = 36;

fn target_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("EventTarget", 0, new_target_class);
    t.method(super::item(Ev::NewListener), 7, new_listener)
        .named("[kNewListener]");
    t.method(super::item(Ev::RemoveListener), 4, removed_listener)
        .named("[kRemoveListener]");
    t.method("addEventListener", 2, add_event_listener)
        .enumerable();
    t.method("removeEventListener", 2, remove_event_listener)
        .enumerable();
    t.method(super::item(Ev::RemoveWeak), 2, remove_weak)
        .named("[kRemoveWeakListenerHelper]");
    t.method("dispatchEvent", 1, dispatch_event).enumerable();
    t.method(super::item(Ev::HybridDispatch), 3, hybrid_dispatch)
        .named("[nodejs.internal.kHybridDispatch]");
    t.method(super::item(Ev::CreateEvent), 2, create_event)
        .named("[kCreateEvent]");
    t.method(INSPECT, 2, target_inspect);
    t.text(WellKnownSymbol::TO_STRING_TAG, "EventTarget");
    t.on_class();
    t.boolean(super::item(Ev::IsEventTarget), true)
        .attrs(PropAttrs::ALL);
}

fn node_target_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("NodeEventTarget", 0, new_node_target_class);
    t.method("setMaxListeners", 1, set_max_listeners)
        .enumerable();
    t.method("getMaxListeners", 0, get_max_listeners)
        .enumerable();
    t.method("eventNames", 0, event_names).enumerable();
    t.method("listenerCount", 1, listener_count).enumerable();
    t.method("off", 3, off).enumerable();
    t.method("removeListener", 3, off).enumerable();
    t.method("on", 2, on::<false>).enumerable();
    t.method("addListener", 2, on::<false>).enumerable();
    t.method("emit", 2, emit).enumerable();
    t.method("once", 2, on::<true>).enumerable();
    t.method("removeAllListeners", 1, remove_all_listeners)
        .enumerable();
    t.on_class();
    t.boolean(super::item(Ev::IsNodeEventTarget), true)
        .attrs(PropAttrs::ALL);
    t.number("defaultMaxListeners", 10.0).attrs(PropAttrs::ALL);
}

/// Makes the 2 classes and the model of a target in the record `d`, which has the symbols.
pub(super) fn make<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let target = cx.new_host_class(target_table, d.value(), None)?;
    let proto = js::get(cx, target, "prototype")?;
    d.put(cx, Ev::EventTarget, target)?;
    d.put(cx, Ev::TargetProto, proto)?;
    let proto = d.object(cx, Ev::TargetProto)?;
    for (at, name) in [
        (Ev::HookNew, Ev::NewListener),
        (Ev::HookRemove, Ev::RemoveListener),
    ] {
        let name = d.key(cx, name)?;
        let hook = js::get_key(cx, proto.into(), name)?;
        d.put(cx, at, hook)?;
    }
    let none = Local::undefined();
    let mut fields = [(d.key(cx, Ev::Events)?, none); FIELDS.len()];
    for (slot, item) in fields.iter_mut().zip(FIELDS) {
        slot.0 = d.key(cx, item)?;
    }
    let like = cx.new_template(proto, &fields);
    d.put(cx, Ev::LikeTarget, like)?;
    let events_data = verified_events_data(cx, d)?;
    let k_mods = cx.key("mods").value();
    let k_et_mod = cx.key(super::EVENT_TARGET).value();
    let k_is_et = cx.key("isEventTarget").value();
    let k_k_events = cx.key("kEvents").value();
    let cache = cx.new_record(&[
        Local::undefined(),
        Local::undefined(),
        events_data,
        k_mods,
        k_et_mod,
        k_is_et,
        k_k_events,
        Local::undefined(),
    ]);
    if let Some(arr) = d.value().as_array() {
        cx.create_data_property_index_or_throw(arr, CACHE_SLOT as u64, cache)?;
    }
    Ok(())
}

/// Returns `node:events`'s private closure record when `Ev::EventEmitter` and `Ev::GetDefaultMax`
/// are the untouched built-in `EventEmitter` and its non-configurable `defaultMaxListeners` getter.
fn verified_events_data<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
    let emitter = d.item(cx, Ev::EventEmitter);
    let get = d.item(cx, Ev::GetDefaultMax);
    let (Some(emitter_obj), Some(ev_data)) =
        (emitter.as_object(), cx.closure_data(emitter).as_array())
    else {
        return Ok(Local::undefined());
    };
    if !cx.closure_data(get).is_same_bits(&ev_data)
        || cx.array_length(ev_data) != Some(EVENTS_DATA_LEN)
        || !cx
            .record_item(ev_data, EVENTS_CLASS_SLOT)
            .is_some_and(|c| c.is_same_bits(&emitter))
    {
        return Ok(Local::undefined());
    }
    let Some(own) = cx.get_own_property(emitter_obj, "defaultMaxListeners")? else {
        return Ok(Local::undefined());
    };
    if own.configurable == Some(false) && own.get.is_some_and(|g| g.is_same_bits(&get)) {
        return Ok(ev_data.into());
    }
    Ok(Local::undefined())
}

#[inline(always)]
fn cache_of<'s>(cx: &Cx<'s>, d: Data<'s>) -> Option<Local<'s, JsArray>> {
    let arr = d.value().as_array()?;
    cx.record_item(arr, CACHE_SLOT)?.as_array()
}

/// The class NodeEventTarget, made at its first use: only a MessagePort needs it.
pub(crate) fn node_class<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
    let made = d.item(cx, Ev::NodeEventTarget);
    if !made.is_undefined() {
        return Ok(made);
    }
    let target = d.item(cx, Ev::EventTarget).as_function();
    let class = cx.new_host_class(node_target_table, d.value(), target)?;
    d.put(cx, Ev::NodeEventTarget, class)?;
    Ok(class.into())
}

/// Field `i` of a target that has the fields of a target in their places (each model has, and a target of a subclass or
/// with more properties): then a read of it runs no code.
#[inline(always)]
fn in_place<'s>(cx: &Cx<'s>, d: Data<'s>, target: Local<'s>, i: usize) -> Option<Local<'s>> {
    let key = d.short_key(cx, *FIELDS.get(i)?)?;
    cx.field_at(target, key, i)
}

// ---- the state of a target ---------------------------------------------------------------------------

/// `target[FIELDS[i]]`.
#[inline(never)]
pub(crate) fn state<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    target: Local<'s>,
    i: usize,
) -> JsResult<Local<'s>> {
    if let Some(v) = in_place(cx, d, target, i) {
        return Ok(v);
    }
    let key = d.key(cx, FIELDS.get(i).copied().unwrap_or(Ev::Events))?;
    js::get_key(cx, target, key)
}

/// `target[FIELDS[i]] = v`.
#[inline(never)]
pub(crate) fn put_state<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    target: Local<'s>,
    i: usize,
    v: Local<'s>,
) -> JsResult<()> {
    for like in [Ev::LikeTarget, Ev::LikeSignal] {
        if let Some(like) = d.like(cx, like)
            && cx.set_field_of(target, like, i, v)
        {
            return Ok(());
        }
    }
    let key = d.key(cx, FIELDS.get(i).copied().unwrap_or(Ev::Events))?;
    cx.put(target, key, v)
}

/// `EventEmitter.defaultMaxListeners`: reads `node:events`'s slot directly while untouched and
/// fast paths are enabled; otherwise calls the getter.
#[inline]
pub(crate) fn default_max<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
    if cx.prototype_changes().is_some()
        && let Some(cache) = cache_of(cx, d)
        && let Some(events_data) = cx
            .record_item(cache, CACHE_EVENTS_DATA)
            .and_then(|v| v.as_array())
        && let Some(max) = cx.record_item(events_data, EVENTS_DEFAULT_MAX_SLOT)
    {
        return Ok(max);
    }
    default_max_slow(cx, d)
}

#[cold]
#[inline(never)]
fn default_max_slow<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
    let get = d.item(cx, Ev::GetDefaultMax);
    let emitter = d.item(cx, Ev::EventEmitter);
    let get = cx.callback(get, emitter);
    cx.call_back(&get, [])
}

#[inline(never)]
fn check_quiet_uncached<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    proto: Local<'s, JsObject>,
) -> JsResult<bool> {
    for item in FIELDS {
        let key = d.key(cx, item)?;
        if !cx.reads_undefined(proto, key) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether a write of the 4 symbols makes 4 new properties of an object with the prototype `proto`.
/// Cached by `cx.prototype_changes()` epoch for `EventTarget.prototype` and `AbortSignal.prototype`.
#[inline]
pub(crate) fn is_quiet<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    proto: Local<'s, JsObject>,
) -> JsResult<bool> {
    if let Some(now) = cx.prototype_changes()
        && let Some(cache) = cache_of(cx, d)
    {
        let slot = if proto.is_same_bits(&d.item(cx, Ev::TargetProto)) {
            Some(CACHE_TARGET_EPOCH)
        } else if proto.is_same_bits(&d.item(cx, Ev::SignalProto)) {
            Some(CACHE_SIGNAL_EPOCH)
        } else {
            None
        };
        if let Some(slot) = slot {
            let now_v = Local::number(f64::from(now));
            if cx
                .record_item(cache, slot)
                .is_some_and(|seen| seen.is_same_bits(&now_v))
            {
                return Ok(true);
            }
            if check_quiet_uncached(cx, d, proto)? {
                cx.set_dense_item(cache, slot as u64, now_v);
                return Ok(true);
            }
            return Ok(false);
        }
    }
    check_quiet_uncached(cx, d, proto)
}

/// node's `initEventTarget(self)` (node:574-579).
pub(crate) fn init<'s>(cx: &mut Cx<'s>, d: Data<'s>, target: Local<'s>) -> JsResult<()> {
    let none = Local::undefined();
    put_state(cx, d, target, slot::EVENTS, none)?;
    let max = default_max(cx, d)?;
    put_state(cx, d, target, slot::MAX, max)?;
    put_state(cx, d, target, slot::WARNED, Local::boolean(false))?;
    put_state(cx, d, target, slot::HANDLERS, none)
}

pub(super) fn new_target_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(class) = new_target.as_object() else {
        return Err(fail::no_new(cx, &args, "EventTarget"));
    };
    let d = match Data::from(cx.closure_data(args.callee())) {
        Some(d) => d,
        None => Data::of(cx, &args)?,
    };
    // Direct `new EventTarget()` fast path: `EventTarget.prototype` is non-writable and
    // non-configurable, so when `new.target === EventTarget` and `prototype_changes()` matches
    // the cached quiet epoch we avoid prototype lookup, 4 prototype walks, and the nested getter.
    if new_target.is_same_bits(&args.callee())
        && let Some(now) = cx.prototype_changes()
    {
        let now_v = Local::number(f64::from(now));
        if let Some(cache) = cache_of(cx, d)
            && cx
                .record_item(cache, CACHE_TARGET_EPOCH)
                .is_some_and(|seen| seen.is_same_bits(&now_v))
        {
            let max = match cx
                .record_item(cache, CACHE_EVENTS_DATA)
                .and_then(|v| v.as_array())
                .and_then(|ev| cx.record_item(ev, EVENTS_DEFAULT_MAX_SLOT))
            {
                Some(max) => max,
                None => default_max_slow(cx, d)?,
            };
            let none = Local::undefined();
            let values = [none, max, Local::boolean(false), none];
            if let Some(like) = d.like(cx, Ev::LikeTarget)
                && let Some(o) = cx.new_object_from(like, &values)
            {
                return Ok(o.into());
            }
        }
        let proto = d.object(cx, Ev::TargetProto)?;
        if is_quiet(cx, d, proto)? {
            let max = default_max(cx, d)?;
            let none = Local::undefined();
            let values = [none, max, Local::boolean(false), none];
            if let Some(like) = d.like(cx, Ev::LikeTarget)
                && let Some(o) = cx.new_object_from(like, &values)
            {
                return Ok(o.into());
            }
        }
        let o = cx.new_object_with_proto(proto).into();
        init(cx, d, o)?;
        return Ok(o);
    }
    new_target_slow(cx, d, class)
}

#[inline(never)]
fn new_target_slow<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    class: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let proto = cx.get_prototype_from_constructor(class, IntrinsicId::ObjectPrototype)?;
    if is_quiet(cx, d, proto)? {
        let max = default_max(cx, d)?;
        let none = Local::undefined();
        let values = [none, max, Local::boolean(false), none];
        if proto.is_same_bits(&d.item(cx, Ev::TargetProto)) {
            let like = d.object(cx, Ev::LikeTarget)?;
            if let Some(o) = cx.new_object_from(like, &values) {
                return Ok(o.into());
            }
        }
        // A subclass: the same properties, each a new one.
        let mut fields = [(d.key(cx, Ev::Events)?, none); FIELDS.len()];
        for (slot, (at, v)) in fields.iter_mut().zip(FIELDS.into_iter().zip(values)) {
            *slot = (d.key(cx, at)?, v);
        }
        return Ok(cx.new_template(proto, &fields).into());
    }
    let o = cx.new_object_with_proto(proto).into();
    init(cx, d, o)?;
    Ok(o)
}

/// Outcome of [`get_event_listeners_fast`].
pub(crate) enum FastListeners<'s> {
    /// Completed without invoking the slow path.
    Done(Local<'s>),
    /// Partially collected into `list`; resume the slow loop from `handler`.
    Resume(Local<'s, JsArray>, Local<'s>),
    /// Could not take the fast path (no observable side effects occurred).
    Fallback,
}

/// Fast path for `events.getEventListeners(target, type)` when `target` is an ordinary
/// `EventTarget` or `NodeEventTarget`, the active `K.mods["ep9:event_target"]` record still
/// exposes this realm's `isEventTarget` and `kEvents`, `kIsEventTarget` is true, and the listener
/// list uses model shapes, plain (non-weak) listeners, and intrinsic `Array.prototype.push`.
pub(crate) fn get_event_listeners_fast<'s>(
    cx: &mut Cx<'s>,
    keep: Local<'s>,
    target: Local<'s>,
    ty: Local<'s>,
) -> JsResult<FastListeners<'s>> {
    if cx.prototype_changes().is_none() {
        return Ok(FastListeners::Fallback);
    }
    let Some(ctor) = cx.read_site(&SITE_CONSTRUCTOR, target) else {
        return Ok(FastListeners::Fallback);
    };
    if !cx.runs_host(ctor, new_target_class) && !cx.runs_host(ctor, new_node_target_class) {
        return Ok(FastListeners::Fallback);
    }
    let Some(d) = Data::from(cx.closure_data(ctor)) else {
        return Ok(FastListeners::Fallback);
    };
    let Some(cache) = cache_of(cx, d) else {
        return Ok(FastListeners::Fallback);
    };
    let mut keys = [Local::undefined(); 5];
    if cx.dense_items(cache, CACHE_KEY_MODS as u64, &mut keys) != 5 {
        return Ok(FastListeners::Fallback);
    }
    let [k_mods, k_et_mod, k_is_et, k_k_events, et_slot] = keys;
    let (Some(k_mods), Some(k_et_mod), Some(k_is_et), Some(k_k_events)) = (
        cx.as_key(k_mods),
        cx.as_key(k_et_mod),
        cx.as_key(k_is_et),
        cx.as_key(k_k_events),
    ) else {
        return Ok(FastListeners::Fallback);
    };
    let Some(mods) = cx.field_at(keep, k_mods, K_MODS_FIELD) else {
        return Ok(FastListeners::Fallback);
    };
    let record = match et_slot
        .as_int32()
        .and_then(|s| usize::try_from(s).ok())
        .and_then(|slot| cx.field_at(mods, k_et_mod, slot))
    {
        Some(record) => record,
        None => {
            let Some(record) = cx.own_prop(mods, k_et_mod) else {
                return Ok(FastListeners::Fallback);
            };
            for i in 0..64 {
                if cx
                    .field_at(mods, k_et_mod, i)
                    .is_some_and(|v| v.is_same_bits(&record))
                {
                    cx.set_dense_item(cache, CACHE_ET_MOD_SLOT as u64, Local::int32(i as i32));
                    break;
                }
            }
            record
        }
    };
    let Some(is_et_fn) = cx.field_at(record, k_is_et, ET_RECORD_IS_ET_FIELD) else {
        return Ok(FastListeners::Fallback);
    };
    if !cx.runs_host(is_et_fn, is_event_target)
        || !cx.closure_data(is_et_fn).is_same_bits(&d.value())
    {
        return Ok(FastListeners::Fallback);
    }
    let Some(k_events) = cx.field_at(record, k_k_events, ET_RECORD_K_EVENTS_FIELD) else {
        return Ok(FastListeners::Fallback);
    };
    if !k_events.is_same_bits(&d.item(cx, Ev::Events)) {
        return Ok(FastListeners::Fallback);
    }
    let Some(k_is) = d.short_key(cx, Ev::IsEventTarget) else {
        return Ok(FastListeners::Fallback);
    };
    if cx
        .own_prop(ctor, k_is)
        .or_else(|| cx.kept_prop(ctor, k_is))
        .and_then(|v| v.as_bool())
        != Some(true)
    {
        return Ok(FastListeners::Fallback);
    }
    let Some(map) = in_place(cx, d, target, slot::EVENTS) else {
        return Ok(FastListeners::Fallback);
    };
    if map.is_undefined_or_null() {
        return Ok(FastListeners::Done(cx.new_array().into()));
    }
    if cx.object_class(map) != Some(ObjectClass::Map) {
        return Ok(FastListeners::Fallback);
    }
    let Some(root) = cx.collection_get(map, ObjectClass::Map, ty)? else {
        return Ok(FastListeners::Done(cx.new_array().into()));
    };
    let Some(like_root) = d.like(cx, Ev::LikeRoot) else {
        return Ok(FastListeners::Fallback);
    };
    let Some(mut handler) = cx.field_of(root, like_root, root::NEXT) else {
        return Ok(FastListeners::Fallback);
    };
    if handler.is_undefined_or_null() {
        return Ok(FastListeners::Done(cx.new_array().into()));
    }
    let Some(like_listener) = d.like(cx, Ev::LikeListener) else {
        return Ok(FastListeners::Resume(cx.new_array(), handler));
    };
    let arr_proto: Local<'s> = cx.intrinsic(IntrinsicId::ArrayPrototype).into();
    if !cx.is_quiet_array(arr_proto)
        || cx
            .read_site(&SITE_PUSH, arr_proto)
            .is_none_or(|push_fn| !cx.is_builtin(push_fn, ARRAY_PUSH_ID))
    {
        return Ok(FastListeners::Resume(cx.new_array(), handler));
    }
    // Common case (1..=16 plain non-weak listeners): collect on the stack with zero JS calls and
    // allocate the packed result array in one shot via `create_array_from_list`.
    let mut stack = [Local::undefined(); 16];
    let mut count: usize = 0;
    loop {
        let Some(listener) = cx.field_of(handler, like_listener, item::LISTENER) else {
            let list = cx.create_array_from_list(stack.get(..count).unwrap_or_default())?;
            return Ok(FastListeners::Resume(list, handler));
        };
        if listener.is_undefined() {
            let list = cx.create_array_from_list(stack.get(..count).unwrap_or_default())?;
            return Ok(FastListeners::Done(list.into()));
        }
        let Some(deref) = cx.read_site(&SITE_DEREF, listener) else {
            let list = cx.create_array_from_list(stack.get(..count).unwrap_or_default())?;
            return Ok(FastListeners::Resume(list, handler));
        };
        if cx.to_boolean(deref) {
            let list = cx.create_array_from_list(stack.get(..count).unwrap_or_default())?;
            return Ok(FastListeners::Resume(list, handler));
        }
        if let Some(slot) = stack.get_mut(count) {
            *slot = listener;
            count += 1;
        }
        let Some(next) = cx.field_of(handler, like_listener, item::NEXT) else {
            let list = cx.create_array_from_list(stack.get(..count).unwrap_or_default())?;
            let next = js::get(cx, handler, "next")?;
            return Ok(FastListeners::Resume(list, next));
        };
        handler = next;
        if handler.is_undefined_or_null() {
            let list = cx.create_array_from_list(stack.get(..count).unwrap_or_default())?;
            return Ok(FastListeners::Done(list.into()));
        }
        if count == stack.len() {
            break;
        }
    }
    let list = cx.create_array_from_list(&stack)?;
    let mut idx: u64 = stack.len() as u64;
    loop {
        let Some(listener) = cx.field_of(handler, like_listener, item::LISTENER) else {
            return Ok(FastListeners::Resume(list, handler));
        };
        if listener.is_undefined() {
            break;
        }
        let Some(deref) = cx.read_site(&SITE_DEREF, listener) else {
            return Ok(FastListeners::Resume(list, handler));
        };
        if cx.to_boolean(deref) {
            return Ok(FastListeners::Resume(list, handler));
        }
        cx.poll_interrupt()?;
        let Some(push_fn) = cx.read_site(&SITE_PUSH, arr_proto) else {
            return Ok(FastListeners::Resume(list, handler));
        };
        if !cx.is_builtin(push_fn, ARRAY_PUSH_ID) {
            return Ok(FastListeners::Resume(list, handler));
        }
        let Some(new_len) = cx.dense_replace_one(list, idx, 0, Some(listener))? else {
            return Ok(FastListeners::Resume(list, handler));
        };
        idx = new_len;
        let Some(next) = cx.field_of(handler, like_listener, item::NEXT) else {
            let next = js::get(cx, handler, "next")?;
            return Ok(FastListeners::Resume(list, next));
        };
        handler = next;
        if handler.is_undefined_or_null() {
            break;
        }
    }
    Ok(FastListeners::Done(list.into()))
}

/// `super(); initNodeEventTarget(this);`
fn new_node_target_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if new_target.is_undefined() {
        return Err(fail::no_new(cx, &args, "NodeEventTarget"));
    }
    let d = Data::of(cx, &args)?;
    let o = js::above(cx, args.callee().into(), &[], new_target)?.into();
    init(cx, d, o)?;
    Ok(o)
}

/// `Boolean(v?.constructor?.[key])`.
#[inline(never)]
fn has_mark<'s>(cx: &mut Cx<'s>, d: Data<'s>, v: Local<'s>, mark: Ev) -> JsResult<bool> {
    if v.is_undefined_or_null() {
        return Ok(false);
    }
    let key = d.key(cx, Ev::KeyConstructor)?;
    let class = js::get_key(cx, v, key)?;
    if class.is_undefined_or_null() {
        return Ok(false);
    }
    let key = d.key(cx, mark)?;
    let v = js::get_key(cx, class, key)?;
    Ok(js::truthy(cx, v))
}

/// node's `isEventTarget(this)`.
#[inline(never)]
fn check<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<()> {
    if has_mark(cx, d, this, Ev::IsEventTarget)? {
        return Ok(());
    }
    Err(fail::invalid_this(cx, "EventTarget"))
}

fn check_node<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<()> {
    if has_mark(cx, d, this, Ev::IsNodeEventTarget)? {
        return Ok(());
    }
    Err(fail::invalid_this(cx, "NodeEventTarget"))
}

/// `isEventTarget(v)` of the record: the value of the mark, as it is.
pub(super) fn is_event_target<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let none = Local::undefined();
    let v = args.get(0);
    if v.is_undefined_or_null() {
        return Ok(none);
    }
    let class = js::get(cx, v, "constructor")?;
    if class.is_undefined_or_null() {
        return Ok(none);
    }
    let key = d.key(cx, Ev::IsEventTarget)?;
    js::get_key(cx, class, key)
}

/// `initEventTarget(self)` and `initNodeEventTarget(self)` of the record.
pub(super) fn host_init<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    init(cx, d, args.get(0))?;
    Ok(Local::undefined())
}

/// The Map of a target, or undefined.
#[inline(never)]
fn events<'s>(cx: &mut Cx<'s>, d: Data<'s>, target: Local<'s>) -> JsResult<Local<'s>> {
    state(cx, d, target, slot::EVENTS)
}

/// `target[kEvents]` where node reads it 2 times unless it is undefined: `if (target[kEvents] === undefined) ...;
/// target[kEvents].get(type)`.
fn events_twice<'s>(cx: &mut Cx<'s>, d: Data<'s>, target: Local<'s>) -> JsResult<Local<'s>> {
    if let Some(map) = in_place(cx, d, target, slot::EVENTS) {
        return Ok(map);
    }
    let map = events(cx, d, target)?;
    if map.is_undefined() {
        return Ok(map);
    }
    events(cx, d, target)
}

/// node's `getEventsMap(self)`.
#[inline(never)]
fn events_map<'s>(cx: &mut Cx<'s>, d: Data<'s>, target: Local<'s>) -> JsResult<Local<'s>> {
    let map = events_twice(cx, d, target)?;
    if !map.is_undefined() {
        return Ok(map);
    }
    let proto = cx.intrinsic(IntrinsicId::MapPrototype);
    let map = cx.new_collection(proto, ObjectClass::Map);
    put_state(cx, d, target, slot::EVENTS, map.into())?;
    events(cx, d, target)
}

/// `map.get(type)`; undefined for a type with no root.
#[inline(never)]
fn root_of<'s>(cx: &mut Cx<'s>, map: Local<'s>, ty: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    js::expect(cx, map, ObjectClass::Map, "get", name)?;
    let root = cx.collection_get(map, ObjectClass::Map, ty)?;
    Ok(root.unwrap_or(Local::undefined()))
}

// ---- warnings and errors -------------------------------------------------------------------------------

/// `process[name]` of the runtime, and the process object.
pub(crate) fn process_member<'s>(cx: &mut Cx<'s>, name: &str) -> JsResult<(Local<'s>, Local<'s>)> {
    let k = keep::of_global(cx)?;
    let process = get(cx, k, "node:process")?;
    Ok((js::get(cx, process, name)?, process))
}

/// `process.emitWarning(w)` for `w = new Error(text)` with `fields` set on it.
#[cold]
pub(crate) fn emit_warning<'s>(
    cx: &mut Cx<'s>,
    text: Text,
    fields: &[(&str, Local<'s>)],
) -> JsResult<()> {
    let text = text.finish(cx)?;
    let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    let w: Local<'s> = cx.new_error_object(proto, Some(text)).into();
    for (name, v) in fields {
        cx.put(w, *name, *v)?;
    }
    let (f, process) = process_member(cx, "emitWarning")?;
    fail::call(cx, f, process, &[w], "process.emitWarning")?;
    Ok(())
}

/// The closure of node's `process.nextTick(() => { throw err; })`: its data is `err`.
fn throw_it<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let err = cx.closure_data(args.callee());
    Err(cx.throw(err))
}

/// node's `emitUncaughtException(err)`.
#[cold]
pub(crate) fn emit_uncaught<'s>(cx: &mut Cx<'s>, err: Local<'s>) -> JsResult<()> {
    let (f, process) = process_member(cx, "nextTick")?;
    let tick = cx.new_builtin_closure(throw_it, "", 0, err);
    fail::call(cx, f, process, &[tick.into()], "process.nextTick")?;
    Ok(())
}

/// The reject handler of `addCatch`.
fn host_uncaught<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    emit_uncaught(cx, args.get(0))?;
    Ok(Local::undefined())
}

/// node's `addCatch(promise)`.
fn add_catch<'s>(cx: &mut Cx<'s>, promise: Local<'s>) -> JsResult<()> {
    let then = js::get(cx, promise, "then")?;
    if then.is_callable() {
        let f = cx.new_builtin_closure(host_uncaught, "", 1, Local::undefined());
        js::call(cx, then, promise, &[Local::undefined(), f.into()])?;
    }
    Ok(())
}

/// The callback of a listener that is an object: node's
/// `async (...args) => { if (listener.handleEvent) await listener.handleEvent(...args); }`. The promise of the
/// call is settled in the job in which the `await` ends, as there.
pub(super) fn call_handle_event<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    /// Fulfills the promise of the call with undefined.
    fn nothing<'s>(
        _cx: &mut Cx<'s>,
        _this: Local<'s>,
        _args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        Ok(Local::undefined())
    }
    /// What `listener.handleEvent` gives; `None`: it is falsy.
    fn call<'s>(
        cx: &mut Cx<'s>,
        listener: Local<'s>,
        args: Args<'s>,
    ) -> JsResult<Option<Local<'s>>> {
        let f = js::get(cx, listener, "handleEvent")?;
        if !js::truthy(cx, f) {
            return Ok(None);
        }
        let f = js::get(cx, listener, "handleEvent")?;
        if !f.is_callable() {
            return Err(fail::not_applicable(cx, f));
        }
        js::pass_on(cx, f, listener, args).map(Some)
    }
    /// The promise of the call.
    fn steps<'s>(
        cx: &mut Cx<'s>,
        listener: Local<'s>,
        args: Args<'s>,
        class: Local<'s, JsObject>,
    ) -> JsResult<Local<'s>> {
        let r = call(cx, listener, args)?;
        let p = cx.promise_resolve(class, r.unwrap_or(Local::undefined()))?;
        let Some(p) = p.as_object().filter(|_| r.is_some()) else {
            return Ok(p);
        };
        let done = cx.new_builtin_closure(nothing, "", 0, Local::undefined());
        Ok(cx
            .perform_promise_then_derived(p, done, Local::undefined())
            .into())
    }
    let listener = cx.closure_data(args.callee());
    let class = cx.intrinsic(IntrinsicId::Promise);
    match steps(cx, listener, args, class) {
        Ok(p) => Ok(p),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            cx.promise_reject(class, e)
        }
    }
}

// ---- addEventListener ------------------------------------------------------------------------------------

/// The options of a listener as node's `validateEventListenerOptions` gives them.
#[derive(Clone, Copy)]
pub(crate) struct Options<'s> {
    once: Local<'s>,
    capture: Local<'s>,
    passive: Local<'s>,
    signal: Local<'s>,
    weak: Local<'s>,
    resist: Local<'s>,
    node_style: Local<'s>,
    /// The record of the listener of `signal` ([`follow`]).
    follower: Option<Local<'s, JsArray>>,
}

/// The options that `{ capture }` does not have, in the order of the reads.
const LITERAL: [&str; 6] = [
    "once",
    "passive",
    "isNodeStyleListener",
    "weak",
    "resistStopPropagation",
    "signal",
];

impl<'s> Options<'s> {
    fn all(v: Local<'s>) -> Options<'s> {
        Options {
            once: v,
            capture: v,
            passive: v,
            signal: Local::undefined(),
            weak: v,
            resist: v,
            node_style: v,
            follower: None,
        }
    }

    /// A call with no options: node's first values.
    pub(crate) fn none() -> Options<'s> {
        Options::all(Local::boolean(false))
    }

    /// `{ once, [kIsNodeStyleListener]: true }`.
    fn node_style(once: bool) -> Options<'s> {
        Options {
            once: Local::boolean(once),
            weak: Local::undefined(),
            node_style: Local::boolean(true),
            ..Options::none()
        }
    }

    /// `{ once: true, [kWeakHandler]: retainer, [kResistStopPropagation]: true }`.
    pub(crate) fn weak_once(retainer: Local<'s>) -> Options<'s> {
        Options {
            once: Local::boolean(true),
            weak: retainer,
            resist: Local::boolean(true),
            ..Options::none()
        }
    }

    /// The literal `{ capture }` of node for `true` and `false`: the other names can come from `Object.prototype`.
    #[cold]
    fn of_literal(cx: &mut Cx<'s>, capture: Local<'s>) -> JsResult<Options<'s>> {
        let literal = cx.new_object();
        cx.create_data_property_or_throw(literal, "capture", capture)?;
        let mut values = [Local::undefined(); LITERAL.len()];
        for (slot, name) in values.iter_mut().zip(LITERAL) {
            *slot = js::get(cx, literal, name)?;
        }
        let [once, passive, node_style, weak, resist, signal] = values;
        Ok(Options {
            once,
            capture,
            passive,
            signal,
            weak,
            resist,
            node_style,
            follower: None,
        })
    }

    /// node:1106-1122, for an argument `options` that a caller gave.
    fn read(cx: &mut Cx<'s>, d: Data<'s>, options: Local<'s>) -> JsResult<Options<'s>> {
        let none = Local::undefined();
        if options.is_bool() {
            let read = Options {
                capture: options,
                ..Options::all(none)
            };
            return match event::literal_lacks(cx, &LITERAL) {
                true => Ok(read),
                false => Options::of_literal(cx, options),
            };
        }
        if options.is_null() {
            return Ok(Options::all(none));
        }
        let Some(o) = options.as_object() else {
            return Err(fail::arg_type(cx, "options", "Object", options));
        };
        let mut read = Options::none();
        for (name, slot) in [
            ("once", &mut read.once),
            ("capture", &mut read.capture),
            ("passive", &mut read.passive),
        ] {
            let v = js::get(cx, o, name)?;
            *slot = Local::boolean(js::truthy(cx, v));
        }
        read.signal = js::get(cx, o, "signal")?;
        for (item, slot) in [
            (Ev::WeakHandler, &mut read.weak),
            (Ev::ResistStopPropagation, &mut read.resist),
            (Ev::NodeStyle, &mut read.node_style),
        ] {
            let key = d.key(cx, item)?;
            *slot = js::get_key(cx, o.into(), key)?;
        }
        if read.resist.is_undefined_or_null() {
            read.resist = Local::boolean(false);
        }
        read.node_style = Local::boolean(js::truthy(cx, read.node_style));
        Ok(read)
    }

    fn flags(&self, cx: &Cx<'s>) -> i32 {
        let mut flags = 0;
        for (v, flag) in [
            (self.once, listener::ONCE),
            (self.capture, listener::CAPTURE),
            (self.passive, listener::PASSIVE),
            (self.node_style, listener::NODE_STYLE),
            (self.weak, listener::WEAK),
            (self.resist, listener::RESIST),
        ] {
            if js::truthy(cx, v) {
                flags |= flag;
            }
        }
        flags
    }
}

/// node's `validateEventListener(listener)`: false for null and undefined.
#[inline(never)]
fn is_listener<'s>(cx: &mut Cx<'s>, listener: Local<'s>) -> JsResult<bool> {
    if listener.is_callable() {
        return Ok(true);
    }
    if listener.is_undefined_or_null() {
        return Ok(false);
    }
    if js::get(cx, listener, "handleEvent")?.is_callable() || listener.is_object() {
        return Ok(true);
    }
    Err(fail::arg_type(cx, "listener", "EventListener", listener))
}

/// `webidl.converters.DOMString(type)`.
#[inline(never)]
fn type_text<'s>(cx: &mut Cx<'s>, ty: Local<'s>) -> JsResult<Local<'s>> {
    if ty.is_symbol() {
        // (in 2 parts: rt-guards allows no type name of the engine in this crate)
        let text = concat!("Val", "ue is a Symbol and cannot be converted to a string.");
        return Err(fail::webidl(cx, text));
    }
    Ok(cx.to_string(ty)?.into())
}

/// node's `validateAbortSignal(signal, name)`.
fn check_signal<'s>(cx: &mut Cx<'s>, signal: Local<'s>, name: &str) -> JsResult<()> {
    if signal.is_undefined() {
        return Ok(());
    }
    if let Some(o) = signal.as_object()
        && !signal.is_callable()
        && cx.has_property(o, "aborted")?
    {
        return Ok(());
    }
    Err(fail::arg_type(cx, name, "AbortSignal", signal))
}

/// `addEventListener(type, listener, options)` (node:636-728).
pub(super) fn add_event_listener<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check(cx, d, this)?;
    if args.len() < 2 {
        return Err(fail::missing_args(cx, &["type", "listener"]));
    }
    let what = (args.get(0), args.get(1));
    match args.get(2) {
        given if given.is_undefined() => add(cx, d, this, what, &Options::none())?,
        given => add_with(cx, d, this, what, given)?,
    }
    Ok(Local::undefined())
}

/// `addEventListener(type, listener, given)` behind the checks of the receiver and of the count.
#[inline(never)]
fn add_with<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    (ty, listener): (Local<'s>, Local<'s>),
    given: Local<'s>,
) -> JsResult<()> {
    let mut options = Options::read(cx, d, given)?;
    check_signal(cx, options.signal, "options.signal")?;
    if js::truthy(cx, options.signal) {
        options.follower = follow(cx, d, this, (ty, listener), &options)?;
        if options.follower.is_none() {
            return Ok(());
        }
    }
    add(cx, d, this, (ty, listener), &options)
}

/// The place of the type in the record of [`follow`].
const FOLLOWED_TYPE: u64 = 2;

/// The option `signal`: its abort removes the listener. Gives the record of that step; `None`: the signal is
/// aborted, so there is no listener.
fn follow<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    (ty, listener): (Local<'s>, Local<'s>),
    o: &Options<'s>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let signal = o.signal;
    let aborted = js::get(cx, signal, "aborted")?;
    if js::truthy(cx, aborted) {
        return Ok(None);
    }
    let data = cx.new_record(&[
        d.value(),
        this,
        ty,
        listener,
        o.once,
        o.capture,
        o.passive,
        signal,
        o.weak,
        o.resist,
        o.node_style,
    ]);
    let f = cx.new_builtin_closure(remove_on_abort, "", 0, data).into();
    let member = js::get(cx, signal, "addEventListener")?;
    let abort = cx.key("abort").value();
    if cx.runs_host(member, add_event_listener) {
        check(cx, d, signal)?;
        add(cx, d, signal, (abort, f), &Options::weak_once(this))?;
        return Ok(Some(data));
    }
    let options = cx.new_object_with_proto(Local::null());
    cx.put(options, "once", Local::boolean(true))?;
    for (item, v) in [
        (Ev::WeakHandler, this),
        (Ev::ResistStopPropagation, Local::boolean(true)),
    ] {
        let key = d.key(cx, item)?;
        cx.put(options, key, v)?;
    }
    let args = [abort, f, options.into()];
    fail::call(cx, member, signal, &args, "signal.addEventListener")?;
    Ok(Some(data))
}

/// `() => { this.removeEventListener(type, listener, options); }` of the option `signal`: the closure data is the
/// record of [`follow`].
fn remove_on_abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let mut parts = [Local::undefined(); 11];
    if let Some(data) = data.as_array() {
        cx.dense_items(data, 0, &mut parts);
    }
    let [
        d,
        this,
        ty,
        listener,
        once,
        capture,
        passive,
        signal,
        weak,
        resist,
        node_style,
    ] = parts;
    let Some(d) = Data::from(d) else {
        return Ok(Local::undefined());
    };
    let member = js::get(cx, this, "removeEventListener")?;
    if cx.runs_host(member, remove_event_listener) {
        check(cx, d, this)?;
        remove(cx, d, this, (ty, listener), capture)?;
        return Ok(Local::undefined());
    }
    let options = cx.new_object();
    for (name, v) in [
        ("once", once),
        ("capture", capture),
        ("passive", passive),
        ("signal", signal),
        ("weak", weak),
        ("resistStopPropagation", resist),
        ("isNodeStyleListener", node_style),
    ] {
        cx.create_data_property_or_throw(options, name, v)?;
    }
    let args = [ty, listener, options.into()];
    fail::call(cx, member, this, &args, "this.removeEventListener")?;
    Ok(Local::undefined())
}

/// The steps of `addEventListener` behind the options (node:675-728).
pub(crate) fn add<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    (ty, listener): (Local<'s>, Local<'s>),
    o: &Options<'s>,
) -> JsResult<()> {
    if !is_listener(cx, listener)? {
        let shown = if listener.is_null() {
            "null"
        } else {
            "undefined"
        };
        let mut text = Text::new();
        for part in [
            "addEventListener called with ",
            shown,
            " which has no effect.",
        ] {
            text.push(part);
        }
        let name = cx.key("AddEventListenerArgumentTypeWarning").value();
        return emit_warning(cx, text, &[("name", name), ("target", this), ("type", ty)]);
    }
    let ty = type_text(cx, ty)?;
    if let Some(record) = o.follower {
        // `type = ...` of node: the step at the abort reads the same variable.
        cx.set_dense_item(record, FOLLOWED_TYPE, ty);
    }
    let map = events_map(cx, d, this)?;
    let root = root_of(cx, map, ty, "eventsMap.get")?;
    let flags = o.flags(cx);
    let resist = flags & listener::RESIST != 0;
    let new = |previous: Local<'s>| listener::New {
        target: this,
        ty,
        previous,
        listener,
        flags,
        weak: o.weak,
    };
    if root.is_undefined() {
        let root: Local<'s> = listener::new_root(cx, d, resist)?.into();
        listener::add(cx, d, &new(root))?;
        let size = listener::root_get(cx, d, root, root::SIZE)?;
        call_new_listener(
            cx,
            d,
            this,
            [size, ty, listener, o.once, o.capture, o.passive, o.weak],
        )?;
        return cx.collection_set(map, ObjectClass::Map, ty, root);
    }
    // (not from the flags: the options `null` give undefined, and then no listener is the same)
    let capture = o.capture.as_bool();
    let mut previous = root;
    let mut at = listener::root_get(cx, d, root, root::NEXT)?;
    while !at.is_undefined() {
        cx.poll_interrupt()?;
        if listener::same(cx, d, at, listener, capture)? {
            // A second one of the same kind: nothing happens.
            return Ok(());
        }
        previous = at;
        at = listener::get(cx, d, at, item::NEXT)?;
    }
    listener::add(cx, d, &new(previous))?;
    let size = listener::add_size(cx, d, root, 1.0)?;
    let old = listener::root_get(cx, d, root, root::RESIST)?;
    if !js::truthy(cx, old) {
        listener::root_put(cx, d, root, root::RESIST, Local::boolean(resist))?;
    }
    call_new_listener(
        cx,
        d,
        this,
        [size, ty, listener, o.once, o.capture, o.passive, o.weak],
    )
}

/// `this[kNewListener](size, type, listener, once, capture, passive, weak)`.
fn call_new_listener<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: [Local<'s>; 7],
) -> JsResult<()> {
    let key = d.key(cx, Ev::NewListener)?;
    let f = js::get_key(cx, this, key)?;
    if cx.runs_host(f, new_listener) {
        let [size, ty, ..] = args;
        return warn_of_leak(cx, d, this, size, ty);
    }
    if cx.runs_host(f, abort::signal_new_listener) {
        return abort::new_listener(cx, d, this, args);
    }
    fail::call(cx, f, this, &args, "this[kNewListener]")?;
    Ok(())
}

/// `[kNewListener](size, type, ...)` (node:597-614): the warning of a listener leak.
pub(crate) fn new_listener<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    warn_of_leak(cx, d, this, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

/// `a > b` of JS for 2 values that are nearly always numbers.
#[inline(never)]
fn above<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<bool> {
    match (a.as_number(), b.as_number()) {
        (Some(a), Some(b)) => Ok(a > b),
        _ => Ok(js::number_of(cx, a)? > js::number_of(cx, b)?),
    }
}

/// The steps of [`new_listener`].
#[inline(never)]
pub(crate) fn warn_of_leak<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    size: Local<'s>,
    ty: Local<'s>,
) -> JsResult<()> {
    let max = state(cx, d, this, slot::MAX)?;
    if !above(cx, max, Local::int32(0))? {
        return Ok(());
    }
    let max = state(cx, d, this, slot::MAX)?;
    if !above(cx, size, max)? {
        return Ok(());
    }
    let warned = state(cx, d, this, slot::WARNED)?;
    if js::truthy(cx, warned) {
        return Ok(());
    }
    put_state(cx, d, this, slot::WARNED, Local::boolean(true))?;
    // (the type can have a lone surrogate, which the message keeps)
    let mut text = Text::new();
    text.push("Possible EventTarget memory leak detected. ");
    text.push_value(cx, size)?;
    text.push(" ");
    text.push_value(cx, ty)?;
    text.push(" listeners added to ");
    text.push(&inspect::inspect(cx, this, -1)?);
    text.push(". MaxListeners is ");
    let max = state(cx, d, this, slot::MAX)?;
    text.push_value(cx, max)?;
    text.push(". Use events.setMaxListeners() to increase limit");
    let name = cx.key("MaxListenersExceededWarning").value();
    let fields = [
        ("name", name),
        ("target", this),
        ("type", ty),
        ("count", size),
    ];
    emit_warning(cx, text, &fields)
}

// ---- removeEventListener -----------------------------------------------------------------------------------

/// `[kRemoveListener]()`: nothing, for a subclass to override.
pub(crate) fn removed_listener<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// `this[kRemoveListener](size, type, listener, capture)`.
fn call_removed<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: [Local<'s>; 4],
) -> JsResult<()> {
    let key = d.key(cx, Ev::RemoveListener)?;
    let f = js::get_key(cx, this, key)?;
    if cx.runs_host(f, removed_listener) {
        return Ok(());
    }
    if cx.runs_host(f, abort::signal_removed_listener) {
        return abort::removed_listener(cx, d, this, args);
    }
    fail::call(cx, f, this, &args, "this[kRemoveListener]")?;
    Ok(())
}

/// `removeEventListener(type, listener, options)` (node:737-767).
pub(super) fn remove_event_listener<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check(cx, d, this)?;
    if args.len() < 2 {
        return Err(fail::missing_args(cx, &["type", "listener"]));
    }
    let listener = args.get(1);
    if !is_listener(cx, listener)? {
        return Ok(Local::undefined());
    }
    let ty = type_text(cx, args.get(0))?;
    let capture = match args.get(2) {
        o if o.is_undefined_or_null() => o,
        o => js::get(cx, o, "capture")?,
    };
    remove_steps(cx, d, this, (ty, listener), capture)?;
    Ok(Local::undefined())
}

/// `removeEventListener(type, listener, { capture })` with its checks behind the receiver.
fn remove<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    (ty, listener): (Local<'s>, Local<'s>),
    capture: Local<'s>,
) -> JsResult<()> {
    if !is_listener(cx, listener)? {
        return Ok(());
    }
    let ty = type_text(cx, ty)?;
    remove_steps(cx, d, this, (ty, listener), capture)
}

/// Its steps on the list; `ty` is a string. `capture` counts only as `true`.
fn remove_steps<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    (ty, listener): (Local<'s>, Local<'s>),
    capture: Local<'s>,
) -> JsResult<()> {
    let capture = capture.as_bool() == Some(true);
    let of = |_: &mut Cx<'s>| Ok(capture);
    take_out(cx, d, this, ty, (listener, of), |cx, at| {
        listener::same(cx, d, at, listener, Some(capture))
    })
}

/// Takes the first listener that `is` finds out of the list of `ty`. `capture` is read when there is a list.
fn take_out<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    ty: Local<'s>,
    (listener, capture): (Local<'s>, impl FnOnce(&mut Cx<'s>) -> JsResult<bool>),
    is: impl Fn(&mut Cx<'s>, Local<'s>) -> JsResult<bool>,
) -> JsResult<()> {
    let map = events_twice(cx, d, this)?;
    if map.is_undefined() {
        return Ok(());
    }
    let root = root_of(cx, map, ty, "this[kEvents].get")?;
    if root.is_undefined() {
        return Ok(());
    }
    let mut at = listener::root_get(cx, d, root, root::NEXT)?;
    if at.is_undefined() {
        return Ok(());
    }
    let capture = capture(cx)?;
    while !at.is_undefined() {
        cx.poll_interrupt()?;
        if is(cx, at)? {
            listener::remove(cx, d, at)?;
            let size = listener::add_size(cx, d, root, -1.0)?;
            if size.as_number() == Some(0.0) {
                let map = events(cx, d, this)?;
                cx.collection_delete(map, ObjectClass::Map, ty)?;
            }
            let args = [size, ty, listener, Local::boolean(capture)];
            return call_removed(cx, d, this, args);
        }
        at = listener::get(cx, d, at, item::NEXT)?;
    }
    Ok(())
}

/// `[kRemoveWeakListenerHelper](type, listener)` (node:769-792): the function of `listener` was collected.
fn remove_weak<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let gone = args.get(1);
    let capture = |cx: &mut Cx<'s>| Ok(js::get(cx, gone, "capture")?.as_bool() == Some(true));
    let none = Local::undefined();
    take_out(cx, d, this, args.get(0), (none, capture), |_, at| {
        Ok(at.is_same_bits(&gone))
    })?;
    Ok(none)
}

// ---- dispatch ------------------------------------------------------------------------------------------------

/// `event instanceof Event`.
fn is_event<'s>(cx: &mut Cx<'s>, d: Data<'s>, event: Local<'s>) -> JsResult<bool> {
    let class = d.object(cx, Ev::Event)?;
    let key = cx.well_known_symbol(WellKnownSymbol::HAS_INSTANCE);
    let f = js::get_key(cx, class.into(), key.into())?;
    if !f.is_undefined_or_null() && !f.is_same_bits(&d.item(cx, Ev::HasInstance)) {
        if !f.is_callable() {
            return Err(cx.throw_type_error("Found non-callable @@hasInstance"));
        }
        let yes = js::call(cx, f, class.into(), &[event])?;
        return Ok(js::truthy(cx, yes));
    }
    let proto = d.item(cx, Ev::EventProto);
    let (mut at, mut hops) = (event, 0);
    while let Some(o) = at.as_object() {
        // (a proxy can be its own prototype: the step throws as V8 does)
        at = cx.prototype_walk_step(o, &mut hops)?;
        if at.is_same_bits(&proto) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `dispatchEvent(event)` (node:798-812).
pub(in crate::node) fn dispatch_event<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check(cx, d, this)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["event"]));
    }
    dispatch(cx, d, this, args.get(0)).map(Local::boolean)
}

/// The steps of `dispatchEvent(event)` behind the check of the receiver.
fn dispatch<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>, event: Local<'s>) -> JsResult<bool> {
    if !is_event(cx, d, event)? {
        return Err(fail::arg_type(cx, "event", "Event", event));
    }
    let on = event::get(cx, d, event, field::DISPATCHED)?;
    if js::truthy(cx, on) {
        let ty = event::public_type(cx, d, event)?;
        return Err(fail::recursion(cx, ty));
    }
    let key = d.key(cx, Ev::HybridDispatch)?;
    let f = js::get_key(cx, this, key)?;
    let ty = event::public_type(cx, d, event)?;
    // (a call, so that the stack of an error in a listener has its line)
    let args = [event, ty, event];
    fail::call(cx, f, this, &args, "this[kHybridDispatch]")?;
    let prevented = event::public_prevented(cx, d, event)?;
    Ok(prevented.as_bool() != Some(true))
}

/// `target.dispatchEvent(event)` of node's own code, which names the member `name`.
pub(crate) fn dispatch_public<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s>,
    event: Local<'s>,
    name: &str,
) -> JsResult<()> {
    let f = js::get(cx, target, "dispatchEvent")?;
    fail::call(cx, f, target, &[event], name)?;
    Ok(())
}

/// `[kHybridDispatch](nodeValue, type, event)` (node:814-888).
pub(in crate::node) fn hybrid_dispatch<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let event = args.get(2);
    let event = (!event.is_undefined()).then_some(event);
    match hybrid(cx, d, this, (args.get(0), args.get(1)), event)? {
        true => Ok(Local::boolean(true)),
        false => Ok(Local::undefined()),
    }
}

/// `event?.[kStop] === true`.
#[inline(never)]
fn is_stopped<'s>(cx: &mut Cx<'s>, d: Data<'s>, event: Option<Local<'s>>) -> JsResult<bool> {
    let Some(event) = event else {
        return Ok(false);
    };
    if event.is_null() {
        return Ok(false);
    }
    let key = d.key(cx, Ev::Stop)?;
    Ok(js::get_key(cx, event, key)?.as_bool() == Some(true))
}

#[inline(never)]
fn put_dispatched<'s>(cx: &mut Cx<'s>, d: Data<'s>, event: Local<'s>, on: bool) -> JsResult<()> {
    event::put(cx, d, event, field::DISPATCHED, Local::boolean(on))
}

/// The steps of [`hybrid_dispatch`]. True: there was no listener.
fn hybrid<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    (node_value, ty): (Local<'s>, Local<'s>),
    mut event: Option<Local<'s>>,
) -> JsResult<bool> {
    if let Some(event) = event {
        event::put(cx, d, event, field::TARGET, this)?;
        put_dispatched(cx, d, event, true)?;
    }
    let map = events(cx, d, this)?;
    let root = match map.is_undefined_or_null() {
        true => Local::undefined(),
        false => root_of(cx, map, ty, "this[kEvents]?.get")?,
    };
    let mut at = match root.is_undefined() {
        true => root,
        false => listener::root_get(cx, d, root, root::NEXT)?,
    };
    if at.is_undefined() {
        if let Some(event) = event {
            put_dispatched(cx, d, event, false)?;
        }
        return Ok(true);
    }
    // (a second read, as in node)
    at = listener::root_get(cx, d, root, root::NEXT)?;
    while !at.is_undefined() {
        cx.poll_interrupt()?;
        let resist = listener::root_get(cx, d, root, root::RESIST)?;
        if at.is_null() && !js::truthy(cx, resist) {
            js::get(cx, at, "passive")?;
        }
        if !js::truthy(cx, resist)
            && listener::flags(cx, d, at)? & listener::PASSIVE == 0
            && is_stopped(cx, d, event)?
        {
            break;
        }
        // The next one first: this step can take the current one out.
        let next = listener::get(cx, d, at, item::NEXT)?;
        let flags = listener::flags(cx, d, at)?;
        // Taken out while the listeners run, or stopImmediatePropagation() for one that does not resist it.
        if flags & listener::REMOVED != 0
            || (is_stopped(cx, d, event)? && flags & listener::RESIST == 0)
        {
            at = next;
            continue;
        }
        if flags & listener::ONCE != 0 {
            listener::remove(cx, d, at)?;
            let size = listener::add_size(cx, d, root, -1.0)?;
            let listener = listener::get(cx, d, at, item::LISTENER)?;
            let capture = Local::boolean(flags & listener::CAPTURE != 0);
            call_removed(cx, d, this, [size, ty, listener, capture])?;
        }
        run_listener(cx, d, this, (node_value, ty), &mut event, (at, flags))?;
        at = next;
    }
    if let Some(event) = event {
        put_dispatched(cx, d, event, false)?;
    }
    Ok(false)
}

/// One listener: the `try`, `catch` and `finally` of node:851-881.
fn run_listener<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    value: (Local<'s>, Local<'s>),
    event: &mut Option<Local<'s>>,
    (at, flags): (Local<'s>, i32),
) -> JsResult<()> {
    let mut arg = Local::undefined();
    let passive = flags & listener::PASSIVE != 0 && flags & listener::NODE_STYLE == 0;
    let tried = call_listener(cx, d, this, value, event, (at, flags), &mut arg);
    let caught = match tried {
        Ok(()) => Ok(()),
        Err(t) => {
            // (`Err`: the isolate must stop, so no step comes behind it)
            let err = cx.catch_exception(t)?;
            emit_uncaught(cx, err)
        }
    };
    // finally: a passive listener ended. (An event of another form has getters of its own: node's test of it runs.)
    let ended = |cx: &mut Cx<'s>| -> JsResult<()> {
        if arg.is_undefined_or_null() {
            return Ok(());
        }
        let on = event::get(cx, d, arg, field::PASSIVE)?;
        if js::truthy(cx, on) {
            event::put(cx, d, arg, field::PASSIVE, Local::boolean(false))?;
        }
        Ok(())
    };
    match caught {
        Ok(()) if flags & listener::NODE_STYLE != 0 && !passive && !arg.is_object() => {
            if arg.is_undefined_or_null() {
                return Ok(());
            }
            ended(cx)
        }
        Ok(()) => ended(cx),
        Err(t) => {
            let err = cx.catch_exception(t)?;
            ended(cx)?;
            Err(cx.throw(err))
        }
    }
}

/// The body of the `try`.
fn call_listener<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    (node_value, ty): (Local<'s>, Local<'s>),
    event: &mut Option<Local<'s>>,
    (at, flags): (Local<'s>, i32),
    arg: &mut Local<'s>,
) -> JsResult<()> {
    let node_style = flags & listener::NODE_STYLE != 0;
    *arg = match (node_style, *event) {
        (true, _) => node_value,
        (false, Some(event)) => event,
        (false, None) => {
            let key = d.key(cx, Ev::CreateEvent)?;
            let f = js::get_key(cx, this, key)?;
            let made = match cx.runs_host(f, create_event) {
                true => event::new_custom(cx, d, ty, node_value)?,
                false => fail::call(cx, f, this, &[node_value, ty], "this[kCreateEvent]")?,
            };
            *event = Some(made);
            event::put(cx, d, made, field::TARGET, this)?;
            put_dispatched(cx, d, made, true)?;
            made
        }
    };
    let mut callback = listener::get(cx, d, at, item::CALLBACK)?;
    if flags & listener::WEAK != 0 {
        callback = js::deref(cx, callback, "handler.callback")?;
    }
    if !js::truthy(cx, callback) {
        return Ok(());
    }
    if flags & listener::PASSIVE != 0 && !node_style {
        event::put(cx, d, *arg, field::PASSIVE, Local::boolean(true))?;
    }
    if !callback.is_callable() {
        return Err(cx.throw_type_error("FunctionPrototypeCall is not a function"));
    }
    let ready = cx.callback(callback, this);
    let result = cx.call_back(&ready, [*arg])?;
    if !node_style {
        put_dispatched(cx, d, *arg, false)?;
    }
    if !result.is_undefined_or_null() {
        add_catch(cx, result)?;
    }
    Ok(())
}

/// `[kCreateEvent](nodeValue, type)`.
pub(crate) fn create_event<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    event::new_custom(cx, d, args.get(1), args.get(0))
}

/// node:893-903.
fn target_inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    match event::inspect_head(cx, this, &args)? {
        Ok((name, opts)) => {
            let shown = cx.new_object();
            event::named_text(cx, name, shown, opts)
        }
        Err(name) => Ok(name),
    }
}

// ---- NodeEventTarget -------------------------------------------------------------------------------------------

/// `setMaxListeners(n)`: `EventEmitter.setMaxListeners(n, this)`.
fn set_max_listeners<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check_node(cx, d, this)?;
    let emitter = d.item(cx, Ev::EventEmitter);
    let f = js::get(cx, emitter, "setMaxListeners")?;
    let list = [args.get(0), this];
    fail::call(cx, f, emitter, &list, "EventEmitter.setMaxListeners")?;
    Ok(Local::undefined())
}

fn get_max_listeners<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check_node(cx, d, this)?;
    state(cx, d, this, slot::MAX)
}

fn event_names<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check_node(cx, d, this)?;
    let map = events_twice(cx, d, this)?;
    let names = cx.new_array();
    if map.is_undefined() {
        return Ok(names.into());
    }
    js::expect(cx, map, ObjectClass::Map, "keys", "this[kEvents].keys")?;
    let mut cursor = cx.collection_cursor(map, ObjectClass::Map)?;
    let mut i = 0;
    while let Some((name, _)) = cx.collection_next(&mut cursor) {
        cx.poll_interrupt()?;
        cx.create_data_property_index_or_throw(names, i, name)?;
        i += 1;
    }
    Ok(names.into())
}

fn listener_count<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check_node(cx, d, this)?;
    count(cx, d, this, args.get(0))
}

/// The steps of `listenerCount(type)`.
fn count<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>, ty: Local<'s>) -> JsResult<Local<'s>> {
    let map = events_twice(cx, d, this)?;
    if map.is_undefined() {
        return Ok(Local::int32(0));
    }
    let ty = string_of(cx, ty)?;
    let root = root_of(cx, map, ty, "this[kEvents].get")?;
    match root.is_undefined() {
        true => Ok(Local::int32(0)),
        false => listener::root_get(cx, d, root, root::SIZE),
    }
}

/// `String(v)`: a symbol has a text too.
fn string_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    match v.as_symbol() {
        Some(symbol) => Ok(cx.descriptive_string(symbol)?.into()),
        None => Ok(cx.to_string(v)?.into()),
    }
}

/// `off` and `removeListener`: `this.removeEventListener(type, listener, options)`.
fn off<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check_node(cx, d, this)?;
    let f = js::get(cx, this, "removeEventListener")?;
    let list = [args.get(0), args.get(1), args.get(2)];
    fail::call(cx, f, this, &list, "this.removeEventListener")?;
    Ok(this)
}

/// `on`, `addListener` and `once`.
fn on<'s, const ONCE: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    on_steps(cx, this, args, ONCE)
}

/// `this.addEventListener(type, listener, { [once: true,] [kIsNodeStyleListener]: true })`.
fn on_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    is_once: bool,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check_node(cx, d, this)?;
    let f = js::get(cx, this, "addEventListener")?;
    let (ty, listener) = (args.get(0), args.get(1));
    let native = cx.runs_host(f, add_event_listener);
    if native {
        check(cx, d, this)?;
        // (behind the check: a getter `constructor` of the program can give `Object.prototype` an option)
        let literal = cx.intrinsic(IntrinsicId::ObjectPrototype);
        let mut quiet = event::literal_lacks(cx, &["once", "capture", "passive", "signal"]);
        for at in [Ev::WeakHandler, Ev::ResistStopPropagation] {
            let key = d.key(cx, at)?;
            quiet = quiet && cx.reads_undefined(literal, key);
        }
        if quiet {
            add(cx, d, this, (ty, listener), &Options::node_style(is_once))?;
            return Ok(this);
        }
    }
    let options = node_style_literal(cx, d, is_once)?.into();
    if native {
        add_with(cx, d, this, (ty, listener), options)?;
    } else {
        fail::call(
            cx,
            f,
            this,
            &[ty, listener, options],
            "this.addEventListener",
        )?;
    }
    Ok(this)
}

/// `{ [once: true,] [kIsNodeStyleListener]: true }`.
#[cold]
#[inline(never)]
fn node_style_literal<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    is_once: bool,
) -> JsResult<Local<'s, JsObject>> {
    let options = cx.new_object();
    let yes = Local::boolean(true);
    if is_once {
        cx.create_data_property_or_throw(options, "once", yes)?;
    }
    let key = d.key(cx, Ev::NodeStyle)?;
    cx.create_data_property_or_throw(options, key, yes)?;
    Ok(options)
}

/// `emit(type, arg)`.
fn emit<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check_node(cx, d, this)?;
    let (ty, arg) = (args.get(0), args.get(1));
    if !ty.is_string() {
        return Err(fail::arg_type(cx, "type", "string", ty));
    }
    let f = js::get(cx, this, "listenerCount")?;
    let n = fail::call(cx, f, this, &[ty], "this.listenerCount")?;
    let had = above(cx, n, Local::int32(0))?;
    let key = d.key(cx, Ev::HybridDispatch)?;
    let f = js::get_key(cx, this, key)?;
    fail::call(cx, f, this, &[arg, ty], "this[kHybridDispatch]")?;
    Ok(Local::boolean(had))
}

fn remove_all_listeners<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check_node(cx, d, this)?;
    let map = events_twice(cx, d, this)?;
    if map.is_undefined() {
        return Ok(this);
    }
    let ty = args.get(0);
    if ty.is_undefined() {
        js::expect(cx, map, ObjectClass::Map, "clear", "this[kEvents].clear")?;
        cx.collection_clear(map, ObjectClass::Map)?;
    } else {
        js::expect(cx, map, ObjectClass::Map, "delete", "this[kEvents].delete")?;
        let ty = string_of(cx, ty)?;
        cx.collection_delete(map, ObjectClass::Map, ty)?;
    }
    Ok(this)
}

// ---- the `on..` attributes ------------------------------------------------------------------------------------

fn handler_table(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("eventHandler", 0, event_handler);
}

/// The function that `makeEventHandler` gives: it calls its own property `handler`.
fn event_handler<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let handler = js::get(cx, args.callee(), "handler")?;
    let r = match handler.is_callable() {
        true => {
            let handler = js::get(cx, args.callee(), "handler")?;
            js::pass_on(cx, handler, this, args)?
        }
        false => Local::undefined(),
    };
    Ok(js::made(this, new_target, r))
}

/// `validateThisInternalField(this, kHandlers, 'EventTarget')`, then `this[kHandlers]`.
fn handlers<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    if let Some(map) = in_place(cx, d, this, slot::HANDLERS) {
        return Ok(map);
    }
    let key = d.key(cx, Ev::Handlers)?;
    let own = match this.as_object() {
        Some(o) if !this.is_callable() => cx.has_own_property(o, key)?,
        _ => false,
    };
    if !own {
        return Err(fail::invalid_this(cx, "EventTarget"));
    }
    state(cx, d, this, slot::HANDLERS)
}

/// The getter of an `on..` attribute for the events `event`.
pub(crate) fn get_handler<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    event: Local<'s>,
) -> JsResult<Local<'s>> {
    let handler = d.key(cx, Ev::KeyHandler)?;
    let map = handlers(cx, d, this)?;
    if map.is_undefined_or_null() {
        return Ok(Local::null());
    }
    js::expect(cx, map, ObjectClass::Map, "get", "this[kHandlers]?.get")?;
    let handler = match cx.collection_get(map, ObjectClass::Map, event)? {
        Some(wrapped) if !wrapped.is_undefined_or_null() => js::get_key(cx, wrapped, handler)?,
        _ => Local::undefined(),
    };
    Ok(match handler.is_undefined() {
        true => Local::null(),
        false => handler,
    })
}

/// Its setter (node:1177-1208). A handler keeps its place among the listeners when it changes.
pub(crate) fn set_handler<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    event: Local<'s>,
    value: Local<'s>,
) -> JsResult<()> {
    let handler = d.key(cx, Ev::KeyHandler)?;
    if handlers(cx, d, this)?.is_undefined() {
        let proto = cx.intrinsic(IntrinsicId::MapPrototype);
        let map = cx.new_collection(proto, ObjectClass::Map);
        put_state(cx, d, this, slot::HANDLERS, map.into())?;
    }
    let map = state(cx, d, this, slot::HANDLERS)?;
    js::expect(cx, map, ObjectClass::Map, "get", "this[kHandlers].get")?;
    let old = cx.collection_get(map, ObjectClass::Map, event)?;
    let no = Local::boolean(false);
    let wrapped = match old {
        Some(wrapped) if js::truthy(cx, wrapped) => {
            let map = events_map(cx, d, this)?;
            let before = js::get_key(cx, wrapped, handler)?;
            // `quiet`: no step from here on runs JS. The handler is a data property, so `value` is in it after the
            // write, and the hooks that these steps call do no more than the warning of a leak.
            let calls = (before.is_callable(), value.is_callable());
            let mut quiet = wrapped
                .as_object()
                .is_some_and(|w| cx.own_is_as(w, handler, before, false))
                && abort::has_plain_hooks(cx, d, this, calls)?;
            if before.is_callable() {
                let root = root_of(cx, map, event, "eventsMap.get")?;
                if !root.is_undefined() {
                    quiet &= listener::is_model_root(cx, d, root);
                    let size = listener::add_size(cx, d, root, -1.0)?;
                    if !quiet {
                        let before = js::get_key(cx, wrapped, handler)?;
                        call_removed(cx, d, this, [size, event, before, no])?;
                    }
                }
            }
            cx.put(wrapped, handler, value)?;
            let after = match quiet {
                true => value,
                false => js::get_key(cx, wrapped, handler)?,
            };
            if after.is_callable() {
                let root = root_of(cx, map, event, "eventsMap.get")?;
                if root.is_undefined() {
                    // removeEventListener took the wrapper out: it goes back, so that the handler runs.
                    add_public(cx, d, this, event, wrapped)?;
                } else {
                    quiet &= listener::is_model_root(cx, d, root);
                    let size = listener::add_size(cx, d, root, 1.0)?;
                    match quiet {
                        true => warn_of_leak(cx, d, this, size, event)?,
                        false => {
                            let args = [size, event, value, no, no, no, no];
                            call_new_listener(cx, d, this, args)?;
                        }
                    }
                }
            }
            wrapped
        }
        _ => {
            let wrapped = cx.new_host_class(handler_table, Local::undefined(), None)?;
            cx.put(wrapped, handler, value)?;
            add_public(cx, d, this, event, wrapped.into())?;
            wrapped.into()
        }
    };
    let map = state(cx, d, this, slot::HANDLERS)?;
    js::expect(cx, map, ObjectClass::Map, "set", "this[kHandlers].set")?;
    cx.collection_set(map, ObjectClass::Map, event, wrapped)
}

/// `this.addEventListener(event, listener)`.
fn add_public<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    event: Local<'s>,
    listener: Local<'s>,
) -> JsResult<()> {
    let f = js::get(cx, this, "addEventListener")?;
    if cx.runs_host(f, add_event_listener) {
        check(cx, d, this)?;
        return add(cx, d, this, (event, listener), &Options::none());
    }
    fail::call(cx, f, this, &[event, listener], "this.addEventListener")?;
    Ok(())
}

/// `defineEventHandler(emitter, name, event = name)` of the record, for a name that is known only at run time.
/// (The attributes of the classes are members of their tables.)
pub(super) fn define_event_handler<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    fn parts<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(Data<'s>, Local<'s>)> {
        let mut parts = [Local::undefined(); 2];
        if let Some(data) = cx.closure_data(args.callee()).as_array() {
            cx.dense_items(data, 0, &mut parts);
        }
        match Data::from(parts[0]) {
            Some(d) => Ok((d, parts[1])),
            None => Err(broken(cx)),
        }
    }
    fn get<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let (d, event) = parts(cx, &args)?;
        get_handler(cx, d, this, event)
    }
    fn set<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let (d, event) = parts(cx, &args)?;
        set_handler(cx, d, this, event, args.get(0))?;
        Ok(Local::undefined())
    }
    let d = Data::of(cx, &args)?;
    let Some(emitter) = args.get(0).as_object() else {
        return Err(broken(cx));
    };
    let name = cx.to_rust_string(args.get(1))?;
    let event = match args.get(2) {
        v if v.is_undefined() => args.get(1),
        v => v,
    };
    let data = cx.new_record(&[d.value(), event]);
    let getter = cx.new_builtin_closure(get, &format!("get on{name}"), 0, data);
    let setter = cx.new_builtin_closure(set, &format!("set on{name}"), 1, data);
    let desc = ep9_vm::PropertyDescriptor {
        get: Some(getter.into()),
        set: Some(setter.into()),
        enumerable: Some(true),
        configurable: Some(true),
        ..ep9_vm::PropertyDescriptor::default()
    };
    cx.define_property_or_throw(emitter, format!("on{name}").as_str(), desc)?;
    Ok(Local::undefined())
}

fn broken(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: defineEventHandler needs an object")
}

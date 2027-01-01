//! `node:diagnostics_channel`: node v24.22.1's `lib/diagnostics_channel.js` in Rust (MIT,
//! THIRD-PARTY-LICENSE "Node.js").
//!
//! ```text
//!  a channel    { _subscribers, _stores, name, _index }, an ordinary object. With nobody there its prototype is
//!               Channel.prototype: publish does nothing and hasSubscribers is false (both: no host frame).
//!               The first subscriber or store gives it ActiveChannel.prototype, the last one that goes takes it back
//!  the table    a Map: name ─► [WeakRef, count, the channel while count > 0]. A channel lives as long as the
//!               program has it, or as long as it has a subscriber or a store
//!  runStores    publish + fn, inside of store.run(transform(data), ..) for each store
//! ```
//!
//! The runtime tells some of node's channels itself ([`tell`], [`tell_sync`]): `child_process`, `child_process.spawn`,
//! `worker_threads`, `console.*` and `module.require`. While no channel of the program has a subscriber that is one test.
//!
//! What node's own C++ code links (`_index`: a channel that native code publishes to) has nothing behind it here:
//! the property is there and is undefined.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::Cell;

use ep9_vm::{
    Args, Cx, GlobalId, HostFn, HostForm, HostTable, IntrinsicId, JsArray, JsObject, JsResult,
    Local, ObjectClass, PropertyDescriptor, WellKnownSymbol,
};

use super::buffer::check::{host_of, old_kind};
use super::crypto::calls;
use super::crypto::data::Data;
use super::errors::{self, validate};
use super::event_target::target::emit_uncaught;
use super::process::freeze_one;

use super::shared;

const FILE: &str = "node:diagnostics_channel";

/// What Rust knows of the channels of a runtime (`Shared::channels`).
#[derive(Default)]
pub(crate) struct State {
    /// The record of the module ([`Item`]), once a program loaded it.
    record: Cell<Option<GlobalId>>,
    /// How many channels have a subscriber or a store.
    active: Cell<u32>,
}

pub(super) const EXPORTS: &[&str] = &[
    "channel",
    "hasSubscribers",
    "subscribe",
    "tracingChannel",
    "unsubscribe",
    "Channel",
];

/// The items of the record of the module.
#[derive(Clone, Copy)]
enum Item {
    /// The table: a Map, and the registry that takes the name of a dead channel out of it.
    Channels,
    Registry,
    Channel,
    ChannelProto,
    ActiveProto,
    TracingChannel,
    KeySubscribers,
    KeyStores,
    KeyName,
    KeyIndex,
    KeyPublish,
    KeyRunStores,
    KeyHasSubscribers,
    KeyRun,
    KeyResult,
    KeyError,
    /// `Reflect.apply` and `Promise.prototype.then` as they were before any program.
    Apply,
    Then,
    /// The prototype of `_stores` ([`stores_proto`]), or undefined before the first active channel.
    StoresProto,
}

const ITEMS: usize = Item::StoresProto as usize + 1;

impl From<Item> for u64 {
    fn from(item: Item) -> u64 {
        item as u64
    }
}

/// The events of a tracing channel, in node's order.
const EVENTS: [&str; 5] = ["start", "end", "asyncStart", "asyncEnd", "error"];

// ---- the tables -----------------------------------------------------------------------------------

old_kind! {
    channel_fn => channel;
    has_subscribers_fn => has_subscribers;
    subscribe_fn => subscribe;
    unsubscribe_fn => unsubscribe;
    tracing_channel_fn => tracing_channel;
}

fn exports_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("channel", 1, channel_fn).enumerable().constructs();
    t.method("hasSubscribers", 1, has_subscribers_fn)
        .enumerable()
        .constructs();
    t.method("subscribe", 2, subscribe_fn)
        .enumerable()
        .constructs();
    t.method("tracingChannel", 1, tracing_channel_fn)
        .enumerable()
        .constructs();
    t.method("unsubscribe", 2, unsubscribe_fn)
        .enumerable()
        .constructs();
    t.item("Channel", Item::Channel as u32).enumerable();
}

fn channel_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("Channel", 1, new_channel);
    t.method("subscribe", 1, first_subscribe);
    t.method("unsubscribe", 0, no).short::<Is<false>>(0);
    t.method("bindStore", 2, first_bind_store);
    t.method("unbindStore", 0, no).short::<Is<false>>(0);
    t.getter("hasSubscribers", no).short_getter::<Is<false>>();
    t.method("publish", 0, nothing).short::<Nothing>(1);
    t.method("runStores", 3, just_run);
    t.on_class();
    t.method(WellKnownSymbol::HAS_INSTANCE, 1, has_instance);
}

fn active_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("ActiveChannel", 0, new_active);
    t.method("subscribe", 1, add_subscriber);
    t.method("unsubscribe", 1, remove_subscriber);
    t.method("bindStore", 2, bind_store);
    t.method("unbindStore", 1, unbind_store);
    t.getter("hasSubscribers", yes).short_getter::<Is<true>>();
    t.method("publish", 1, publish);
    t.method("runStores", 3, run_stores);
}

fn stores_class(t: &mut HostTable) {
    t.file("node:internal/per_context/primordials");
    t.class("SafeMap", 0, new_safe_map);
}

fn tracing_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("TracingChannel", 1, new_tracing_channel);
    t.getter("hasSubscribers", any_subscribers);
    t.method("subscribe", 1, subscribe_all);
    t.method("unsubscribe", 1, unsubscribe_all);
    t.method("traceSync", 1, trace_sync);
    t.method("tracePromise", 1, trace_promise);
    t.method("traceCallback", 1, trace_callback);
}

/// Makes the module.
pub(super) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let d = Data::new::<ITEMS>(cx);
    let map = cx.intrinsic(IntrinsicId::MapPrototype);
    let map = cx.new_collection(map, ObjectClass::Map);
    d.put(cx, Item::Channels, map)?;
    let forget = calls::closure(cx, forget, "", 1, map.into());
    let proto = cx.intrinsic(IntrinsicId::FinalizationRegistryPrototype);
    let registry = cx.new_finalization_registry(proto, forget);
    d.put(cx, Item::Registry, registry)?;
    for (item, text) in [
        (Item::KeySubscribers, "_subscribers"),
        (Item::KeyStores, "_stores"),
        (Item::KeyName, "name"),
        (Item::KeyIndex, "_index"),
        (Item::KeyPublish, "publish"),
        (Item::KeyRunStores, "runStores"),
        (Item::KeyHasSubscribers, "hasSubscribers"),
        (Item::KeyRun, "run"),
        (Item::KeyResult, "result"),
        (Item::KeyError, "error"),
    ] {
        let key = cx.key(text);
        d.put(cx, item, key.value())?;
    }
    for (item, on, name, length) in [
        (Item::Apply, IntrinsicId::Reflect, "apply", 3),
        (Item::Then, IntrinsicId::PromisePrototype, "then", 2),
    ] {
        if let Some(f) = host_of(on, name) {
            let f = calls::closure(cx, f, name, length, Local::undefined());
            d.put(cx, item, f)?;
        }
    }
    for (table, class, proto) in [
        (
            channel_class as fn(&mut HostTable),
            Some(Item::Channel),
            Some(Item::ChannelProto),
        ),
        (active_class, None, Some(Item::ActiveProto)),
        (tracing_class, Some(Item::TracingChannel), None),
    ] {
        let f = cx.new_host_class(table, d.value(), None)?;
        if let Some(item) = class {
            d.put(cx, item, f)?;
        }
        if let Some(item) = proto {
            let proto = calls::read(cx, f.into(), "prototype")?;
            d.put(cx, item, proto)?;
        }
    }
    let exports = cx.new_object();
    cx.define_host_members(exports, exports_table, d.value())?;
    let record = cx.new_global(d.value());
    shared(cx)?.channels.record.set(Some(record));
    Ok(exports.into())
}

// ---- the channels of the runtime -----------------------------------------------------------------

/// The channel `name` if it has a subscriber or a store.
fn active<'s>(cx: &mut Cx<'s>, name: &str) -> JsResult<Option<(Data<'s>, Local<'s>)>> {
    let rt = shared(cx)?;
    if rt.channels.active.get() == 0 {
        return Ok(None);
    }
    let Some(d) = rt.channels.record.get().and_then(|g| cx.global_value(g)) else {
        return Ok(None);
    };
    let (Some(d), name) = (Data::from(d), cx.new_string(name)?) else {
        return Ok(None);
    };
    let Some(entry) = entry(cx, d, name.into())? else {
        return Ok(None);
    };
    // (the table holds a channel that has one)
    let channel = entry.item(cx, STRONG);
    Ok(channel.is_object().then_some((d, channel)))
}

/// `channel(name).publish(data())`, if somebody listens.
pub(crate) fn tell<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    data: impl FnOnce(&mut Cx<'s>) -> JsResult<Local<'s>>,
) -> JsResult<()> {
    let Some((d, channel)) = active(cx, name)? else {
        return Ok(());
    };
    let data = data(cx)?;
    publish_on(cx, d, channel, data, "channel")
}

/// Whether some channel of the program has a subscriber or a store. The first test of a call that is made often.
#[inline]
pub(crate) fn any(rt: &crate::state::Shared) -> bool {
    rt.channels.active.get() != 0
}

/// `tracingChannel(name).traceSync(f, data(), undefined, arg)` if somebody listens to one of its channels; `f` has the
/// closure data `parts`. `None`, and nothing done: the caller does the work itself.
#[cold]
pub(crate) fn tell_sync<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    (f, parts): (HostFn, Local<'s>),
    arg: Local<'s>,
    data: impl FnOnce(&mut Cx<'s>) -> JsResult<Local<'s>>,
) -> JsResult<Option<Local<'s>>> {
    let mut found = None;
    for event in ["start", "end", "error"] {
        found = found.or(active(cx, &format!("tracing:{name}:{event}"))?);
    }
    let Some((d, _)) = found else {
        return Ok(None);
    };
    let (class, name) = (d.item(cx, Item::TracingChannel), cx.new_string(name)?);
    let channel = calls::construct(cx, class, &[name.into()])?;
    let trace = calls::read(cx, channel, "traceSync")?;
    let f = calls::closure(cx, f, "", 1, parts);
    let data = data(cx)?;
    let given = [f, data, Local::undefined(), arg];
    calls::call_as(cx, trace, channel, "traceSync", &given).map(Some)
}

// ---- the table of the channels -------------------------------------------------------------------

/// The items of an entry of the table (node's `WeakReference`).
const WEAK: u64 = 0;
const COUNT: u64 = 1;
const STRONG: u64 = 2;

fn entry<'s>(cx: &mut Cx<'s>, d: Data<'s>, name: Local<'s>) -> JsResult<Option<Data<'s>>> {
    let map = d.item(cx, Item::Channels);
    let found = cx.collection_get(map, ObjectClass::Map, name)?;
    Ok(found.and_then(Data::from))
}

/// The channel of an entry, or `None` once it is dead.
fn held<'s>(cx: &mut Cx<'s>, entry: Data<'s>) -> JsResult<Option<Local<'s, JsObject>>> {
    if let Some(channel) = entry.item(cx, STRONG).as_object() {
        return Ok(Some(channel));
    }
    let weak = entry.item(cx, WEAK);
    Ok(cx.weak_ref_deref(weak)?.as_object())
}

/// The cleanup callback of the registry: a new channel of the same name can be there by now.
fn forget<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (map, name) = (cx.closure_data(args.callee()), args.get(0));
    let found = cx.collection_get(map, ObjectClass::Map, name)?;
    if let Some(entry) = found.and_then(Data::from)
        && held(cx, entry)?.is_none()
    {
        cx.collection_delete(map, ObjectClass::Map, name)?;
    }
    Ok(Local::undefined())
}

/// `channels.incRef(name)` and `channels.decRef(name)`: the table holds the channel while one is counted.
fn count<'s>(cx: &mut Cx<'s>, d: Data<'s>, channel: Local<'s>, by: i32) -> JsResult<()> {
    let key = d.key(cx, Item::KeyName)?;
    let name = cx.read_prop(channel, key)?;
    let Some(entry) = entry(cx, d, name)? else {
        return Ok(());
    };
    let n = entry.item(cx, COUNT).as_int32().unwrap_or(0) + by;
    entry.put(cx, COUNT, Local::int32(n))?;
    if by > 0 && n == 1 {
        let weak = entry.item(cx, WEAK);
        let strong = cx.weak_ref_deref(weak)?;
        entry.put(cx, STRONG, strong)?;
    } else if n == 0 {
        entry.put(cx, STRONG, Local::undefined())?;
    }
    Ok(())
}

// ---- the functions of the module -----------------------------------------------------------------

fn channel<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    channel_of(cx, d, args.get(0))
}

fn channel_of<'s>(cx: &mut Cx<'s>, d: Data<'s>, name: Local<'s>) -> JsResult<Local<'s>> {
    if let Some(entry) = entry(cx, d, name)?
        && let Some(channel) = held(cx, entry)?
    {
        return Ok(channel.into());
    }
    if !name.is_string() && !name.is_symbol() {
        let want = ["string".into(), "symbol".into()];
        return Err(errors::invalid_arg_type(cx, &"channel".into(), &want, name));
    }
    let class = d.item(cx, Item::Channel);
    calls::construct(cx, class, &[name])
}

fn subscribe<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    on_channel(cx, args, "subscribe", "channel(...).subscribe")
}

fn unsubscribe<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    on_channel(cx, args, "unsubscribe", "channel(...).unsubscribe")
}

fn on_channel<'s>(
    cx: &mut Cx<'s>,
    args: Args<'s>,
    method: &str,
    what: &str,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let channel = channel_of(cx, d, args.get(0))?;
    let f = calls::read(cx, channel, method)?;
    calls::call_as(cx, f, channel, what, &[args.get(1)])
}

fn has_subscribers<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let Some(entry) = entry(cx, d, args.get(0))? else {
        return Ok(Local::boolean(false));
    };
    let Some(channel) = held(cx, entry)? else {
        return Ok(Local::boolean(false));
    };
    calls::read(cx, channel.into(), "hasSubscribers")
}

fn tracing_channel<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let class = d.item(cx, Item::TracingChannel);
    calls::construct(cx, class, &[args.get(0)])
}

// ---- class Channel -------------------------------------------------------------------------------

/// `false` and `true`, for a method and a getter.
struct Is<const YES: bool>;

impl<const YES: bool> HostForm for Is<YES> {
    #[inline(always)]
    fn answer<'s>(
        _cx: &mut Cx<'s>,
        _this: Local<'s>,
        _a: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        Some(Local::boolean(YES))
    }
}

struct Nothing;

impl HostForm for Nothing {
    #[inline(always)]
    fn answer<'s>(
        _cx: &mut Cx<'s>,
        _this: Local<'s>,
        _a: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        Some(Local::undefined())
    }
}

fn no<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(false))
}

fn yes<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(true))
}

fn nothing<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// The new object of a class constructor, or the TypeError of a call.
fn created<'s>(
    cx: &mut Cx<'s>,
    new_target: Local<'s>,
    class: &str,
) -> JsResult<Local<'s, JsObject>> {
    let Some(target) = new_target.as_object() else {
        let text = format!("Class constructor {class} cannot be invoked without 'new'");
        return Err(calls::type_error(cx, &text));
    };
    cx.ordinary_create_from_constructor(target, IntrinsicId::ObjectPrototype)
}

fn new_channel<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, name) = (Data::of(cx, &args)?, args.get(0));
    let o = created(cx, new_target, "Channel")?;
    let none = Local::undefined();
    for (key, v) in [
        (Item::KeySubscribers, none),
        (Item::KeyStores, none),
        (Item::KeyName, name),
        (Item::KeyIndex, none),
    ] {
        let key = d.key(cx, key)?;
        cx.write_prop(o.into(), key, v)?;
    }
    // channels.set(name, this)
    let registry = d.item(cx, Item::Registry);
    cx.finalization_registry_register(registry, o, name, none)?;
    let proto = cx.intrinsic(IntrinsicId::WeakRefPrototype);
    let weak = cx.new_weak_ref(proto, o);
    let entry = cx.new_record(&[weak.into(), Local::int32(0), none]);
    let map = d.item(cx, Item::Channels);
    cx.collection_set(map, ObjectClass::Map, name, entry)?;
    Ok(o.into())
}

fn new_active<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(created(cx, new_target, "ActiveChannel")?.into())
}

/// `Channel[Symbol.hasInstance](instance)`.
fn has_instance<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    Ok(Local::boolean(is_channel(cx, d, args.get(0))?))
}

fn is_channel<'s>(cx: &mut Cx<'s>, d: Data<'s>, v: Local<'s>) -> JsResult<bool> {
    let o = cx.to_object(v)?;
    let proto = cx.get_prototype_of(o)?;
    Ok(proto.is_same_bits(&d.item(cx, Item::ChannelProto))
        || proto.is_same_bits(&d.item(cx, Item::ActiveProto)))
}

/// `markActive(channel)`.
fn mark_active<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<()> {
    let proto = d.item(cx, Item::ActiveProto);
    let o = cx.to_object(this)?;
    set_prototype(cx, o, proto)?;
    let list = cx.new_array();
    let key = d.key(cx, Item::KeySubscribers)?;
    cx.write_prop(this, key, list.into())?;
    let proto = stores_proto(cx, d)?;
    let stores = cx.new_collection(proto, ObjectClass::Map);
    let key = d.key(cx, Item::KeyStores)?;
    cx.write_prop(this, key, stores.into())?;
    let active = &shared(cx)?.channels.active;
    active.set(active.get() + 1);
    Ok(())
}

/// The prototype of `_stores`, node's `SafeMap.prototype`: `class SafeMap extends Map` with a copy of each property of
/// `Map` and `Map.prototype`, no prototype above it, and both frozen. Only `util.inspect` and a program that reads
/// `_stores` see it: the code here never calls a method of it.
fn stores_proto<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
    let known = d.item(cx, Item::StoresProto);
    if known.is_object() {
        return Ok(known);
    }
    let map = cx.intrinsic(IntrinsicId::Map);
    let class = cx.new_host_class(stores_class, Local::undefined(), map.as_function())?;
    let proto = calls::read(cx, class.into(), "prototype")?;
    let (own, class) = (cx.to_object(proto)?, cx.to_object(class)?);
    let map_proto = cx.intrinsic(IntrinsicId::MapPrototype);
    for (from, to) in [(map_proto, own), (map, class)] {
        let keys = cx.own_property_keys(from)?;
        for i in 0..cx.array_length(keys).unwrap_or(0) {
            let key = cx.get_index(keys, i)?;
            let key = cx.to_property_key(key)?;
            if cx.get_own_property(to, key)?.is_none()
                && let Some(property) = cx.get_own_property(from, key)?
            {
                cx.define_property_or_throw(to, key, property)?;
            }
        }
    }
    cx.set_prototype_of(own, Local::null())?;
    freeze_one(cx, own)?;
    freeze_one(cx, class)?;
    d.put(cx, Item::StoresProto, proto)?;
    Ok(proto)
}

fn new_safe_map<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        let text = "Class constructor SafeMap cannot be invoked without 'new'";
        return Err(calls::type_error(cx, text));
    };
    let map = cx.intrinsic(IntrinsicId::Map);
    Ok(cx.construct(map, &[args.get(0)], target)?.into())
}

fn set_prototype<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, proto: Local<'s>) -> JsResult<()> {
    match proto.as_object() {
        Some(proto) if !cx.set_prototype_of(o, proto)? => {
            Err(calls::type_error(cx, "#<Channel> is not extensible"))
        }
        _ => Ok(()),
    }
}

/// `maybeMarkInactive(channel)`.
fn maybe_mark_inactive<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<()> {
    let subscribers = d.key(cx, Item::KeySubscribers)?;
    let stores = d.key(cx, Item::KeyStores)?;
    let list = cx.read_prop(this, subscribers)?;
    let map = cx.read_prop(this, stores)?;
    if length(cx, list)? != 0 || cx.collection_size(map, ObjectClass::Map)? != 0 {
        return Ok(());
    }
    let proto = d.item(cx, Item::ChannelProto);
    let o = cx.to_object(this)?;
    set_prototype(cx, o, proto)?;
    cx.write_prop(this, subscribers, Local::undefined())?;
    cx.write_prop(this, stores, Local::undefined())?;
    let active = &shared(cx)?.channels.active;
    active.set(active.get().saturating_sub(1));
    Ok(())
}

fn length<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<u64> {
    if let Some(n) = cx.array_length(list) {
        return Ok(n);
    }
    let n = calls::read(cx, list, "length")?;
    cx.to_length(n)
}

/// The first `subscribe` and `bindStore` of a channel: `this` gets the other prototype, and its method runs.
fn first_subscribe<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    validate::function(cx, args.get(0), "subscription".into())?;
    mark_active(cx, d, this)?;
    let f = calls::read(cx, this, "subscribe")?;
    calls::call_as(cx, f, this, "this.subscribe", &[args.get(0)])?;
    Ok(Local::undefined())
}

fn first_bind_store<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    mark_active(cx, d, this)?;
    let f = calls::read(cx, this, "bindStore")?;
    calls::call_as(cx, f, this, "this.bindStore", &[args.get(0), args.get(1)])?;
    Ok(Local::undefined())
}

fn just_run<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let f = args.get(1);
    if !f.is_callable() {
        return not_callable(cx, d, f);
    }
    let mut list = cx.args_builder();
    for v in args.rest(3).iter() {
        list.push(cx, v)?;
    }
    cx.call_built(f, args.get(2), list)
}

/// The TypeError of `ReflectApply(f, ..)` for a value that is no function.
#[cold]
fn not_callable<'s>(cx: &mut Cx<'s>, d: Data<'s>, f: Local<'s>) -> JsResult<Local<'s>> {
    let apply = d.item(cx, Item::Apply);
    let none = cx.new_array();
    calls::call(cx, apply, Local::undefined(), &[f, f, none.into()])
}

// ---- class ActiveChannel -------------------------------------------------------------------------

/// A new Array of the items `0..end` of `list` but `without`, and room for one more.
fn copy<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s>,
    without: Option<u64>,
) -> JsResult<Local<'s, JsArray>> {
    let out = cx.new_array();
    let (end, from) = (length(cx, list)?, cx.to_object(list)?);
    let cut = without.unwrap_or(end);
    let mut to = 0;
    for (start, end) in [(0, cut), (cut + 1, end)] {
        if start >= end {
            continue;
        }
        // (one more: `subscribe` adds it)
        let done = cx.dense_copy(out, to, from, start, end - start, 1)?;
        to += done;
        for i in start + done..end {
            let v = item(cx, list, i)?;
            cx.create_data_property_index_or_throw(out, to, v)?;
            to += 1;
        }
    }
    Ok(out)
}

fn item<'s>(cx: &mut Cx<'s>, list: Local<'s>, i: u64) -> JsResult<Local<'s>> {
    let list = cx.to_object(list)?;
    match cx.dense_element(list, i) {
        Some(v) => Ok(v),
        None => cx.get_index(list, i),
    }
}

fn add_subscriber<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    validate::function(cx, args.get(0), "subscription".into())?;
    let key = d.key(cx, Item::KeySubscribers)?;
    let list = cx.read_prop(this, key)?;
    let list = copy(cx, list, None)?;
    let n = length(cx, list.into())?;
    cx.create_data_property_index_or_throw(list, n, args.get(0))?;
    cx.write_prop(this, key, list.into())?;
    count(cx, d, this, 1)?;
    Ok(Local::undefined())
}

fn remove_subscriber<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, Item::KeySubscribers)?;
    let list = cx.read_prop(this, key)?;
    let mut at = None;
    for i in 0..length(cx, list)? {
        let v = item(cx, list, i)?;
        if cx.is_strictly_equal(v, args.get(0)) {
            at = Some(i);
            break;
        }
    }
    if at.is_none() {
        return Ok(Local::boolean(false));
    }
    let rest = copy(cx, list, at)?;
    cx.write_prop(this, key, rest.into())?;
    count(cx, d, this, -1)?;
    maybe_mark_inactive(cx, d, this)?;
    Ok(Local::boolean(true))
}

fn bind_store<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, store) = (Data::of(cx, &args)?, args.get(0));
    let key = d.key(cx, Item::KeyStores)?;
    let stores = cx.read_prop(this, key)?;
    if !cx.collection_has(stores, ObjectClass::Map, store)? {
        count(cx, d, this, 1)?;
    }
    cx.collection_set(stores, ObjectClass::Map, store, args.get(1))?;
    Ok(Local::undefined())
}

fn unbind_store<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, Item::KeyStores)?;
    let stores = cx.read_prop(this, key)?;
    if !cx.collection_delete(stores, ObjectClass::Map, args.get(0))? {
        return Ok(Local::boolean(false));
    }
    count(cx, d, this, -1)?;
    maybe_mark_inactive(cx, d, this)?;
    Ok(Local::boolean(true))
}

/// `publish(data)`. The list that it walks never changes: a subscriber that comes or goes makes another one.
fn publish<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, data) = (Data::of(cx, &args)?, args.get(0));
    let (subscribers, name) = (d.key(cx, Item::KeySubscribers)?, d.key(cx, Item::KeyName)?);
    let list = cx.read_prop(this, subscribers)?;
    if list.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    let mut i = 0;
    while i < length(cx, list)? {
        cx.poll_interrupt()?;
        let f = item(cx, list, i)?;
        let told = match cx.read_prop(this, name) {
            Ok(name) => calls::call_as(cx, f, Local::undefined(), "onMessage", &[data, name]),
            Err(t) => Err(t),
        };
        if let Err(t) = told {
            let e = cx.catch_exception(t)?;
            emit_uncaught(cx, e)?;
        }
        i += 1;
    }
    Ok(Local::undefined())
}

/// The items of the state of [`run_stores`]: the channel, the data, the function, its `this`; its arguments follow.
mod runs {
    pub(super) const CHANNEL: u64 = 0;
    pub(super) const DATA: u64 = 1;
    /// (its `this` is the item behind it)
    pub(super) const F: u64 = 2;
    pub(super) const ARGS: u64 = 4;
}

fn run_stores<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = cx.new_record(&[this, args.get(0), args.get(1), args.get(2)]);
    for (to, v) in (runs::ARGS..).zip(args.rest(3).iter()) {
        cx.create_data_property_index_or_throw(state, to, v)?;
    }
    let key = d.key(cx, Item::KeyStores)?;
    let stores = cx.read_prop(this, key)?;
    if cx.collection_size(stores, ObjectClass::Map)? == 0 {
        return run_inside(cx, d, state.into());
    }
    let parts = cx.new_record(&[d.value(), state.into()]);
    let mut run = calls::closure(cx, innermost, "run", 0, parts.into());
    let mut walk = cx.collection_cursor(stores, ObjectClass::Map)?;
    while let Some((store, transform)) = cx.collection_next(&mut walk) {
        let parts = cx.new_record(&[d.value(), store, args.get(0), run, transform]);
        run = calls::closure(cx, in_store, "", 0, parts.into());
    }
    calls::call(cx, run, Local::undefined(), &[])
}

/// `run()` of `runStores`: publish, then the function.
fn innermost<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Data::of(cx, &args)?;
    let (Some(d), state) = (Data::from(parts.item(cx, 0_u64)), parts.item(cx, 1_u64)) else {
        return Ok(Local::undefined());
    };
    run_inside(cx, d, state)
}

fn run_inside<'s>(cx: &mut Cx<'s>, d: Data<'s>, state: Local<'s>) -> JsResult<Local<'s>> {
    let Some(state) = Data::from(state) else {
        return Ok(Local::undefined());
    };
    let (channel, data) = (state.item(cx, runs::CHANNEL), state.item(cx, runs::DATA));
    publish_on(cx, d, channel, data, "this")?;
    apply(cx, d, state, runs::F)
}

/// `ReflectApply(fn, thisArg, args)`: the function is item `at` of `state`, its `this` and its arguments
/// follow.
fn apply<'s>(cx: &mut Cx<'s>, d: Data<'s>, state: Data<'s>, at: u64) -> JsResult<Local<'s>> {
    let (f, this) = (state.item(cx, at), state.item(cx, at + 1));
    if !f.is_callable() {
        return not_callable(cx, d, f);
    }
    let end = length(cx, state.value())?;
    let mut list = cx.args_builder();
    for i in at + 2..end {
        let v = state.item(cx, i);
        list.push(cx, v)?;
    }
    cx.call_built(f, this, list)
}

/// `channel.publish(data)`.
fn publish_on<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    channel: Local<'s>,
    data: Local<'s>,
    what: &str,
) -> JsResult<()> {
    let key = d.key(cx, Item::KeyPublish)?;
    let f = cx.read_prop(channel, key)?;
    if cx.runs_host(f, nothing) {
        return Ok(());
    }
    calls::call_as(cx, f, channel, &format!("{what}.publish"), &[data])?;
    Ok(())
}

/// The function that `wrapStoreRun(store, data, next, transform)` gives.
fn in_store<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Data::of(cx, &args)?;
    let [d, store, data, next, transform] = [0_u64, 1, 2, 3, 4].map(|i| parts.item(cx, i));
    let Some(d) = Data::from(d) else {
        return Ok(Local::undefined());
    };
    let none = Local::undefined();
    let context = match transform.is_undefined() {
        true => data,
        false => match calls::call_as(cx, transform, none, "transform", &[data]) {
            Ok(context) => context,
            Err(t) => {
                let e = cx.catch_exception(t)?;
                emit_uncaught(cx, e)?;
                return calls::call(cx, next, none, &[]);
            }
        },
    };
    let key = d.key(cx, Item::KeyRun)?;
    let run = cx.read_prop(store, key)?;
    calls::call_as(cx, run, store, "store.run", &[context, next])
}

// ---- class TracingChannel ------------------------------------------------------------------------

fn new_tracing_channel<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, from) = (Data::of(cx, &args)?, args.get(0));
    let o = created(cx, new_target, "TracingChannel")?;
    for name in EVENTS {
        let channel = tracing_channel_from(cx, d, from, name)?;
        let fixed = PropertyDescriptor::data(channel, false, false, false);
        calls::define(cx, o, name, fixed)?;
    }
    Ok(o.into())
}

/// `tracingChannelFrom(nameOrChannels, name)`.
fn tracing_channel_from<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    from: Local<'s>,
    name: &str,
) -> JsResult<Local<'s>> {
    if let Some(from) = from.as_string() {
        let head = cx.new_string("tracing:")?;
        let tail = cx.new_string(&format!(":{name}"))?;
        let all = cx.concat_all(&[head, from, tail])?;
        return channel_of(cx, d, all.into());
    }
    if from.is_object() && !from.is_callable() {
        let channel = calls::read(cx, from, name)?;
        if !is_channel(cx, d, channel)? {
            let what = format!("nameOrChannels.{name}");
            let want = ["Channel".into()];
            return Err(errors::invalid_arg_type(
                cx,
                &what.as_str().into(),
                &want,
                channel,
            ));
        }
        return Ok(channel);
    }
    let want = ["string".into(), "object".into(), "TracingChannel".into()];
    Err(errors::invalid_arg_type(
        cx,
        &"nameOrChannels".into(),
        &want,
        from,
    ))
}

fn any_subscribers<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, Item::KeyHasSubscribers)?;
    let mut any = Local::undefined();
    for name in EVENTS {
        let channel = calls::read(cx, this, name)?;
        any = Local::undefined();
        if !channel.is_undefined_or_null() {
            any = cx.read_prop(channel, key)?;
        }
        if cx.to_boolean(any) {
            break;
        }
    }
    Ok(any)
}

fn subscribe_all<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    for name in EVENTS {
        on_event(cx, this, args.get(0), name, "subscribe")?;
    }
    Ok(Local::undefined())
}

fn unsubscribe_all<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut done = true;
    for name in EVENTS {
        if let Some(gone) = on_event(cx, this, args.get(0), name, "unsubscribe")? {
            done &= cx.to_boolean(gone);
        }
    }
    Ok(Local::boolean(done))
}

/// `this[name]?.method(handlers[name])`; `None` if there is no such handler.
fn on_event<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    handlers: Local<'s>,
    name: &str,
    method: &str,
) -> JsResult<Option<Local<'s>>> {
    let handler = calls::read(cx, handlers, name)?;
    if !cx.to_boolean(handler) {
        return Ok(None);
    }
    let channel = calls::read(cx, this, name)?;
    if channel.is_undefined_or_null() {
        return Ok(Some(Local::undefined()));
    }
    let f = calls::read(cx, channel, method)?;
    let handler = calls::read(cx, handlers, name)?;
    let what = format!("this[name]?.{method}");
    calls::call_as(cx, f, channel, &what, &[handler]).map(Some)
}

/// The items of the state of a trace: the record of the module, the context, the 5 channels, the callback of
/// `traceCallback`; then the function, its `this` and its arguments.
mod trace {
    pub(super) const D: u64 = 0;
    pub(super) const CONTEXT: u64 = 1;
    pub(super) const START: u64 = 2;
    pub(super) const END: u64 = 3;
    pub(super) const ASYNC_START: u64 = 4;
    pub(super) const ASYNC_END: u64 = 5;
    pub(super) const ERROR: u64 = 6;
    pub(super) const CALLBACK: u64 = 7;
    /// The function, and its `this` behind it.
    pub(super) const F: u64 = 8;
    pub(super) const ARGS: u64 = 10;
}

/// A running trace: its state (`trace`), and the record of the module.
#[derive(Clone, Copy)]
struct Trace<'s> {
    d: Data<'s>,
    state: Data<'s>,
}

impl<'s> Trace<'s> {
    fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Trace<'s>> {
        let state = Data::of(cx, args)?;
        Trace::from(cx, state)
    }

    fn from(cx: &mut Cx<'s>, state: Data<'s>) -> JsResult<Trace<'s>> {
        match Data::from(state.item(cx, trace::D)) {
            Some(d) => Ok(Trace { d, state }),
            None => Err(calls::type_error(cx, "ep9_rt: a trace with no data")),
        }
    }

    /// The state of `traceX(fn, .., context, thisArg, ...args)`, whose `context` is argument `at`.
    fn new(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>, at: usize) -> JsResult<Trace<'s>> {
        let d = Data::of(cx, &args)?;
        let mut context = args.get(at);
        if context.is_undefined() {
            context = cx.new_object().into();
        }
        let none = Local::undefined();
        // (in the order of `trace`)
        let (f, own_this) = (args.get(0), args.get(at + 1));
        let items: [Local<'s>; trace::ARGS as usize] = [
            d.value(),
            context,
            none,
            none,
            none,
            none,
            none,
            none,
            f,
            own_this,
        ];
        let state = cx.new_record(&items);
        for (i, name) in (trace::START..).zip(EVENTS) {
            let channel = calls::read(cx, this, name)?;
            cx.set_dense_item(state, i, channel);
        }
        for (to, v) in (trace::ARGS..).zip(args.rest(at + 2).iter()) {
            cx.create_data_property_index_or_throw(state, to, v)?;
        }
        Trace::from(cx, Data::from(state.into()).unwrap_or(d))
    }

    fn context(self, cx: &Cx<'s>) -> Local<'s> {
        self.state.item(cx, trace::CONTEXT)
    }

    /// `channel.publish(context)`.
    fn publish(self, cx: &mut Cx<'s>, channel: u64) -> JsResult<()> {
        let (to, context) = (self.state.item(cx, channel), self.context(cx));
        let name = usize::try_from(channel - trace::START).unwrap_or(0);
        publish_on(
            cx,
            self.d,
            to,
            context,
            EVENTS.get(name).copied().unwrap_or(""),
        )
    }

    fn set(self, cx: &mut Cx<'s>, key: Item, v: Local<'s>) -> JsResult<()> {
        let (key, context) = (self.d.key(cx, key)?, self.context(cx));
        cx.write_prop(context, key, v)
    }

    /// `channel.runStores(context, f)`.
    fn run(self, cx: &mut Cx<'s>, channel: u64, f: Local<'s>) -> JsResult<Local<'s>> {
        let (on, context) = (self.state.item(cx, channel), self.context(cx));
        let key = self.d.key(cx, Item::KeyRunStores)?;
        let run = cx.read_prop(on, key)?;
        calls::call_as(cx, run, on, "start.runStores", &[context, f])
    }

    /// `ReflectApply(fn, thisArg, args)`.
    fn call(self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        apply(cx, self.d, self.state, trace::F)
    }

    /// `catch (err) { context.error = err; error.publish(context); throw err; } finally { end.publish(context); }`
    /// around `r`.
    fn end(self, cx: &mut Cx<'s>, r: JsResult<Local<'s>>) -> JsResult<Local<'s>> {
        let r = match r {
            Ok(v) => Ok(v),
            Err(t) => {
                let e = cx.catch_exception(t)?;
                Err(self
                    .set(cx, Item::KeyError, e)
                    .and_then(|()| self.publish(cx, trace::ERROR))
                    .map_or_else(|t| t, |()| cx.throw(e)))
            }
        };
        finally(cx, r, |cx| self.publish(cx, trace::END))
    }
}

/// `try { r } finally { f() }`: a throw of `f` takes the place of the one of `r`.
fn finally<'s>(
    cx: &mut Cx<'s>,
    r: JsResult<Local<'s>>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<()>,
) -> JsResult<Local<'s>> {
    match r {
        Ok(v) => f(cx).map(|()| v),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            f(cx)?;
            Err(cx.throw(e))
        }
    }
}

/// `this.hasSubscribers`, and with none the call `ReflectApply(fn, thisArg, args)` alone.
fn untraced<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    this_at: usize,
) -> JsResult<Option<Local<'s>>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, Item::KeyHasSubscribers)?;
    let any = cx.read_prop(this, key)?;
    if cx.to_boolean(any) {
        return Ok(None);
    }
    let f = args.get(0);
    if !f.is_callable() {
        return not_callable(cx, d, f).map(Some);
    }
    let mut list = cx.args_builder();
    for v in args.rest(this_at + 1).iter() {
        list.push(cx, v)?;
    }
    cx.call_built(f, args.get(this_at), list).map(Some)
}

/// `traceSync(fn, context = {}, thisArg, ...args)`.
fn trace_sync<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(r) = untraced(cx, this, args, 2)? {
        return Ok(r);
    }
    let t = Trace::new(cx, this, args, 1)?;
    let f = calls::closure(cx, traced_sync, "", 0, t.state.value());
    t.run(cx, trace::START, f)
}

fn traced_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Trace::of(cx, &args)?;
    let r = match t.call(cx) {
        Ok(v) => t.set(cx, Item::KeyResult, v).map(|()| v),
        Err(e) => Err(e),
    };
    t.end(cx, r)
}

/// `tracePromise(fn, context = {}, thisArg, ...args)`.
fn trace_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(r) = untraced(cx, this, args, 2)? {
        return Ok(r);
    }
    let t = Trace::new(cx, this, args, 1)?;
    let f = calls::closure(cx, traced_promise, "", 0, t.state.value());
    t.run(cx, trace::START, f)
}

fn traced_promise<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Trace::of(cx, &args)?;
    let r = match t.call(cx) {
        Ok(v) => follow(cx, t, v),
        Err(e) => Err(e),
    };
    t.end(cx, r)
}

/// `PromisePrototypeThen(promise instanceof Promise ? promise : PromiseResolve(promise), resolve, reject)`.
fn follow<'s>(cx: &mut Cx<'s>, t: Trace<'s>, mut promise: Local<'s>) -> JsResult<Local<'s>> {
    let class = cx.intrinsic(IntrinsicId::Promise);
    if !cx.instance_of(promise, class)? {
        promise = cx.promise_resolve(class, promise)?;
    }
    let state = t.state.value();
    let resolve = calls::closure(cx, promise_came, "resolve", 1, state);
    let reject = calls::closure(cx, promise_failed, "reject", 1, state);
    let then = t.d.item(cx, Item::Then);
    calls::call(cx, then, promise, &[resolve, reject])
}

fn promise_came<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Trace::of(cx, &args)?;
    t.set(cx, Item::KeyResult, args.get(0))?;
    t.publish(cx, trace::ASYNC_START)?;
    // TODO of node: Is there a way to have asyncEnd _after_ the continuation?
    t.publish(cx, trace::ASYNC_END)?;
    Ok(args.get(0))
}

fn promise_failed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Trace::of(cx, &args)?;
    t.set(cx, Item::KeyError, args.get(0))?;
    t.publish(cx, trace::ERROR)?;
    t.publish(cx, trace::ASYNC_START)?;
    t.publish(cx, trace::ASYNC_END)?;
    let class = cx.intrinsic(IntrinsicId::Promise);
    cx.promise_reject(class, args.get(0))
}

/// `traceCallback(fn, position = -1, context = {}, thisArg, ...args)`.
fn trace_callback<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(r) = untraced(cx, this, args, 3)? {
        return Ok(r);
    }
    let t = Trace::new(cx, this, args, 2)?;
    let position = match args.get(1) {
        v if v.is_undefined() => -1.0,
        v => cx.to_integer_or_infinity(v)?,
    };
    // ArrayPrototypeAt(args, position); a place that is not there gives undefined, which is no function
    let count = args.rest(4).len() as f64;
    let at = if position < 0.0 {
        position + count
    } else {
        position
    };
    let is_there = (0.0..count).contains(&at);
    let place = trace::ARGS + if is_there { at as u64 } else { 0 };
    let callback = match is_there {
        true => t.state.item(cx, place),
        false => Local::undefined(),
    };
    validate::function(cx, callback, "callback".into())?;
    t.state.put(cx, trace::CALLBACK, callback)?;
    let state = t.state.value();
    let wrapped = calls::closure(cx, wrapped_callback, "wrappedCallback", 2, state);
    t.state.put(cx, place, wrapped)?;
    let f = calls::closure(cx, traced_call, "", 0, state);
    t.run(cx, trace::START, f)
}

fn traced_call<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Trace::of(cx, &args)?;
    let r = t.call(cx);
    t.end(cx, r)
}

fn wrapped_callback<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Trace::of(cx, &args)?;
    let err = args.get(0);
    if cx.to_boolean(err) {
        t.set(cx, Item::KeyError, err)?;
        t.publish(cx, trace::ERROR)?;
    } else {
        t.set(cx, Item::KeyResult, args.get(1))?;
    }
    // Using runStores here enables manual context failure recovery
    let callback = t.state.item(cx, trace::CALLBACK);
    let list = cx.new_record(&[t.state.value(), callback, this]);
    for (to, v) in (3..).zip(args.iter()) {
        cx.create_data_property_index_or_throw(list, to, v)?;
    }
    let f = calls::closure(cx, call_back, "", 0, list.into());
    t.run(cx, trace::ASYNC_START, f)?;
    Ok(Local::undefined())
}

fn call_back<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = Data::of(cx, &args)?;
    let Some(state) = Data::from(list.item(cx, 0_u64)) else {
        return Ok(Local::undefined());
    };
    let t = Trace::from(cx, state)?;
    let r = apply(cx, t.d, list, 1);
    finally(cx, r, |cx| t.publish(cx, trace::ASYNC_END))
}

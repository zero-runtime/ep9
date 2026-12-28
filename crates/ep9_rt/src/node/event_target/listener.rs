//! The listeners of an EventTarget (node v24.22.1 lib/internal/event_target.js:433-572, MIT).
//!
//! ```text
//!  target[kEvents]  Map: type ─► root { size, next, resistStopPropagation }
//!                                        next ─► Listener { next, previous, listener, flags, callback } ─► ..
//! ```
//!
//! A program can reach all of it (`Object.getOwnPropertySymbols(target)`), and `lib/events.js` reads it, so the
//! objects are node's: the same properties in the same order, made from model objects. A read or a write of a
//! property is one load or store while the object has the shape of its model, else node's `[[Get]]` or `[[Set]]`.
//! The flags are read from `flags`, not through the getters of the class Listener.
//!
//! A weak listener (`kWeakHandler`: only node's own code gives it) has WeakRefs in `listener` and `callback`;
//! `weak ─► Set of listeners` in a WeakMap keeps the function alive as long as its retainer, and a
//! FinalizationRegistry takes the listener out of the list when the function is gone.

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, ObjectClass};

use super::data::Data;
use super::{Ev, FILE, fail, js};

pub(super) const ONCE: i32 = 1 << 0;
pub(super) const CAPTURE: i32 = 1 << 1;
pub(super) const PASSIVE: i32 = 1 << 2;
pub(super) const NODE_STYLE: i32 = 1 << 3;
pub(super) const WEAK: i32 = 1 << 4;
pub(super) const REMOVED: i32 = 1 << 5;
pub(super) const RESIST: i32 = 1 << 6;

/// The properties of a root, by their place in its model.
pub(super) mod root {
    pub(in super::super) const SIZE: usize = 0;
    pub(in super::super) const NEXT: usize = 1;
    pub(in super::super) const RESIST: usize = 2;
}

/// The properties of a Listener. Only a weak one has the last one.
pub(super) mod item {
    pub(in super::super) const NEXT: usize = 0;
    pub(in super::super) const PREVIOUS: usize = 1;
    pub(in super::super) const LISTENER: usize = 2;
    pub(in super::super) const FLAGS: usize = 3;
    pub(in super::super) const CALLBACK: usize = 4;
    pub(in super::super) const WEAK_KEY: usize = 5;
}

const ROOT: [&str; 3] = ["size", "next", "resistStopPropagation"];
const ITEM: [&str; 6] = [
    "next",
    "previous",
    "listener",
    "flags",
    "callback",
    "weakKeyRef",
];

fn table(t: &mut HostTable) {
    t.file(FILE);
    t.class("Listener", 10, new_listener);
    t.getter("once", has::<ONCE>);
    t.getter("capture", has::<CAPTURE>);
    t.getter("passive", has::<PASSIVE>);
    t.getter("isNodeStyleListener", has::<NODE_STYLE>);
    t.getter("weak", has::<WEAK>);
    t.getter("resistStopPropagation", has::<RESIST>);
    t.accessor("removed", has::<REMOVED>, set_removed);
    t.method("same", 2, same_method);
    t.method("remove", 0, remove_method);
}

/// Makes the class Listener and the 3 model objects in the record `d`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let class = cx.new_host_class(table, d.value(), None)?;
    let none = Local::undefined();
    let Some(proto) = js::get(cx, class, "prototype")?.as_object() else {
        return Ok(());
    };
    d.put(cx, Ev::ListenerProto, proto)?;
    let mut fields = [(cx.key("next"), none); ITEM.len()];
    for (slot, name) in fields.iter_mut().zip(ITEM) {
        slot.0 = cx.key(name);
    }
    let few = fields.get(..item::WEAK_KEY).unwrap_or(&fields);
    let like = cx.new_template(proto, few);
    d.put(cx, Ev::LikeListener, like)?;
    let like = cx.new_template(proto, &fields);
    d.put(cx, Ev::LikeWeak, like)?;
    let mut fields = [(cx.key("size"), none); ROOT.len()];
    for (slot, name) in fields.iter_mut().zip(ROOT) {
        slot.0 = cx.key(name);
    }
    let plain = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let like = cx.new_template(plain, &fields);
    d.put(cx, Ev::LikeRoot, like)
}

// ---- the properties --------------------------------------------------------------------------------

/// Whether [`add_size`] of `root` runs no JS.
pub(super) fn is_model_root<'s>(cx: &Cx<'s>, d: Data<'s>, root: Local<'s>) -> bool {
    d.like(cx, Ev::LikeRoot)
        .and_then(|like| cx.field_of(root, like, root::SIZE))
        .is_some_and(|size| size.as_number().is_some())
}

/// `root[ROOT[i]]`.
#[inline(never)]
pub(super) fn root_get<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    root: Local<'s>,
    i: usize,
) -> JsResult<Local<'s>> {
    if let Some(like) = d.like(cx, Ev::LikeRoot)
        && let Some(v) = cx.field_of(root, like, i)
    {
        return Ok(v);
    }
    js::get(cx, root, ROOT.get(i).copied().unwrap_or("next"))
}

/// `root[ROOT[i]] = v`.
#[inline(never)]
pub(super) fn root_put<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    root: Local<'s>,
    i: usize,
    v: Local<'s>,
) -> JsResult<()> {
    if let Some(like) = d.like(cx, Ev::LikeRoot)
        && cx.set_field_of(root, like, i, v)
    {
        return Ok(());
    }
    cx.put(root, ROOT.get(i).copied().unwrap_or("next"), v)
}

/// `listener[ITEM[i]]`.
#[inline(never)]
pub(super) fn get<'s>(cx: &mut Cx<'s>, d: Data<'s>, l: Local<'s>, i: usize) -> JsResult<Local<'s>> {
    for like in [Ev::LikeListener, Ev::LikeWeak] {
        if let Some(like) = d.like(cx, like)
            && let Some(v) = cx.field_of(l, like, i)
        {
            return Ok(v);
        }
    }
    js::get(cx, l, ITEM.get(i).copied().unwrap_or("next"))
}

/// `listener[ITEM[i]] = v`.
#[inline(never)]
fn put<'s>(cx: &mut Cx<'s>, d: Data<'s>, l: Local<'s>, i: usize, v: Local<'s>) -> JsResult<()> {
    for like in [Ev::LikeListener, Ev::LikeWeak] {
        if let Some(like) = d.like(cx, like)
            && cx.set_field_of(l, like, i, v)
        {
            return Ok(());
        }
    }
    cx.put(l, ITEM.get(i).copied().unwrap_or("next"), v)
}

/// `previous.next = next`: `previous` is a Listener or a root.
#[inline(never)]
fn put_next<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    previous: Local<'s>,
    next: Local<'s>,
) -> JsResult<()> {
    if let Some(like) = d.like(cx, Ev::LikeRoot)
        && cx.set_field_of(previous, like, root::NEXT, next)
    {
        return Ok(());
    }
    put(cx, d, previous, item::NEXT, next)
}

#[inline(never)]
pub(super) fn flags<'s>(cx: &mut Cx<'s>, d: Data<'s>, l: Local<'s>) -> JsResult<i32> {
    let v = get(cx, d, l, item::FLAGS)?;
    match v.as_int32() {
        Some(n) => Ok(n),
        None => cx.to_int32(v),
    }
}

/// `root.size += by`, and the new size.
#[inline(never)]
pub(super) fn add_size<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    root: Local<'s>,
    by: f64,
) -> JsResult<Local<'s>> {
    let old = root_get(cx, d, root, root::SIZE)?;
    let new = Local::number(cx.to_number(old)? + by);
    root_put(cx, d, root, root::SIZE, new)?;
    root_get(cx, d, root, root::SIZE)
}

/// A new root `{ size: 1, next: undefined, resistStopPropagation }`.
pub(super) fn new_root<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    resist: bool,
) -> JsResult<Local<'s, JsObject>> {
    let like = d.object(cx, Ev::LikeRoot)?;
    let values = [Local::int32(1), Local::undefined(), Local::boolean(resist)];
    match cx.new_object_from(like, &values) {
        Some(o) => Ok(o),
        None => Err(broken(cx)),
    }
}

fn broken(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    cx.throw_type_error("ep9_rt: the model of a listener was changed")
}

/// What `new Listener` gets.
pub(super) struct New<'s> {
    pub(super) target: Local<'s>,
    pub(super) ty: Local<'s>,
    pub(super) previous: Local<'s>,
    pub(super) listener: Local<'s>,
    pub(super) flags: i32,
    /// The retainer of a weak listener.
    pub(super) weak: Local<'s>,
}

/// `new Listener(...)` (node:461-517): it is behind `previous` then.
pub(super) fn add<'s>(cx: &mut Cx<'s>, d: Data<'s>, new: &New<'s>) -> JsResult<Local<'s>> {
    if !is_quiet(cx, d)? {
        return add_slow(cx, d, new);
    }
    let flags = Local::int32(new.flags);
    let none = Local::undefined();
    let made = if new.flags & WEAK != 0 {
        if !cx.can_be_held_weakly(new.listener) || !cx.can_be_held_weakly(new.weak) {
            return Err(cx.throw_type_error("WeakRef: invalid target"));
        }
        let proto = cx.intrinsic(IntrinsicId::WeakRefPrototype);
        let callback: Local<'s> = cx.new_weak_ref(proto, new.listener).into();
        let key = cx.new_weak_ref(proto, new.weak).into();
        let like = d.object(cx, Ev::LikeWeak)?;
        cx.new_object_from(like, &[none, new.previous, callback, flags, callback, key])
    } else {
        let callback = callback_of(cx, new.listener);
        let like = d.object(cx, Ev::LikeListener)?;
        cx.new_object_from(like, &[none, new.previous, new.listener, flags, callback])
    };
    let Some(made) = made else {
        return Err(broken(cx));
    };
    put_next(cx, d, new.previous, made.into())?;
    if new.flags & WEAK != 0 {
        retain(cx, d, new, made)?;
    }
    Ok(made.into())
}

/// What a listener that is not weak runs: itself, or a function that calls its `handleEvent`.
fn callback_of<'s>(cx: &mut Cx<'s>, listener: Local<'s>) -> Local<'s> {
    if listener.is_callable() {
        return listener;
    }
    cx.new_builtin_closure(super::target::call_handle_event, "", 0, listener)
        .into()
}

/// Whether no prototype of a Listener has a key that its constructor writes: a program can put a setter for
/// `next` on `Object.prototype`.
fn is_quiet<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<bool> {
    let proto = d.object(cx, Ev::ListenerProto)?;
    for name in ITEM {
        let key = cx.key(name);
        if !cx.reads_undefined(proto, key) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The steps of the constructor one by one.
#[cold]
fn add_slow<'s>(cx: &mut Cx<'s>, d: Data<'s>, new: &New<'s>) -> JsResult<Local<'s>> {
    let proto = d.object(cx, Ev::ListenerProto)?;
    let made = cx.new_object_with_proto(proto);
    cx.put(made, "next", Local::undefined())?;
    put_next(cx, d, new.previous, made.into())?;
    cx.put(made, "previous", new.previous)?;
    cx.put(made, "listener", new.listener)?;
    cx.put(made, "flags", Local::int32(new.flags))?;
    cx.put(made, "removed", Local::boolean(false))?;
    let weak = js::get(cx, made, "weak")?;
    if js::truthy(cx, weak) {
        if !cx.can_be_held_weakly(new.listener) || !cx.can_be_held_weakly(new.weak) {
            return Err(cx.throw_type_error("WeakRef: invalid target"));
        }
        let proto = cx.intrinsic(IntrinsicId::WeakRefPrototype);
        let callback = cx.new_weak_ref(proto, new.listener);
        cx.put(made, "callback", callback)?;
        let key = cx.new_weak_ref(proto, new.weak);
        cx.put(made, "weakKeyRef", key)?;
        retain(cx, d, new, made)?;
        let callback = js::get(cx, made, "callback")?;
        cx.put(made, "listener", callback)?;
    } else {
        let callback = callback_of(cx, new.listener);
        cx.put(made, "callback", callback)?;
        cx.put(made, "listener", new.listener)?;
    }
    Ok(made.into())
}

/// `listener.same(listener, capture)`. The class keeps `capture` as a bit, so `this.capture` is true or false, and
/// `None` (a `capture` that is no Boolean: undefined for the options `null`) is the same as no listener.
#[inline(never)]
pub(super) fn same<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    l: Local<'s>,
    listener: Local<'s>,
    capture: Option<bool>,
) -> JsResult<bool> {
    if !l.is_object() {
        // (a value from `Object.prototype.next`: node's call throws)
        let f = js::get(cx, l, "same")?;
        let r = fail::call(cx, f, l, &[listener], "handler.same")?;
        return Ok(js::truthy(cx, r));
    }
    let flags = flags(cx, d, l)?;
    let mut mine = get(cx, d, l, item::LISTENER)?;
    if flags & WEAK != 0 {
        mine = js::deref(cx, mine, "this.listener")?;
    }
    Ok(js::same(cx, mine, listener) && Some(flags & CAPTURE != 0) == capture)
}

/// `listener.remove()` (node:552-571).
pub(super) fn remove<'s>(cx: &mut Cx<'s>, d: Data<'s>, l: Local<'s>) -> JsResult<()> {
    // (each read is a step: a prototype can have a getter for the key)
    if !get(cx, d, l, item::PREVIOUS)?.is_undefined() {
        let previous = get(cx, d, l, item::PREVIOUS)?;
        let next = get(cx, d, l, item::NEXT)?;
        put_next(cx, d, previous, next)?;
    }
    if !get(cx, d, l, item::NEXT)?.is_undefined() {
        let next = get(cx, d, l, item::NEXT)?;
        let previous = get(cx, d, l, item::PREVIOUS)?;
        put(cx, d, next, item::PREVIOUS, previous)?;
    }
    let flags = flags(cx, d, l)?;
    put(cx, d, l, item::FLAGS, Local::int32(flags | REMOVED))?;
    if flags & WEAK != 0 {
        release(cx, d, l)?;
    }
    Ok(())
}

// ---- weak listeners --------------------------------------------------------------------------------

/// The FinalizationRegistry and the WeakMap of the weak listeners, made at the first one.
fn weak_state<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
) -> JsResult<(Local<'s, JsObject>, Local<'s, JsObject>)> {
    if d.item(cx, Ev::WeakRegistry).is_undefined() {
        let cleanup = cx.new_builtin_closure(listener_gone, "", 1, d.value());
        let proto = cx.intrinsic(IntrinsicId::FinalizationRegistryPrototype);
        let registry = cx.new_finalization_registry(proto, cleanup);
        d.put(cx, Ev::WeakRegistry, registry)?;
        let map = cx.new_collection(Local::null(), ObjectClass::WeakMap);
        d.put(cx, Ev::WeakMap, map)?;
    }
    Ok((d.object(cx, Ev::WeakRegistry)?, d.object(cx, Ev::WeakMap)?))
}

/// The retainer keeps the function alive, and the registry knows the listener.
fn retain<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    new: &New<'s>,
    made: Local<'s, JsObject>,
) -> JsResult<()> {
    let (registry, map) = weak_state(cx, d)?;
    if !cx.can_be_held_weakly(new.target) {
        return Err(cx.throw_type_error("WeakRef: invalid target"));
    }
    // A weak ref, so that the listener does not keep the target alive.
    let proto = cx.intrinsic(IntrinsicId::WeakRefPrototype);
    let target = cx.new_weak_ref(proto, new.target);
    let held = cx.new_record(&[target.into(), made.into(), new.ty]);
    cx.finalization_registry_register(registry, new.listener, held, made)?;
    let set = match cx.collection_get(map, ObjectClass::WeakMap, new.weak)? {
        Some(set) => set,
        None => {
            let set = cx.new_collection(Local::null(), ObjectClass::Set).into();
            cx.collection_set(map, ObjectClass::WeakMap, new.weak, set)?;
            set
        }
    };
    cx.collection_set(set, ObjectClass::Set, new.listener, Local::undefined())
}

/// The weak listener `l` leaves the registry, and its function the set of its retainer.
fn release<'s>(cx: &mut Cx<'s>, d: Data<'s>, l: Local<'s>) -> JsResult<()> {
    let (registry, map) = weak_state(cx, d)?;
    if cx.can_be_held_weakly(l) {
        cx.finalization_registry_unregister(registry, l)?;
    }
    let mut parts = [Local::undefined(); 2];
    for (slot, (i, name)) in parts.iter_mut().zip([
        (item::WEAK_KEY, "this.weakKeyRef?"),
        (item::CALLBACK, "this.callback?"),
    ]) {
        let weak = get(cx, d, l, i)?;
        if !weak.is_undefined_or_null() {
            *slot = js::deref(cx, weak, name)?;
        }
    }
    let [key, listener] = parts;
    if !key.is_object() || listener.is_undefined() {
        return Ok(());
    }
    if let Some(set) = cx.collection_get(map, ObjectClass::WeakMap, key)? {
        cx.collection_delete(set, ObjectClass::Set, listener)?;
        if cx.collection_size(set, ObjectClass::Set)? == 0 {
            cx.collection_delete(map, ObjectClass::WeakMap, key)?;
        }
    }
    Ok(())
}

/// The function of a weak listener is gone: `target[kRemoveWeakListenerHelper](type, listener)`.
fn listener_gone<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let Some(held): Option<Local<'s, JsArray>> = args.get(0).as_array() else {
        return Ok(Local::undefined());
    };
    let part = |cx: &Cx<'s>, i: u64| cx.dense_element(held, i).unwrap_or(Local::undefined());
    let (target, listener, ty) = (part(cx, 0), part(cx, 1), part(cx, 2));
    let target = cx.weak_ref_deref(target)?;
    if target.is_undefined() {
        return Ok(target);
    }
    let key = d.key(cx, Ev::RemoveWeak)?;
    let f = js::get_key(cx, target, key)?;
    js::call(cx, f, target, &[ty, listener])
}

// ---- the class Listener ----------------------------------------------------------------------------

/// Nobody but this file makes one: a program reaches the class only through the private symbols.
fn new_listener<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if new_target.is_undefined() {
        return Err(fail::no_new(cx, &args, "Listener"));
    }
    Err(cx.throw_type_error("Illegal constructor"))
}

fn has<'s, const FLAG: i32>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    Ok(Local::boolean(flags(cx, d, this)? & FLAG != 0))
}

fn set_removed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let old = flags(cx, d, this)?;
    let new = match js::truthy(cx, args.get(0)) {
        true => old | REMOVED,
        false => old & !REMOVED,
    };
    put(cx, d, this, item::FLAGS, Local::int32(new))?;
    Ok(Local::undefined())
}

fn same_method<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let yes = same(cx, d, this, args.get(0), args.get(1).as_bool())?;
    Ok(Local::boolean(yes))
}

fn remove_method<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    remove(cx, d, this)?;
    Ok(Local::undefined())
}

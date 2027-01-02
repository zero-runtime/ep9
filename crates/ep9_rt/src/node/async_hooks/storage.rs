//! `AsyncLocalStorage`, `RunScope`, and the frames of the context (node's `AsyncContextFrame`).
//!
//! `run` puts what was there before back when nothing changed the frame that it set: a copy of the frame of before, or no
//! frame. In node each `run` ends with a new frame, in which the store has its old value. A program can tell a frame from its
//! copy: `disable` changes the frame of now in its place, and the callbacks made before the `run` hold the one of before. A
//! program that is outside of each `run` is again one with no context, whose promises cost nothing more.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, HostDataForm, HostTable, IntrinsicId, JsObject, JsResult, Local, ObjectClass, Rest,
    WellKnownSymbol,
};

use super::{Data, Item, STORAGE_FILE, calls, no_private, not_callable, proto_for};
use crate::node::errors::validate;
use crate::state;

const MAP: ObjectClass = ObjectClass::Map;

fn frame_class(t: &mut HostTable) {
    t.file("node:internal/async_context_frame");
    t.class("AsyncContextFrame", 2, new_frame);
}

fn storage_class(t: &mut HostTable) {
    t.file(STORAGE_FILE);
    t.class("AsyncLocalStorage", 0, new_storage);
    t.getter("name", name);
    t.method("disable", 0, disable);
    t.method("enterWith", 1, enter_with);
    t.method("run", 2, run);
    t.method("exit", 1, exit);
    t.method("getStore", 0, get_store)
        .short_with_data::<GetStore>(0);
    t.method("withScope", 1, with_scope);
    t.on_class();
    t.method("bind", 1, bind);
    t.method("snapshot", 0, snapshot);
}

fn scope_class(t: &mut HostTable) {
    t.file("node:internal/async_local_storage/run_scope");
    t.class("RunScope", 2, new_scope);
    t.method("dispose", 0, dispose);
    t.method(WellKnownSymbol::DISPOSE, 0, symbol_dispose);
}

pub(super) fn make<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let map = cx.intrinsic(IntrinsicId::MapPrototype);
    let map = calls::read(cx, map.into(), "constructor")?.as_function();
    let frame = cx.new_host_class(frame_class, d.value(), map)?;
    let proto = calls::read(cx, frame.into(), "prototype")?;
    d.put(cx, Item::FrameProto, proto)?;
    let storage = cx.new_host_class(storage_class, d.value(), None)?;
    d.put(cx, Item::Storage, storage)?;
    let scope = cx.new_host_class(scope_class, d.value(), None)?;
    d.put(cx, Item::RunScope, scope)?;
    let first = calls::closure(cx, call_first, "", 1, d.value());
    d.put(cx, Item::CallFirst, first)
}

// ---- the frames ----------------------------------------------------------------------------------

/// (No program gets this class but through a frame that `util.inspect` shows.)
fn new_frame<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(calls::type_error(cx, "Illegal constructor"))
}

/// The frame of now, in which `store` has the value `data`. undefined if that says nothing more than no frame at all.
fn with<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    store: Local<'s>,
    data: Local<'s>,
) -> JsResult<Local<'s>> {
    let now = cx.async_context();
    // (`now` has no other store)
    let alone = now.is_undefined()
        || match cx.collection_size(now, MAP)? {
            0 => true,
            1 => cx.collection_has(now, MAP, store)?,
            _ => false,
        };
    if alone {
        let key = d.key(cx, Item::DefaultValue)?;
        if let Some(default) = cx.private_get(store, key)
            && cx.same_value(default, data)
        {
            return Ok(Local::undefined());
        }
    }
    let frame = match alone {
        true => {
            let proto = d.object(cx, Item::FrameProto)?;
            cx.new_collection(proto, MAP)
        }
        false => copy(cx, d, now)?,
    };
    cx.collection_set(frame, MAP, store, data)?;
    Ok(frame.into())
}

/// A new frame with the stores of `from`.
fn copy<'s>(cx: &mut Cx<'s>, d: Data<'s>, from: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let proto = d.object(cx, Item::FrameProto)?;
    let frame = cx.new_collection(proto, MAP);
    if !cx.collection_copy(frame, from, MAP)? {
        let mut walk = cx.collection_cursor(from, MAP)?;
        while let Some((store, data)) = cx.collection_next(&mut walk) {
            cx.collection_set(frame, MAP, store, data)?;
        }
    }
    Ok(frame)
}

/// `getStore()` with no call; `None`: `store` is no AsyncLocalStorage.
#[inline(always)]
fn read<'s>(cx: &mut Cx<'s>, d: Data<'s>, store: Local<'s>) -> Option<Local<'s>> {
    let frame = cx.async_context();
    if !frame.is_undefined()
        && let Ok(Some(data)) = cx.collection_get(frame, MAP, store)
    {
        return Some(data);
    }
    let key = cx.as_key(d.item(cx, Item::DefaultValue))?;
    cx.private_get(store, key)
}

/// The context that `store.run(data, ..)` sets, for a part of the runtime that holds its own store (`node:test`).
pub(in crate::node) fn frame_with<'s>(
    cx: &mut Cx<'s>,
    store: Local<'s>,
    data: Local<'s>,
) -> JsResult<Local<'s>> {
    match state::with_current(|rt| rt.hooks.record(cx)).flatten() {
        Some(d) => with(cx, d, store, data),
        None => Ok(cx.async_context()),
    }
}

/// `store.getStore()` of such a store.
pub(in crate::node) fn value_of<'s>(cx: &mut Cx<'s>, store: Local<'s>) -> Local<'s> {
    let d = state::with_current(|rt| rt.hooks.record(cx)).flatten();
    d.and_then(|d| read(cx, d, store))
        .unwrap_or(Local::undefined())
}

// ---- class AsyncLocalStorage ---------------------------------------------------------------------

fn new_storage<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let proto = proto_for(cx, new_target, "AsyncLocalStorage")?;
    let none = Local::undefined();
    let default = d.key(cx, Item::DefaultValue)?;
    let name = d.key(cx, Item::StorageName)?;
    let o = cx.new_private_object(proto, default, none);
    cx.private_define(o, name, none);
    let options = args.get(0);
    if options.is_undefined() {
        return Ok(o.into());
    }
    validate::object(cx, options, "options".into(), 0)?;
    let value = calls::read(cx, options, "defaultValue")?;
    cx.private_set(o, default, value);
    let given = calls::read(cx, options, "name")?;
    if !given.is_undefined() {
        let given = calls::read(cx, options, "name")?;
        let text = cx.to_string(given)?;
        cx.private_set(o, name, text);
    }
    Ok(o.into())
}

fn name<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, Item::StorageName)?;
    match cx.private_get(this, key) {
        Some(name) if name.is_undefined() => calls::text(cx, ""),
        Some(name) => Ok(name),
        None => Err(no_private(cx, "#name", "read")),
    }
}

/// node changes the frame in its place, so each callback that holds it sees no store any more.
fn disable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let frame = cx.async_context();
    if !frame.is_undefined() && cx.collection_delete(frame, MAP, this)? {
        state::with_current(|rt| {
            rt.hooks
                .disabled
                .set(rt.hooks.disabled.get().wrapping_add(1));
        });
    }
    Ok(Local::undefined())
}

/// How often a frame changed in its place.
fn disabled() -> u32 {
    state::with_current(|rt| rt.hooks.disabled.get()).unwrap_or(0)
}

fn enter_with<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let frame = with(cx, d, this, args.get(0))?;
    cx.swap_async_context(frame);
    Ok(Local::undefined())
}

fn get_store<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    match read(cx, d, this) {
        Some(data) => Ok(data),
        None => Err(no_private(cx, "#defaultValue", "read")),
    }
}

struct GetStore;

impl HostDataForm for GetStore {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        data: Local<'s>,
        this: Local<'s>,
        _a: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        read(cx, Data::from(data)?, this)
    }
}

/// `store.getStore()`, and true if it is the method of the class: a subclass can have its own.
fn call_get_store<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    store: Local<'s>,
) -> JsResult<(Local<'s>, bool)> {
    let key = d.key(cx, Item::KeyGetStore)?;
    let f = cx.read_prop(store, key)?;
    if cx.runs_host(f, get_store)
        && let Some(data) = read(cx, d, store)
    {
        return Ok((data, true));
    }
    Ok((calls::call_as(cx, f, store, "this.getStore", &[])?, false))
}

/// `store.enterWith(data)`. True if it is the method of the class.
fn call_enter_with<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    store: Local<'s>,
    data: Local<'s>,
) -> JsResult<bool> {
    let key = d.key(cx, Item::KeyEnterWith)?;
    let f = cx.read_prop(store, key)?;
    if cx.runs_host(f, enter_with) {
        let frame = with(cx, d, store, data)?;
        cx.swap_async_context(frame);
        return Ok(true);
    }
    calls::call_as(cx, f, store, "this.enterWith", &[data])?;
    Ok(false)
}

fn run<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    run_steps(cx, d, this, args.get(0), args.get(1), args.rest(2))
}

fn run_steps<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    data: Local<'s>,
    f: Local<'s>,
    rest: Rest<'s>,
) -> JsResult<Local<'s>> {
    let (prior, read) = call_get_store(cx, d, this)?;
    if cx.same_value(prior, data) {
        return apply(cx, d, f, rest);
    }
    let before = cx.async_context();
    let own = call_enter_with(cx, d, this, data)? && read;
    let (mine, changes) = (cx.async_context(), disabled());
    let out = apply(cx, d, f, rest);
    let same = own && cx.async_context().is_same_bits(&mine) && disabled() == changes;
    if same && before.is_undefined() {
        cx.swap_async_context(before);
        return out;
    }
    let back = |cx: &mut Cx<'s>| {
        if same {
            // (the callbacks that hold `before` keep it if `disable` changes the frame of now)
            let frame = copy(cx, d, before)?;
            cx.swap_async_context(frame);
            return Ok(());
        }
        call_enter_with(cx, d, this, prior).map(|_| ())
    };
    match out {
        Ok(v) => back(cx).map(|()| v),
        Err(t) => {
            let at = cx.thrown_at();
            let e = cx.catch_exception(t)?;
            back(cx)?;
            Err(cx.throw_again(e, at))
        }
    }
}

/// `ReflectApply(f, null, rest)`.
fn apply<'s>(cx: &mut Cx<'s>, d: Data<'s>, f: Local<'s>, rest: Rest<'s>) -> JsResult<Local<'s>> {
    match f.is_callable() {
        true => cx.call_args(f, Local::null(), rest),
        false => not_callable(cx, d, f),
    }
}

/// `exit(fn, ...args)` is `this.run(undefined, fn, ...args)`.
fn exit<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, Item::KeyRun)?;
    let f = cx.read_prop(this, key)?;
    if cx.runs_host(f, run) {
        return run_steps(cx, d, this, Local::undefined(), args.get(0), args.rest(1));
    }
    if !f.is_callable() {
        return Err(calls::type_error(cx, "this.run is not a function"));
    }
    let mut list = cx.args_builder();
    list.push(cx, Local::undefined())?;
    list.push(cx, args.get(0))?;
    for v in args.rest(1).iter() {
        list.push(cx, v)?;
    }
    cx.call_built(f, this, list)
}

fn with_scope<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let class = d.item(cx, Item::RunScope);
    calls::construct(cx, class, &[this, args.get(0)])
}

fn bind<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    bind_one(cx, d, args.get(0))
}

fn snapshot<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let first = d.item(cx, Item::CallFirst);
    bind_one(cx, d, first)
}

/// `AsyncResource.bind(fn)`.
fn bind_one<'s>(cx: &mut Cx<'s>, d: Data<'s>, f: Local<'s>) -> JsResult<Local<'s>> {
    let class = d.item(cx, Item::Resource);
    let bind = calls::read(cx, class, "bind")?;
    calls::call_as(cx, bind, class, "AsyncResource.bind", &[f])
}

/// `(cb, ...args) => cb(...args)`.
fn call_first<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = args.get(0);
    match f.is_callable() {
        true => cx.call_args(f, Local::undefined(), args.rest(1)),
        false => Err(calls::type_error(cx, "cb is not a function")),
    }
}

// ---- class RunScope ------------------------------------------------------------------------------

fn new_scope<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let proto = proto_for(cx, new_target, "RunScope")?;
    let storage = args.get(0);
    let f = calls::read(cx, storage, "getStore")?;
    let previous = calls::call_as(cx, f, storage, "storage.getStore", &[])?;
    let o = cx.new_object_with_proto(proto);
    for (item, v) in [
        (Item::ScopeStorage, storage),
        (Item::ScopePrevious, previous),
        (Item::ScopeDisposed, Local::boolean(false)),
    ] {
        let key = d.key(cx, item)?;
        cx.private_define(o, key, v);
    }
    call_enter_with(cx, d, storage, args.get(1))?;
    Ok(o.into())
}

fn dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, Item::ScopeDisposed)?;
    let Some(disposed) = cx.private_get(this, key) else {
        return Err(no_private(cx, "#disposed", "read"));
    };
    if cx.to_boolean(disposed) {
        return Ok(Local::undefined());
    }
    cx.private_set(this, key, Local::boolean(true));
    let [storage, previous] = [Item::ScopeStorage, Item::ScopePrevious].map(|item| {
        let key = cx.as_key(d.item(cx, item));
        key.and_then(|key| cx.private_get(this, key))
            .unwrap_or(Local::undefined())
    });
    call_enter_with(cx, d, storage, previous)?;
    Ok(Local::undefined())
}

/// `[Symbol.dispose]()` is `this.dispose()`.
fn symbol_dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, Item::KeyDispose)?;
    let f = calls::read_key(cx, this, key)?;
    calls::call_as(cx, f, this, "this.dispose", &[])?;
    Ok(Local::undefined())
}

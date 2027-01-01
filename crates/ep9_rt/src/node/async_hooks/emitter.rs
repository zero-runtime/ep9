//! `EventEmitterAsyncResource` of `node:events` (`lib/events.js`, first from addaleax's eventemitter-asyncresource, MIT):
//! an emitter whose listeners run in the context of the place that made it. `node:events` makes the class at the first
//! read of the property.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostTable, JsObject, JsResult, Local};

use super::{Data, FILE_EVENTS, Item, calls, no_private, resource};
use crate::node::errors::validate;
use crate::node::{get, shared};

fn resource_class(t: &mut HostTable) {
    t.file(FILE_EVENTS);
    t.class("EventEmitterReferencingAsyncResource", 3, new_resource);
    t.getter("eventEmitter", event_emitter);
}

fn class(t: &mut HostTable) {
    t.file(FILE_EVENTS);
    t.class("EventEmitterAsyncResource", 0, new_emitter);
    t.method("emit", 1, emit);
    t.method("emitDestroy", 0, emit_destroy);
    t.getter("asyncId", async_id);
    t.getter("triggerAsyncId", trigger_async_id);
    t.getter("asyncResource", async_resource);
}

/// The class. `k`: the keep table.
pub(crate) fn emitter_class<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    get(cx, k, "node:async_hooks")?;
    let Some(d) = shared(cx)?.hooks.record(cx) else {
        return Err(calls::type_error(
            cx,
            "ep9_rt: node:async_hooks has no record",
        ));
    };
    let made = d.item(cx, Item::Emitter);
    if made.is_object() {
        return Ok(made);
    }
    for (item, name) in [
        (Item::EmitterOwn, "#asyncResource"),
        (Item::EmitterOf, "#eventEmitter"),
    ] {
        let name = cx.new_private_name(name);
        d.put(cx, item, name.value())?;
    }
    let parent = d.item(cx, Item::Resource).as_function();
    let resource = cx.new_host_class(resource_class, d.value(), parent)?;
    d.put(cx, Item::EmitterResource, resource)?;
    let events = get(cx, k, "node:events")?;
    let class = cx.new_host_class(class, d.value(), events.as_function())?;
    d.put(cx, Item::Emitter, class)?;
    Ok(class.into())
}

// ---- class EventEmitterReferencingAsyncResource --------------------------------------------------

fn new_resource<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if new_target.is_undefined() {
        let text = "Class constructor EventEmitterReferencingAsyncResource cannot be invoked without 'new'";
        return Err(calls::type_error(cx, text));
    }
    let given = [args.get(1), args.get(2)];
    let this = cx.construct_super(args.callee(), &given, new_target)?;
    let key = d.key(cx, Item::EmitterOf)?;
    cx.private_define(this, key, args.get(0));
    Ok(this.into())
}

fn event_emitter<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    private(cx, d, this, Item::EmitterOf, "#eventEmitter")
}

fn private<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    item: Item,
    name: &str,
) -> JsResult<Local<'s>> {
    let key = d.key(cx, item)?;
    match cx.private_get(this, key) {
        Some(v) => Ok(v),
        None => Err(no_private(cx, name, "read")),
    }
}

// ---- class EventEmitterAsyncResource -------------------------------------------------------------

fn new_emitter<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if new_target.is_undefined() {
        let text = "Class constructor EventEmitterAsyncResource cannot be invoked without 'new'";
        return Err(calls::type_error(cx, text));
    }
    let mut options = args.get(0);
    let mut name = options;
    if options.is_string() {
        options = Local::undefined();
    } else {
        let class: Local<'s> = args.callee().into();
        name = option_name(cx, options)?;
        if new_target.is_same_bits(&class) {
            validate::string(cx, name, "options.name".into())?;
            name = option_name(cx, options)?;
        }
        if !cx.to_boolean(name) {
            name = calls::read(cx, new_target, "name")?;
        }
    }
    let this = cx.construct_super(args.callee(), &[options], new_target)?;
    let class = d.item(cx, Item::EmitterResource);
    let own = calls::construct(cx, class, &[this.into(), name, options])?;
    let key = d.key(cx, Item::EmitterOwn)?;
    cx.private_define(this, key, own);
    Ok(this.into())
}

/// `options?.name`.
fn option_name<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<Local<'s>> {
    match options.is_undefined_or_null() {
        true => Ok(Local::undefined()),
        false => calls::read(cx, options, "name"),
    }
}

fn own<'s>(cx: &mut Cx<'s>, args: &Args<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, args)?;
    private(cx, d, this, Item::EmitterOwn, "#asyncResource")
}

/// `emit(event, ...args)`: `super.emit` in the scope of the resource.
fn emit<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let own = private(cx, d, this, Item::EmitterOwn, "#asyncResource")?;
    // (the HomeObject of the method is the prototype of the class)
    let class = d.object(cx, Item::Emitter)?;
    let parent = cx.get_prototype_of(class)?;
    let proto = calls::read(cx, parent, "prototype")?;
    let f = calls::read(cx, proto, "emit")?;
    resource::run(cx, d, own, f, this, args.rest(0))
}

fn emit_destroy<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, &args, this)?;
    call(cx, own, "emitDestroy")?;
    Ok(Local::undefined())
}

fn async_id<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, &args, this)?;
    call(cx, own, "asyncId")
}

fn trigger_async_id<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, &args, this)?;
    call(cx, own, "triggerAsyncId")
}

fn async_resource<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    own(cx, &args, this)
}

/// `o[name]()`.
fn call<'s>(cx: &mut Cx<'s>, o: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    let f = calls::read(cx, o, name)?;
    calls::call_as(cx, f, o, name, &[])
}

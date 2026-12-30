//! The part of `Hash` that is a stream: a port of `lib/internal/streams/lazy_transform.js` of node v24.22.1
//! (MIT). node:stream is not loaded before a program uses a Hash as a stream.
//!
//! ```text
//!  Hash.prototype ─► LazyTransform.prototype ─► closed ─► Object.prototype     no stream so far
//!                    { _readableState, _writableState }    { on, once, pipe, write, end, .. }: accessors
//!  the first read or write of a name of `closed`, or of one of the 2 states ─► node:stream is loaded:
//!  Hash.prototype ─► LazyTransform.prototype ─► Transform.prototype            as in node
//! ```
//!
//! The first read of `_readableState` or `_writableState` of a Hash makes its stream (node's way).

use ep9_vm::{Args, Cx, HostTable, JsObject, JsResult, Local, PropertyDescriptor, WellKnownSymbol};

use super::Item;
use super::calls;
use super::checks::old_kind;
use super::data::Data;
use super::lists::words;
use crate::node::get;

/// `LazyTransform`, the parent of `Hash`.
pub(super) fn lazy_transform(t: &mut HostTable) {
    t.file("node:internal/streams/lazy_transform");
    t.function_class("LazyTransform", 1, new_lazy);
    // (node: functions with no name)
    t.accessor("_readableState", read_state::<false>, write_state::<false>)
        .enumerable()
        .named("")
        .constructs();
    t.accessor("_writableState", read_state::<true>, write_state::<true>)
        .enumerable()
        .named("")
        .constructs();
}

/// The names with which the use of a stream starts.
const NAMES: &str = "on once addListener prependListener emit pipe read resume pause setEncoding write end \
     cork setDefaultEncoding destroy destroyed readable writable";

/// The object `closed`.
pub(super) fn closed(t: &mut HostTable) {
    for name in words(NAMES) {
        t.accessor(name, closed_get, closed_set);
    }
    t.accessor(WellKnownSymbol::ASYNC_ITERATOR, closed_get, closed_set);
}

fn new_lazy<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let key = data.key(cx, Item::KeyOptions)?;
    if !nt.is_object() {
        cx.put(this, key, args.get(0))?;
        return Ok(Local::undefined());
    }
    let o = old_kind(cx, nt, Local::undefined())?;
    cx.put(o, key, args.get(0))?;
    Ok(o)
}

/// Loads node:stream, if no Hash was a stream so far: its class `Transform`.
fn open<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(class) = data.item(cx, Item::Transform).as_object() {
        return Ok(class);
    }
    let k = data.object(cx, Item::Keep)?;
    let stream = get(cx, k, "node:stream")?;
    let class = calls::read(cx, stream, "Transform")?;
    let proto = calls::read(cx, class, "prototype")?;
    let Some(class) = class.as_object() else {
        return Err(calls::type_error(
            cx,
            "ep9_rt: node:stream has no Transform",
        ));
    };
    let lazy = data.object(cx, Item::LazyProto)?;
    // (a program can have put another prototype there)
    if cx
        .get_prototype_of(lazy)?
        .is_same_bits(&data.item(cx, Item::Closed))
    {
        cx.set_prototype_of(lazy, proto)?;
        let lazy = data.object(cx, Item::Lazy)?;
        cx.set_prototype_of(lazy, class)?;
    }
    data.put(cx, Item::TransformProto, proto)?;
    data.put(cx, Item::Transform, class)?;
    Ok(class)
}

/// The key of the accessor of `closed` that runs, from the name of the function (`get on`).
fn closed_key<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, ep9_vm::JsKey>> {
    let name = calls::own_name(cx, args)?;
    let name = name.get(4..).unwrap_or_default();
    Ok(match name.starts_with('[') {
        true => cx.well_known_symbol(WellKnownSymbol::ASYNC_ITERATOR).into(),
        false => cx.key(name),
    })
}

fn closed_get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    open(cx, data)?;
    let (key, proto) = (
        closed_key(cx, &args)?,
        data.object(cx, Item::TransformProto)?,
    );
    cx.get_with_receiver(proto, key, this)
}

fn closed_set<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    open(cx, data)?;
    let (key, proto) = (
        closed_key(cx, &args)?,
        data.object(cx, Item::TransformProto)?,
    );
    cx.set_with_receiver(proto, key, args.get(0), this)?;
    Ok(Local::undefined())
}

fn state_name(is_writable: bool) -> &'static str {
    match is_writable {
        true => "_writableState",
        false => "_readableState",
    }
}

/// The getter of a state: it makes the stream, whose constructor writes both states.
fn read_state<'s, const WRITABLE: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let class = open(cx, data)?;
    let key = data.key(cx, Item::KeyOptions)?;
    let options = calls::read_key(cx, this, key)?;
    calls::call(cx, class.into(), this, &[options])?;
    let state = calls::read(cx, this, state_name(true))?;
    cx.put(state, "decodeStrings", Local::boolean(false))?;
    let v = calls::read(cx, this, state_name(WRITABLE))?;
    old_kind(cx, nt, v)
}

fn write_state<'s, const WRITABLE: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(o) = this.as_object() else {
        return Err(calls::type_error(
            cx,
            "Object.defineProperty called on non-object",
        ));
    };
    let own = PropertyDescriptor::data(args.get(0), true, true, true);
    calls::define(cx, o, state_name(WRITABLE), own)?;
    old_kind(cx, nt, Local::undefined())
}

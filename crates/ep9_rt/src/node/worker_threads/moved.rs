//! `moveMessagePortToContext`: a port whose object, messages and errors are of the realm of a `vm` context (node's
//! `MessagePort::MoveToContext` of src/node_messaging.cc, and the plain half of `emitMessage` of
//! lib/internal/per_context/messageport.js, v24.22.1, MIT).
//!
//! ```text
//!  move(port, context)    the end leaves the port ─► a new port object made in the realm of the context
//!  a message for it       the realm of the context ─► the value is read there ─► port.onmessage(event)
//! ```
//!
//! Such a port is no EventTarget: it has the members that are C++ in node, and a program sets `onmessage`.

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, ObjectClass};

use super::super::event_target::data::Data;
use super::super::event_target::js;
use super::{Io, Message, close, new_port, open_in, post_message, set_ref, start_port, take_end};
use crate::clone;

/// The places of the record of a context.
const GLOBAL: u64 = 0;
const PROTO: u64 = 1;
/// A keep table with the DOMException of the realm.
const KEEP: u64 = 2;

fn table(t: &mut HostTable) {
    t.function_class("MessagePort", 0, super::message_port);
    t.method("postMessage", 0, post);
    t.method("start", 0, start);
    t.method("close", 0, host_close);
    t.method("ref", 0, reference::<true>);
    t.method("unref", 0, reference::<false>);
    t.method("hasRef", 0, has_ref);
}

/// The record of the context with the global object `g`.
fn record_of<'s>(
    cx: &mut Cx<'s>,
    io: Data<'s>,
    g: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsArray>> {
    let all = match io.item(cx, Io::Contexts).as_object() {
        Some(all) => all,
        None => {
            let all = cx.new_collection(Local::null(), ObjectClass::WeakMap);
            io.put(cx, Io::Contexts, all)?;
            all
        }
    };
    let known = cx.collection_get(all, ObjectClass::WeakMap, g)?;
    if let Some(record) = known.and_then(|r| r.as_array()) {
        return Ok(record);
    }
    let record = cx.with_realm(g, |cx| {
        let class = cx.new_host_class(table, io.value(), None)?;
        let proto = cx.get(class, "prototype")?;
        let keep = cx.new_object();
        let mods = cx.new_object_with_proto(Local::null());
        cx.create_data_property_or_throw(keep, "mods", mods)?;
        Ok(cx.new_record(&[g.into(), proto, keep.into()]))
    })?;
    cx.collection_set(all, ObjectClass::WeakMap, g, record)?;
    Ok(record)
}

/// The record of the port with the handle `id`, if it is in a context.
pub(super) fn of<'s>(
    cx: &mut Cx<'s>,
    io: Data<'s>,
    id: u32,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let Some(all) = io.item(cx, Io::Moved).as_object() else {
        return Ok(None);
    };
    let key = Local::number(f64::from(id));
    let record = cx.collection_get(all, ObjectClass::Map, key)?;
    Ok(record.and_then(|r| r.as_array()))
}

/// The port with the handle `id` closed.
pub(super) fn forget<'s>(cx: &mut Cx<'s>, io: Data<'s>, id: u32) -> JsResult<()> {
    if let Some(all) = io.item(cx, Io::Moved).as_object() {
        cx.collection_delete(all, ObjectClass::Map, Local::number(f64::from(id)))?;
    }
    Ok(())
}

/// The new port `key` is made in the context `record`.
pub(super) fn enter<'s>(
    cx: &mut Cx<'s>,
    io: Data<'s>,
    key: Local<'s>,
    record: Local<'s, JsArray>,
) -> JsResult<()> {
    let all = match io.item(cx, Io::Moved).as_object() {
        Some(all) => all,
        None => {
            let all = cx.new_collection(Local::null(), ObjectClass::Map);
            io.put(cx, Io::Moved, all)?;
            all
        }
    };
    cx.collection_set(all, ObjectClass::Map, key, record)?;
    Ok(())
}

/// The prototype of a port in the context `record`.
pub(super) fn proto<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsObject>> {
    let proto = cx
        .dense_element(record, PROTO)
        .unwrap_or(Local::undefined());
    cx.to_object(proto)
}

/// Runs `f` in the realm of `record`; the ports that it makes are of that context.
fn within<'s, R>(
    cx: &mut Cx<'s>,
    io: Data<'s>,
    record: Local<'s, JsArray>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<R>,
) -> JsResult<R> {
    let g = cx
        .dense_element(record, GLOBAL)
        .unwrap_or(Local::undefined());
    let g = cx.to_object(g)?;
    let old = io.item(cx, Io::Inside);
    io.put(cx, Io::Inside, record)?;
    let r = cx.with_realm(g, f);
    io.put(cx, Io::Inside, old)?;
    r
}

/// `moveMessagePortToContext` behind its checks: the port with the handle `id` goes to the context with the global
/// object `g`.
pub(super) fn into_context<'s>(
    cx: &mut Cx<'s>,
    io: Data<'s>,
    id: u32,
    g: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let record = record_of(cx, io, g)?;
    let Some(end) = take_end(cx, id)? else {
        return Ok(Local::undefined());
    };
    let port = within(cx, io, record, |cx| new_port(cx, io, end, true))?;
    Ok(port.into())
}

/// The value of a message for a port in the context `record`.
pub(super) fn read<'s>(
    cx: &mut Cx<'s>,
    io: Data<'s>,
    record: Local<'s, JsArray>,
    m: &Message,
) -> JsResult<Local<'s>> {
    let keep = cx.dense_element(record, KEEP).unwrap_or(Local::undefined());
    let keep = cx.to_object(keep)?;
    within(cx, io, record, |cx| Ok(open_in(cx, io, keep, m, true)?.0))
}

/// A message for `port` in the context `record`.
pub(super) fn deliver<'s>(
    cx: &mut Cx<'s>,
    io: Data<'s>,
    record: Local<'s, JsArray>,
    port: Local<'s>,
    m: &Message,
) -> JsResult<()> {
    let keep = cx.dense_element(record, KEEP).unwrap_or(Local::undefined());
    let keep = cx.to_object(keep)?;
    within(cx, io, record, |cx| {
        let (data, ports, ty) = match open_in(cx, io, keep, m, true) {
            Ok((value, ports)) => (value, ports, "message"),
            Err(t) => (cx.catch_exception(t)?, Local::undefined(), "messageerror"),
        };
        let handler = js::get(
            cx,
            port,
            if ty == "message" {
                "onmessage"
            } else {
                "onmessageerror"
            },
        )?;
        if !handler.is_callable() {
            return Ok(());
        }
        let ports = match ports.is_undefined() {
            true => cx.new_array().into(),
            false => ports,
        };
        let event = cx.new_object();
        let ty = cx.new_string(ty)?;
        for (name, v) in [
            ("data", data),
            ("target", port),
            ("type", ty.into()),
            ("ports", ports),
        ] {
            cx.create_data_property_or_throw(event, name, v)?;
        }
        js::call(cx, handler, port, &[event.into()])?;
        Ok(())
    })
}

/// `port.postMessage(..)`: its errors are of the realm of the context.
fn post<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = match post_message(cx, this, args, nt) {
        Ok(v) => return Ok(v),
        Err(t) => t,
    };
    let e = cx.catch_exception(t)?;
    let io = Data::of(cx, &args)?;
    let id = super::this_port(cx, io, this)?;
    if let Some(record) = of(cx, io, id)?
        && let Some(keep) = cx.dense_element(record, KEEP).and_then(|k| k.as_object())
        && !is_own_error(cx, e)?
        && let Some(o) = e.as_object()
    {
        let (name, message) = (cx.get(o, "name")?, cx.get(o, "message")?);
        let (name, message) = (cx.to_rust_string(name)?, cx.to_rust_string(message)?);
        if name == "DataCloneError" {
            let e = clone::new_dom_exception(cx, keep, &message, &name)?;
            return Err(cx.throw(e));
        }
    }
    Err(cx.throw(e))
}

/// `e instanceof Error` of this realm.
fn is_own_error<'s>(cx: &mut Cx<'s>, e: Local<'s>) -> JsResult<bool> {
    let class = cx.intrinsic(IntrinsicId::Error);
    cx.instance_of(e, class)
}

fn start<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = Data::of(cx, &args)?;
    start_port(cx, io, this)?;
    Ok(Local::undefined())
}

fn host_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = Data::of(cx, &args)?;
    close(cx, io, this)?;
    Ok(Local::undefined())
}

fn reference<'s, const ON: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = Data::of(cx, &args)?;
    set_ref(cx, io, this, ON)?;
    Ok(Local::undefined())
}

fn has_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = Data::of(cx, &args)?;
    let refed = super::has_ref(cx, io, this)?;
    Ok(refed.map_or(Local::undefined(), Local::boolean))
}

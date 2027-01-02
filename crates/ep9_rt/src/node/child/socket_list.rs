//! `SocketListSend` and `SocketListReceive`: lib/internal/socket_list.js (Node.js v24.22.1, MIT: `THIRD-PARTY-LICENSE`,
//! "Node.js"). A server asks each process that it sent connections to how many of them are open, and hears when the last
//! one has closed.
//!
//! ```text
//!  server.getConnections ─► SocketListSend ─ NODE_SOCKET_GET_COUNT ───► SocketListReceive ─ NODE_SOCKET_COUNT ─►
//!  server.close          ─►                ─ NODE_SOCKET_NOTIFY_CLOSE ►  (waits for 'empty') ─ NODE_SOCKET_ALL_CLOSED ─►
//! ```

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsArray, JsResult, Local};

use super::super::errors::{Code, host};
use super::data::{
    ChildData, Cp, assign_prop, call_fn, call_method, emit_ev, get_prop, get_slot, js_str,
    match_ascii_table, mk_cb, mk_rec, on_ev, put_d, put_prop,
};

const FILE: &str = "node:internal/socket_list";

fn send_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("SocketListSend", 2, send_ctor);
    t.method("_request", 4, request);
    t.method("close", 1, close);
    t.method("getConnections", 1, get_connections);
}

fn receive_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("SocketListReceive", 2, receive_ctor);
    t.method("add", 1, add_method);
}

/// The list of the sockets of the server `key` that went to `target` (`sent`), or came from it.
pub(super) fn new_list<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    sent: bool,
    target: Local<'s>,
    key: Local<'s>,
) -> JsResult<Local<'s>> {
    let at = match sent {
        true => Cp::SocketListSendClass,
        false => Cp::SocketListReceiveClass,
    };
    if d.item(cx, at).is_undefined() {
        let parent = d.item(cx, Cp::EventEmitter).as_function();
        let table = if sent { send_table } else { receive_table };
        let class = cx.new_host_class(table, d.value(), parent)?;
        put_d(cx, d, at, class.into())?;
    }
    let class = d.object(cx, at)?;
    Ok(cx.construct(class, &[target, key], class)?.into())
}

/// The new object of a class of this file, with the fields of both.
fn start<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    nt: Local<'s>,
    sent: bool,
) -> JsResult<(ChildData<'s>, Local<'s>)> {
    let d = ChildData::of(cx, args)?;
    let Some(nt) = nt.as_object() else {
        return Err(cx.throw_type_error("Class constructor cannot be invoked without 'new'"));
    };
    let this: Local<'s> = cx
        .ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?
        .into();
    let emitter = d.item(cx, Cp::EventEmitter);
    cx.call(emitter, this, &[])?;
    if !sent {
        assign_prop(cx, this, "connections", Local::int32(0))?;
    }
    assign_prop(cx, this, "key", args.get(1))?;
    assign_prop(cx, this, "child", args.get(0))?;
    Ok((d, this))
}

/// The record of a closure of this file, and the module.
fn bound<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(ChildData<'s>, Local<'s, JsArray>)> {
    if let Some(record) = cx.closure_data(args.callee()).as_array()
        && let Some(d) = ChildData::from(get_slot(cx, record, 0))
    {
        return Ok((d, record));
    }
    Err(cx.throw_type_error("ep9_rt: the record of a socket list is missing"))
}

/// `{ cmd, key }`.
fn message<'s>(cx: &mut Cx<'s>, cmd: &str, key: Local<'s>) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    let cmd = js_str(cx, cmd)?;
    put_prop(cx, o, "cmd", cmd)?;
    put_prop(cx, o, "key", key)?;
    Ok(o.into())
}

// ---- the sender -------------------------------------------------------------------------------------

fn send_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, this) = start(cx, &args, nt, true)?;
    let record = mk_rec(cx, &[d.value(), this]);
    let f = mk_cb(cx, on_exit, "", 0, record.into());
    on_ev(cx, args.get(0), "once", "exit", f)?;
    Ok(this)
}

fn on_exit<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, record) = bound(cx, &args)?;
    let list = get_slot(cx, record, 1);
    emit_ev(cx, d, list, "exit", &[list])?;
    Ok(Local::undefined())
}

// The record of a question: the list, the answer that it waits for, the callback, the two listeners, and if the
// callback wants the count only.
const LIST: u64 = 1;
const CMD: u64 = 2;
const CALLBACK: u64 = 3;
const ON_CLOSE: u64 = 4;
const ON_REPLY: u64 = 5;
const COUNT_ONLY: u64 = 6;

fn ask<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    list: Local<'s>,
    [msg, cmd, swallow, callback]: [Local<'s>; 4],
    count_only: bool,
) -> JsResult<()> {
    let none = Local::undefined();
    let only = Local::boolean(count_only);
    let record = mk_rec(cx, &[d.value(), list, cmd, callback, none, none, only]);
    let on_close = mk_cb(cx, on_close, "onclose", 0, record.into());
    let on_reply = mk_cb(cx, on_reply, "onreply", 1, record.into());
    super::data::set_slot(cx, record, ON_CLOSE, on_close)?;
    super::data::set_slot(cx, record, ON_REPLY, on_reply)?;
    let child = get_prop(cx, list, "child")?;
    let connected = get_prop(cx, child, "connected")?;
    if !cx.to_boolean(connected) {
        call_fn(cx, on_close, none, &[])?;
        return Ok(());
    }
    call_method(cx, child, "_send", &[msg, none, swallow])?;
    on_ev(cx, child, "once", "disconnect", on_close)?;
    on_ev(cx, child, "on", "internalMessage", on_reply)
}

fn request<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let all = [0, 1, 2, 3].map(|i| args.get(i));
    ask(cx, d, this, all, false)?;
    Ok(Local::undefined())
}

fn on_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, record) = bound(cx, &args)?;
    let list = get_slot(cx, record, LIST);
    let child = get_prop(cx, list, "child")?;
    let f = get_slot(cx, record, ON_REPLY);
    on_ev(cx, child, "removeListener", "internalMessage", f)?;
    let e = host::error_of(cx, Code::ChildClosedBeforeReply, &[])?;
    let callback = get_slot(cx, record, CALLBACK);
    call_fn(cx, callback, Local::undefined(), &[e])?;
    Ok(Local::undefined())
}

fn on_reply<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, record) = bound(cx, &args)?;
    let (msg, list) = (args.get(0), get_slot(cx, record, LIST));
    let cmd = get_prop(cx, msg, "cmd")?;
    if !cx.is_strictly_equal(cmd, get_slot(cx, record, CMD)) {
        return Ok(Local::undefined());
    }
    let (key, own) = (get_prop(cx, msg, "key")?, get_prop(cx, list, "key")?);
    if !cx.is_strictly_equal(key, own) {
        return Ok(Local::undefined());
    }
    let child = get_prop(cx, list, "child")?;
    let f = get_slot(cx, record, ON_CLOSE);
    on_ev(cx, child, "removeListener", "disconnect", f)?;
    let f = get_slot(cx, record, ON_REPLY);
    on_ev(cx, child, "removeListener", "internalMessage", f)?;
    let given = match get_slot(cx, record, COUNT_ONLY).as_bool() {
        Some(true) => get_prop(cx, msg, "count")?,
        _ => msg,
    };
    let callback = get_slot(cx, record, CALLBACK);
    call_fn(cx, callback, Local::undefined(), &[Local::null(), given])?;
    Ok(Local::undefined())
}

fn close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let key = get_prop(cx, this, "key")?;
    let msg = message(cx, "NODE_SOCKET_NOTIFY_CLOSE", key)?;
    let cmd = js_str(cx, "NODE_SOCKET_ALL_CLOSED")?;
    let all = [msg, cmd, Local::boolean(true), args.get(0)];
    ask(cx, d, this, all, false)?;
    Ok(Local::undefined())
}

fn get_connections<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let key = get_prop(cx, this, "key")?;
    let msg = message(cx, "NODE_SOCKET_GET_COUNT", key)?;
    let cmd = js_str(cx, "NODE_SOCKET_COUNT")?;
    let all = [msg, cmd, Local::boolean(false), args.get(0)];
    ask(cx, d, this, all, true)?;
    Ok(Local::undefined())
}

// ---- the receiver -----------------------------------------------------------------------------------

fn receive_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, this) = start(cx, &args, nt, false)?;
    let record = mk_rec(cx, &[d.value(), this]);
    let f = mk_cb(cx, on_question, "", 1, record.into());
    on_ev(cx, args.get(0), "on", "internalMessage", f)?;
    Ok(this)
}

fn on_question<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, record) = bound(cx, &args)?;
    let (msg, list) = (args.get(0), get_slot(cx, record, 1));
    let (key, own) = (get_prop(cx, msg, "key")?, get_prop(cx, list, "key")?);
    if !cx.is_strictly_equal(key, own) {
        return Ok(Local::undefined());
    }
    let cmd = get_prop(cx, msg, "cmd")?;
    let names = ["NODE_SOCKET_NOTIFY_CLOSE", "NODE_SOCKET_GET_COUNT"];
    let count = get_prop(cx, list, "connections")?;
    match match_ascii_table(cx, cmd, &names)? {
        Some(0) => {
            if count.as_number() == Some(0.0) {
                tell_empty(cx, list)?;
            } else {
                let f = mk_cb(cx, on_empty, "onempty", 1, d.value());
                on_ev(cx, list, "once", "empty", f)?;
            }
        }
        Some(_) => {
            let child = get_prop(cx, list, "child")?;
            let connected = get_prop(cx, child, "connected")?;
            if cx.to_boolean(connected) {
                let msg = message(cx, "NODE_SOCKET_COUNT", own)?;
                if let Some(msg) = msg.as_object() {
                    put_prop(cx, msg, "count", count)?;
                }
                call_method(cx, child, "_send", &[msg])?;
            }
        }
        None => {}
    }
    Ok(Local::undefined())
}

fn on_empty<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    tell_empty(cx, args.get(0))?;
    Ok(Local::undefined())
}

fn tell_empty<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<()> {
    let child = get_prop(cx, list, "child")?;
    let connected = get_prop(cx, child, "connected")?;
    if cx.to_boolean(connected) {
        let key = get_prop(cx, list, "key")?;
        let msg = message(cx, "NODE_SOCKET_ALL_CLOSED", key)?;
        let all = [msg, Local::undefined(), Local::boolean(true)];
        call_method(cx, child, "_send", &all)?;
    }
    Ok(())
}

/// `list.add({ socket })`.
pub(super) fn add<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    list: Local<'s>,
    socket: Local<'s>,
) -> JsResult<()> {
    let count = get_prop(cx, list, "connections")?;
    let count = cx.to_number(count)?;
    assign_prop(cx, list, "connections", Local::number(count + 1.0))?;
    let record = mk_rec(cx, &[d.value(), list]);
    let f = mk_cb(cx, one_less, "", 0, record.into());
    on_ev(cx, socket, "once", "close", f)
}

fn add_method<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let socket = get_prop(cx, args.get(0), "socket")?;
    add(cx, d, this, socket)?;
    Ok(Local::undefined())
}

fn one_less<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, record) = bound(cx, &args)?;
    let list = get_slot(cx, record, 1);
    let count = get_prop(cx, list, "connections")?;
    let count = cx.to_number(count)? - 1.0;
    assign_prop(cx, list, "connections", Local::number(count))?;
    if count == 0.0 {
        emit_ev(cx, d, list, "empty", &[list])?;
    }
    Ok(Local::undefined())
}

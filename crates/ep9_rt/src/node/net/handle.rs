// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js src/tcp_wrap.cc, src/pipe_wrap.cc and src/stream_base.cc (v24.22.1).

//! The objects of `socket._handle` and `server._handle`: the classes `TCP` and `Pipe` of node
//! (`src/tcp_wrap.cc`, `src/pipe_wrap.cc`, `src/stream_base.cc`, `src/handle_wrap.cc`), and the way of an event
//! of the reactor to them.
//!
//! ```text
//!  handle { reading, onconnection, [owner_symbol] }   what a program sees
//!         { #id, #onread, #writes, #connect, #shutdown, #close, #parser }
//!
//!  Connected ─► #connect.oncomplete(status, handle, req, readable, writable)
//!  Read, Eof ─► #onread            Accepted ─► handle.onconnection(status, client)
//!       └─► #parser of node:http, if it took the handle over (`consume`): the bytes are no Buffer then
//!  Written   ─► the first of #writes   Shut ─► #shutdown
//!  the close ─► each request that did not end, with ECANCELED; then #close
//! ```
//!
//! A request is a function of the module (it gets the status), or an object with `oncomplete`, as in node.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::Cell;
use std::io::{self, IoSlice};
use std::net::SocketAddr;
use std::rc::Rc;

use ep9_os::socket::{BindFlags, KeepAlive};
use ep9_platform::simd_codec;
use ep9_vm::{Args, Cx, HostFn, HostTable, JsArray, JsObject, JsResult, JsStr, Local};

use super::super::async_hooks::scope::{self, Held};
use super::super::buffer::{self, Enc, codec};
use super::super::child::channel;
use super::super::uv;
use super::{It, N, call, child_class, define, errno, read, read_at, rt, socket, text, write};
use crate::loop_::Rt;
use crate::net::Net;
use crate::net::room::Room;
use crate::net::sock::{HOLD, More, Setup, SockEvent, SockKind, Wrote};
use crate::state::Shared;

/// The number of a handle that is closed.
const CLOSED: i32 = -1;
/// The handle below a TLS connection has this number less its id.
const BELOW: i32 = -2;

// ---- the classes --------------------------------------------------------------------------------------------

fn wrap_table(t: &mut HostTable) {
    t.file("node:net");
    t.function_class("LibuvStreamWrap", 0, no_constructor);
    let rows: [(&'static str, HostFn); 19] = [
        ("getAsyncId", get_async_id),
        ("asyncReset", async_reset),
        ("close", close),
        ("hasRef", has_ref),
        ("ref", ref_),
        ("unref", unref),
        ("readStart", read_start),
        ("readStop", read_stop),
        ("shutdown", shutdown),
        ("useUserBuffer", use_user_buffer),
        ("writev", writev),
        ("writeBuffer", write_buffer),
        ("writeAsciiString", write_text::<0>),
        ("writeUtf8String", write_text::<1>),
        ("writeUcs2String", write_text::<2>),
        ("writeLatin1String", write_text::<3>),
        ("setBlocking", set_blocking),
        ("hasPendingRead", has_pending_read),
        ("open", open),
    ];
    for (name, f) in rows {
        t.method(name, 0, f);
    }
    t.getter("fd", get_fd);
    t.getter("isStreamBase", is_stream_base);
    t.getter("bytesRead", get_bytes_read);
    t.getter("bytesWritten", get_bytes_written);
    t.getter("writeQueueSize", get_queue_size);
    t.accessor("onread", get_onread, set_onread);
    t.accessor("_consumed", get_consumed, set_consumed);
}

fn tcp_table(t: &mut HostTable) {
    t.file("node:net");
    t.function_class("TCP", 0, new_tcp);
    let rows: [(&'static str, HostFn); 13] = [
        ("bind", bind),
        ("bind6", bind),
        ("listen", listen),
        ("connect", connect),
        ("connect6", connect),
        ("getsockname", getsockname),
        ("getpeername", getpeername),
        ("setNoDelay", set_no_delay),
        ("setKeepAlive", set_keep_alive),
        ("setTypeOfService", set_type_of_service),
        ("getTypeOfService", get_type_of_service),
        ("reset", reset),
        ("setSimultaneousAccepts", noop_zero),
    ];
    for (name, f) in rows {
        t.method(name, 0, f);
    }
    t.accessor("owner", get_owner, set_owner);
}

fn pipe_table(t: &mut HostTable) {
    t.file("node:net");
    t.function_class("Pipe", 0, new_pipe);
    t.method("bind", 0, bind_path);
    t.method("listen", 0, listen);
    t.method("connect", 0, connect_path);
    t.method("fchmod", 0, fchmod);
    if cfg!(windows) {
        t.method("setPendingInstances", 0, noop_zero);
    }
}

/// `TLSWrap` of `node:tls` (`src/crypto/crypto_tls.cc`), the part that is a handle: [`secure`]. It has the id of the
/// handle below it, so most methods are those of that one. The others are in `node/tls/wrap.rs`.
fn tls_table(t: &mut HostTable) {
    t.file("node:tls");
    t.function_class("TLSWrap", 0, no_constructor);
    let rows: [(&'static str, HostFn); 9] = [
        ("connect", below::<0>),
        ("connect6", below::<1>),
        ("bind", below::<2>),
        ("bind6", below::<3>),
        ("listen", below::<4>),
        ("getsockname", getsockname),
        ("getpeername", getpeername),
        ("setNoDelay", set_no_delay),
        ("setKeepAlive", set_keep_alive),
    ];
    for (name, f) in rows {
        t.method(name, 0, f);
    }
    t.getter("bytesRead", tls_count::<0>);
    t.getter("bytesWritten", tls_count::<1>);
    t.getter("writeQueueSize", tls_count::<2>);
}

/// The handle of a stream of the program below a TLS connection (`JSStream` of node).
fn stream_table(t: &mut HostTable) {
    t.file("node:tls");
    t.function_class("JSStream", 0, no_constructor);
    t.method("close", 1, close_stream);
}

/// `handle.close(callback)` of a `JSStream`: the stream goes too.
fn close_stream<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let socket = super::read_at(cx, n, this, It::Owner)?;
    close_handle(cx, n, this, args.get(0))?;
    crate::node::tls::destroy_stream(cx, socket)?;
    Ok(Local::undefined())
}

/// `handle.name(..)` of the handle below.
fn below<'s, const WHICH: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let names = ["connect", "connect6", "bind", "bind6", "listen"];
    let handle = read(cx, this, "_parent")?;
    let all: [Local<'s>; 4] = std::array::from_fn(|i| args.get(i));
    super::call_m(
        cx,
        handle,
        names.get(WHICH).copied().unwrap_or_default(),
        &all,
    )
}

fn tls_count<'s, const WHICH: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    number_of(cx, this, args, 0, |net, id| {
        let (read, written, waits) = net.sock_plain_counts(id);
        [read, written, waits as u64]
            .get(WHICH)
            .map_or(0.0, |n| *n as f64)
    })
}

/// Makes the classes, and the object that each new handle is a copy of.
pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, n: N<'s>) -> JsResult<()> {
    let wrap = child_class(cx, n, wrap_table, None)?;
    n.put(cx, It::StreamWrap, wrap)?;
    for (class, model, table) in [
        (It::Tcp, It::TcpModel, tcp_table as ep9_vm::HostTableFn),
        (It::Pipe, It::PipeModel, pipe_table),
    ] {
        let made = child_class(cx, n, table, Some(It::StreamWrap))?;
        n.put(cx, class, made)?;
        let Some(proto) = cx.get(made, "prototype")?.as_object() else {
            continue;
        };
        let none = Local::undefined();
        let fields = [
            (cx.key("reading"), Local::boolean(false)),
            (cx.key("onconnection"), Local::null()),
            (n.key(cx, It::Owner)?, none),
            (n.key(cx, It::PId)?, Local::int32(CLOSED)),
            (n.key(cx, It::POnread)?, none),
            (n.key(cx, It::PWrites)?, none),
            (n.key(cx, It::PConnect)?, none),
            (n.key(cx, It::PShut)?, none),
            (n.key(cx, It::PClose)?, none),
            (n.key(cx, It::PParser)?, none),
        ];
        let like = cx.new_template(proto, &fields);
        n.put(cx, model, like)?;
    }
    Ok(())
}

/// Makes the classes `TLSWrap` and `JSStream`, for the first TLS connection of a program.
pub(in crate::node) fn make_tls_classes<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let wrap = child_class(cx, n, tls_table, Some(It::StreamWrap))?;
    let stream = child_class(cx, n, stream_table, Some(It::StreamWrap))?;
    n.put(cx, It::TlsWrap, wrap)?;
    let none = Local::undefined();
    for (class, model) in [(wrap, It::TlsModel), (stream, It::StreamModel)] {
        let Some(proto) = cx.get(class, "prototype")?.as_object() else {
            continue;
        };
        let fields = [
            (cx.key("reading"), Local::boolean(false)),
            (n.key(cx, It::Owner)?, none),
            (n.key(cx, It::PId)?, Local::int32(CLOSED)),
            (n.key(cx, It::POnread)?, none),
            (n.key(cx, It::PWrites)?, none),
            (n.key(cx, It::PShut)?, none),
            (n.key(cx, It::PClose)?, none),
            (n.key(cx, It::PParser)?, none),
            (cx.key("_parent"), none),
            (cx.key("_parentWrap"), none),
            (cx.key("_secureContext"), none),
        ];
        let like = cx.new_template(proto, &fields);
        n.put(cx, model, like)?;
    }
    match cx.get(wrap, "prototype")?.as_object() {
        Some(proto) => Ok(proto),
        None => Err(cx.throw_type_error("ep9_rt: TLSWrap has no prototype")),
    }
}

/// An object of the class of `model` for the socket `id`.
fn new_wrap<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    model: It,
    id: u32,
    [reading, parent, wrap, context]: [Local<'s>; 4],
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let values = [
        reading,
        none,
        Local::int32(id as i32),
        none,
        none,
        none,
        none,
        none,
        parent,
        wrap,
        context,
    ];
    let made = match n.item(cx, model).as_object() {
        Some(like) => cx.new_object_from(like, &values),
        None => None,
    };
    match made {
        Some(made) => Ok(made.into()),
        None => Err(cx.throw_type_error("ep9_rt: the model of a handle is missing")),
    }
}

/// `tls_wrap.wrap(handle, ..)`: the `TLSWrap` above `handle`, with the same id. `None`: the handle is closed. What
/// comes for the socket goes to the new object from now on. `is_held`: the owner of `handle` has writes that wait.
pub(in crate::node) fn secure<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    [handle, wrap, context]: [Local<'s>; 3],
    connection: (ep9_tls::TlsEngine, Setup),
    is_held: bool,
) -> JsResult<Option<Local<'s>>> {
    let Some(id) = id_of(cx, n, handle)? else {
        return Ok(None);
    };
    let secured = rt(cx)?
        .lp
        .socks(|net| net.sock_secure(id, connection, is_held));
    if secured.is_err() {
        return Ok(None);
    }
    let reading = read(cx, handle, "reading")?;
    let made = new_wrap(cx, n, It::TlsModel, id, [reading, handle, wrap, context])?;
    let key = n.key(cx, It::PTls)?;
    cx.private_define(handle, key, made);
    // (a write of the handle below is no plain text of the connection: [`writer_of`])
    let key = n.key(cx, It::PId)?;
    cx.private_set(handle, key, Local::int32(BELOW - id as i32));
    write(cx, handle, "reading", Local::boolean(true))?;
    scope::let_go(cx, Held::Socket(id));
    scope::hold(cx, Held::Socket(id), "TLSWRAP", made)?;
    Ok(Some(made))
}

/// A handle for a stream of the program.
pub(in crate::node) fn of_stream<'s>(cx: &mut Cx<'s>, n: N<'s>) -> JsResult<Local<'s>> {
    // (its steps come in the POLL phase too: the runtime of the reactor has to be there)
    let id = match rt(cx)?.lp.socks_at(|net, _| Ok(net.sock_program())) {
        Ok(id) => id,
        Err(e) => return Err(cx.throw_error(ep9_vm::ErrorKind::Error, &e.to_string())),
    };
    let none = Local::undefined();
    let no = Local::boolean(false);
    let made = new_wrap(cx, n, It::StreamModel, id, [no, none, none, none])?;
    if let Some(handles) = n.item(cx, It::Handles).as_object() {
        cx.set_index(handles, u64::from(id), made, true)?;
    }
    scope::hold(cx, Held::Socket(id), "JSSTREAM", made)?;
    Ok(made)
}

/// The handle of the socket `id`; `name`: node's name of the async resource.
fn new_handle<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    (kind, name): (SockKind, &str),
    id: u32,
) -> JsResult<Local<'s>> {
    let model = match kind {
        SockKind::Tcp => It::TcpModel,
        SockKind::Pipe => It::PipeModel,
    };
    let none = Local::undefined();
    let values = [
        Local::boolean(false),
        Local::null(),
        none,
        Local::int32(id as i32),
        none,
        none,
        none,
        none,
        none,
        none,
    ];
    let made = match n.item(cx, model).as_object() {
        Some(like) => cx.new_object_from(like, &values),
        None => None,
    };
    let Some(handle) = made else {
        return Err(cx.throw_type_error("ep9_rt: the model of a handle is missing"));
    };
    if let Some(handles) = n.item(cx, It::Handles).as_object() {
        cx.set_index(handles, u64::from(id), handle, true)?;
    }
    scope::hold(cx, Held::Socket(id), name, handle)?;
    Ok(handle.into())
}

/// `new TCP(..)` or `new Pipe(..)`: a socket with no descriptor.
pub(super) fn fresh<'s>(cx: &mut Cx<'s>, n: N<'s>, kind: SockKind) -> JsResult<Local<'s>> {
    let id = rt(cx)?.lp.sock_new(kind);
    new_handle(cx, n, (kind, wrap_name(kind)), id)
}

/// The handle for a `connect()` of `node:tls`.
pub(in crate::node) fn new_client<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    is_pipe: bool,
) -> JsResult<Local<'s>> {
    fresh(
        cx,
        n,
        if is_pipe {
            SockKind::Pipe
        } else {
            SockKind::Tcp
        },
    )
}

/// Can an engine sit on the socket of `handle`? Not on a connection that is TLS already, or closed.
pub(in crate::node) fn takes_engine<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
) -> JsResult<bool> {
    if is_below(cx, n, handle)? {
        return Ok(false);
    }
    let id = id_of(cx, n, handle)?;
    let Some(id) = id else {
        return Ok(false);
    };
    Ok(rt(cx)?
        .lp
        .socks(|net| !net.sock_is_tls(id) && !net.sock_is_program(id)))
}

/// The object for the socket `id`, which has none yet.
pub(super) fn made<'s>(cx: &mut Cx<'s>, n: N<'s>, kind: SockKind, id: u32) -> JsResult<Local<'s>> {
    new_handle(cx, n, (kind, wrap_name(kind)), id)
}

/// The same for a server: only the name of its async resource is another one.
pub(super) fn fresh_server<'s>(cx: &mut Cx<'s>, n: N<'s>, kind: SockKind) -> JsResult<Local<'s>> {
    let id = rt(cx)?.lp.sock_new(kind);
    let name = match kind {
        SockKind::Tcp => "TCPSERVERWRAP",
        SockKind::Pipe => "PIPESERVERWRAP",
    };
    new_handle(cx, n, (kind, name), id)
}

/// Node's name of the async resource of a socket.
fn wrap_name(kind: SockKind) -> &'static str {
    match kind {
        SockKind::Tcp => "TCPWRAP",
        SockKind::Pipe => "PIPEWRAP",
    }
}

fn no_constructor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(cx.throw_type_error("Illegal constructor"))
}

fn new_tcp<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(cx.throw_type_error("Class constructor TCP cannot be invoked without 'new'"));
    }
    let n = N::of(cx, &args)?;
    fresh(cx, n, SockKind::Tcp)
}

fn new_pipe<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(cx.throw_type_error("Class constructor Pipe cannot be invoked without 'new'"));
    }
    let n = N::of(cx, &args)?;
    fresh(cx, n, SockKind::Pipe)
}

// ---- the number of a handle ---------------------------------------------------------------------------------

/// The id of the socket of `handle`: `None` for another object and for a handle that is closed.
#[inline]
pub(in crate::node) fn id_of<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
) -> JsResult<Option<u32>> {
    let key = n.key(cx, It::PId)?;
    let id = cx.private_get(handle, key).and_then(|v| v.as_int32());
    Ok(id.and_then(number))
}

/// The id in the number of a handle.
#[inline]
fn number(n: i32) -> Option<u32> {
    match u32::try_from(n) {
        Ok(id) => Some(id),
        Err(_) => u32::try_from(BELOW - n).ok(),
    }
}

/// Is `handle` the one below a TLS connection? Its writes go out as they are.
pub(super) fn is_below<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>) -> JsResult<bool> {
    let key = n.key(cx, It::PId)?;
    let id = cx.private_get(handle, key).and_then(|v| v.as_int32());
    Ok(id.is_some_and(|id| id <= BELOW))
}

/// The `TLSWrap` above `handle`, or `handle`.
fn above<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>) -> JsResult<Local<'s>> {
    let key = n.key(cx, It::PTls)?;
    let tls = cx.private_get(handle, key);
    Ok(tls.filter(|t| t.is_object()).unwrap_or(handle))
}

/// The record and the id of a method's receiver. EBADF: it is closed.
fn this_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(N<'s>, Option<u32>)> {
    let n = N::of(cx, args)?;
    let key = n.key(cx, It::PId)?;
    match cx.private_get(this, key).and_then(|v| v.as_int32()) {
        Some(id) => Ok((n, number(id))),
        None => Err(cx.throw_type_error("Illegal invocation")),
    }
}

/// The status of a call: 0, or node's `errno`.
fn status(r: io::Result<()>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => uv::of(&e).1,
    }
}

fn answer<'s>(r: io::Result<()>) -> JsResult<Local<'s>> {
    Ok(Local::int32(status(r)))
}

fn bad<'s>() -> JsResult<Local<'s>> {
    answer(Err(crate::net::sock::no_socket()))
}

// ---- HandleWrap -----------------------------------------------------------------------------------------------

fn get_async_id<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    Ok(Local::int32(async_id(cx, n, this)?))
}

/// `handle.asyncReset(resource)`: a new user of an open socket (the next request of an agent of `node:http`). Its
/// events belong to the context of now. A connect or a write that waits keeps its own, as in node.
fn async_reset<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, id) = this_of(cx, this, &args)?;
    if let Some(id) = id {
        let kind = kind_of(cx, n, this)?;
        scope::let_go(cx, Held::Socket(id));
        scope::hold(cx, Held::Socket(id), wrap_name(kind), args.get(0))?;
    }
    Ok(Local::undefined())
}

fn kind_of<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>) -> JsResult<SockKind> {
    Ok(match super::is_a(cx, n, handle, It::Pipe)? {
        true => SockKind::Pipe,
        false => SockKind::Tcp,
    })
}

/// A number for the handle. It is not that of `node:async_hooks`.
pub(super) fn async_id<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>) -> JsResult<i32> {
    Ok(id_of(cx, n, handle)?.map_or(-1, |id| id as i32 + 2))
}

fn close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    close_handle(cx, n, this, args.get(0))?;
    Ok(Local::undefined())
}

/// Closes `handle`. `callback` (if it is a function) runs in the next CLOSE phase.
pub(super) fn close_handle<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    callback: Local<'s>,
) -> JsResult<()> {
    let Some(id) = id_of(cx, n, handle)? else {
        return Ok(());
    };
    if callback.is_callable() {
        let key = n.key(cx, It::PClose)?;
        cx.private_set(handle, key, callback);
    }
    let key = n.key(cx, It::PId)?;
    if is_below(cx, n, handle)? {
        let tls = above(cx, n, handle)?;
        cx.private_set(tls, key, Local::int32(CLOSED));
    }
    cx.private_set(handle, key, Local::int32(CLOSED));
    rt(cx)?.lp.sock_close(id);
    Ok(())
}

fn set_ref<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>, on: bool) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    if let Some(id) = id {
        rt(cx)?.lp.socks(|net| net.sock_set_ref(id, on));
    }
    Ok(Local::undefined())
}

fn ref_<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_ref(cx, this, args, true)
}

fn unref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_ref(cx, this, args, false)
}

fn has_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let has = match id {
        Some(id) => rt(cx)?.lp.socks(|net| net.sock_has_ref(id)),
        None => false,
    };
    Ok(Local::boolean(has))
}

fn noop_zero<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::int32(0))
}

// ---- the stream -----------------------------------------------------------------------------------------------

fn is_stream_base<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(true))
}

/// (node gives undefined for another receiver: `Object.getPrototypeOf(handle).fd`)
fn number_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    closed: i32,
    f: impl FnOnce(&mut Net, u32) -> f64,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    Ok(match id_of(cx, n, this)? {
        Some(id) => Local::number(rt(cx)?.lp.socks(|net| f(net, id))),
        None => Local::int32(closed),
    })
}

/// `handle.hasPendingRead()`: would a read give something now (bytes, the end, an error) that no event told yet?
/// The agent of `node:http` asks before it gives a socket that waited to the next request.
fn has_pending_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let has = match id_of(cx, n, this)? {
        Some(id) => rt(cx)?.lp.socks(|net| net.sock_has_pending(id)),
        None => false,
    };
    Ok(Local::boolean(has))
}

fn get_fd<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    number_of(cx, this, args, errno("EINVAL"), |net, id| {
        f64::from(net.sock_fd(id))
    })
}

fn get_bytes_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    number_of(cx, this, args, 0, |net, id| net.sock_counts(id).0 as f64)
}

fn get_bytes_written<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    number_of(cx, this, args, 0, |net, id| net.sock_counts(id).1 as f64)
}

fn get_queue_size<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    number_of(cx, this, args, 0, |net, id| net.sock_counts(id).2 as f64)
}

fn get_onread<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let key = n.key(cx, It::POnread)?;
    Ok(cx.private_get(this, key).unwrap_or(Local::undefined()))
}

fn set_onread<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let key = n.key(cx, It::POnread)?;
    cx.private_set(this, key, args.get(0));
    Ok(Local::undefined())
}

/// `handle._consumed`: did a parser of `node:http` ever have it? (In node this is a field that http writes.)
fn get_consumed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let key = n.key(cx, It::PParser)?;
    let had = cx.private_get(this, key).unwrap_or(Local::undefined());
    Ok(match had.is_undefined() {
        true => had,
        false => Local::boolean(true),
    })
}

fn set_consumed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let key = n.key(cx, It::PParser)?;
    let had = cx.private_get(this, key).unwrap_or(Local::undefined());
    let on = cx.to_boolean(args.get(0));
    if on == had.is_undefined() {
        let v = if on {
            Local::null()
        } else {
            Local::undefined()
        };
        cx.private_set(this, key, v);
    }
    Ok(Local::undefined())
}

/// The bytes of `handle` go to `parser`, a parser of `node:http`. False: it is no open handle of this module, or
/// a parser had it before.
pub(in crate::node) fn consume<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
    parser: Local<'s>,
) -> JsResult<bool> {
    let Some(n) = N::loaded(cx, k)? else {
        return Ok(false);
    };
    if id_of(cx, n, handle)?.is_none() {
        return Ok(false);
    }
    let key = n.key(cx, It::PParser)?;
    let is_free = cx
        .private_get(handle, key)
        .is_some_and(|v| v.is_undefined());
    if is_free {
        cx.private_set(handle, key, parser);
    }
    Ok(is_free)
}

/// The bytes of `handle` go to its socket again.
pub(in crate::node) fn release<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
) -> JsResult<()> {
    if let Some(n) = N::loaded(cx, k)? {
        let key = n.key(cx, It::PParser)?;
        cx.private_set(handle, key, Local::null());
    }
    Ok(())
}

fn get_owner<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    super::read_at(cx, n, this, It::Owner)
}

fn set_owner<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    super::write_at(cx, n, this, It::Owner, args.get(0))?;
    Ok(Local::undefined())
}

fn read_start<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, _) = this_of(cx, this, &args)?;
    Ok(Local::int32(start_reads(cx, n, this)?))
}

/// `handle.readStart()`: the status.
pub(super) fn start_reads<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>) -> JsResult<i32> {
    let Some(id) = id_of(cx, n, handle)? else {
        return Ok(errno("EBADF"));
    };
    let direct = socket::has_user_buffer(cx, n, handle)?;
    let started = rt(cx)?.lp.sock_read_start(id, direct);
    if rt(cx)?.lp.socks(|net| net.sock_is_program(id)) {
        crate::node::tls::flow(cx, handle, true)?;
    }
    Ok(match started {
        Ok(()) => 0,
        Err(e) => uv::of(&e).1,
    })
}

fn read_stop<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, _) = this_of(cx, this, &args)?;
    Ok(Local::int32(stop_reads(cx, n, this)?))
}

/// `handle.readStop()`.
pub(super) fn stop_reads<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>) -> JsResult<i32> {
    // (the reads below a TLS connection are those of the connection)
    if let Some(id) = id_of(cx, n, handle)?
        && !is_below(cx, n, handle)?
    {
        let is_program = rt(cx)?.lp.socks(|net| {
            net.sock_read_stop(id);
            net.sock_is_program(id)
        });
        if is_program {
            crate::node::tls::flow(cx, handle, false)?;
        }
    }
    Ok(0)
}

/// (the owner of the handle has the buffer: `socket::has_user_buffer`)
fn use_user_buffer<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    this_of(cx, this, &args)?;
    Ok(Local::int32(0))
}

fn set_blocking<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    this_of(cx, this, &args)?;
    Ok(Local::int32(0))
}

fn shutdown<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, _) = this_of(cx, this, &args)?;
    Ok(Local::int32(end_writes(cx, n, this, args.get(0))?))
}

/// `handle.shutdown(req)`: the status.
pub(super) fn end_writes<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    req: Local<'s>,
) -> JsResult<i32> {
    let Some(id) = id_of(cx, n, handle)? else {
        return Ok(errno("EBADF"));
    };
    let r = rt(cx)?.lp.socks(|net| net.sock_shutdown(id));
    if r.is_ok() {
        let req = bound(cx, "SHUTDOWNWRAP", req)?;
        let key = n.key(cx, It::PShut)?;
        cx.private_set(handle, key, req);
    }
    Ok(status(r))
}

/// `req` with the async context of now, if it is the callback of a write or of an end that must wait: it is not that
/// of the socket, which can have had another user since. The request object of a program stays as it is, and its
/// callback runs in the context of the socket.
fn bound<'s>(cx: &mut Cx<'s>, kind: &str, req: Local<'s>) -> JsResult<Local<'s>> {
    // (`write_done` looks for `noop`)
    match req.is_callable() && !cx.runs_host(req, socket::noop) {
        true => scope::bind_once(cx, kind, req),
        false => Ok(req),
    }
}

/// What a write of the JS side did.
pub(super) enum Written {
    /// It is over: its status.
    Now(i32),
    /// The request that the caller gave waits for the rest.
    Later,
}

/// The end of a write of `bytes` bytes: `req` waits if the system did not take all.
fn after<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    req: Local<'s>,
    (bytes, wrote): (u64, Wrote),
) -> JsResult<(u64, Written)> {
    let w = match wrote {
        Wrote::All => Written::Now(0),
        Wrote::Failed(e) => Written::Now(uv::of(&e).1),
        Wrote::Waits => {
            let req = bound(cx, "WRITEWRAP", req)?;
            wait_write(cx, n, handle, req)?;
            Written::Later
        }
    };
    Ok((bytes, w))
}

/// The answer of a write to a handle that is closed.
fn closed_write() -> (u64, Written) {
    // (node, by system)
    let code = if cfg!(windows) { "EPIPE" } else { "EBADF" };
    (0, Written::Now(errno(code)))
}

/// Is `handle` one of this module that nobody changed? A program can put a function of its own on it.
pub(super) fn is_plain<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>) -> bool {
    [It::TcpModel, It::PipeModel, It::TlsModel]
        .into_iter()
        .any(|model| {
            n.item(cx, model)
                .as_object()
                .is_some_and(|like| cx.field_of(handle, like, 0).is_some())
        })
}

/// Puts `entry` behind the writes of `handle` that wait: one request, or a list of entries. An entry is a request, or
/// a record `[request, buffer, from, length, buffer, ..]` with the buffers that the write still needs ([`Parts`]).
pub(super) fn wait_write<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    entry: Local<'s>,
) -> JsResult<()> {
    let key = n.key(cx, It::PWrites)?;
    let old = cx.private_get(handle, key).unwrap_or(Local::undefined());
    let new = if let Some(list) = old.as_array() {
        let at = cx.array_length(list).unwrap_or(0);
        cx.create_data_property_index_or_throw(list, at, entry)?;
        old
    } else if !old.is_undefined() {
        cx.create_array_from_list(&[old, entry])?.into()
    } else if entry.as_array().is_some() {
        cx.create_array_from_list(&[entry])?.into()
    } else {
        entry
    };
    cx.private_set(handle, key, new);
    Ok(())
}

/// The request of the oldest write that waits; it waits no more.
fn next_write<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>) -> JsResult<Option<Local<'s>>> {
    let key = n.key(cx, It::PWrites)?;
    let first = cx.private_get(handle, key).unwrap_or(Local::undefined());
    if first.is_undefined() {
        return Ok(None);
    }
    let Some(list) = first.as_array() else {
        cx.private_set(handle, key, Local::undefined());
        return Ok(Some(first));
    };
    let count = cx.array_length(list).unwrap_or(0);
    let first = cx.dense_element(list, 0).unwrap_or(Local::undefined());
    let mut rest = Local::undefined();
    if count > 1 {
        for i in 1..count {
            let v = cx.dense_element(list, i).unwrap_or(Local::undefined());
            cx.set_dense_item(list, i - 1, v);
        }
        cx.put(list, "length", Local::number((count - 1) as f64))?;
        rest = list.into();
    }
    cx.private_set(handle, key, rest);
    Ok(Some(match first.as_array() {
        Some(record) => cx.dense_element(record, 0).unwrap_or(Local::undefined()),
        None => first,
    }))
}

/// The system takes more bytes of the oldest write: they are in the buffer number `view` of its entry.
fn send_held<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    (handle, id): (Local<'s>, u32),
    view: u32,
) -> JsResult<()> {
    let key = n.key(cx, It::PWrites)?;
    let entry = cx
        .private_get(handle, key)
        .and_then(|v| v.as_array())
        .and_then(|list| cx.dense_element(list, 0))
        .and_then(|v| v.as_array());
    let rt = rt(cx)?;
    match entry {
        Some(entry) => {
            let (buffer, from, len) = part_of(cx, entry, view);
            cx.fill_buffer_bytes(buffer, from, len, |bytes| {
                rt.lp.socks(|net| net.sock_send_held(id, bytes));
            })
        }
        // (not possible: the entry is there until the write is over. This ends the write with an error)
        None => {
            rt.lp.socks(|net| net.sock_send_held(id, &[]));
            Ok(())
        }
    }
}

/// The buffer number `view` of an entry ([`wait_write`]), and the place of the bytes in it.
fn part_of<'s>(cx: &Cx<'s>, entry: Local<'s, JsArray>, view: u32) -> (Local<'s>, u64, u64) {
    let at = 1 + 3 * u64::from(view);
    let [buffer, from, len] =
        [at, at + 1, at + 2].map(|i| cx.dense_element(entry, i).unwrap_or(Local::undefined()));
    let number = |v: Local<'s>| v.as_number().unwrap_or(0.0) as u64;
    (buffer, number(from), number(len))
}

/// While it lives, the writes of the socket `id` go out as they are: they come from the handle below a TLS connection.
struct RawCall {
    rt: Rc<Shared>,
    id: u32,
}

impl Drop for RawCall {
    fn drop(&mut self) {
        self.rt.lp.socks(|net| net.sock_raw(self.id, false));
    }
}

/// [`id_of`] for a write.
#[inline]
fn writer_of<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
) -> JsResult<Option<(u32, Option<RawCall>)>> {
    let key = n.key(cx, It::PId)?;
    let id = cx.private_get(handle, key).and_then(|v| v.as_int32());
    Ok(match id {
        Some(id @ 0..) => Some((id as u32, None)),
        Some(id) => match number(id) {
            Some(id) => {
                let rt = rt(cx)?;
                rt.lp.socks(|net| net.sock_raw(id, true));
                Some((id, Some(RawCall { rt, id })))
            }
            None => None,
        },
        None => None,
    })
}

/// The bytes of the Buffer `v` go to the socket of `handle`.
pub(super) fn write_view<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    v: Local<'s>,
    req: Local<'s>,
) -> JsResult<(u64, Written)> {
    let Some((id, _raw)) = writer_of(cx, n, handle)? else {
        return Ok(closed_write());
    };
    let Some((buffer, from, len)) = crate::web::buffer_source(cx, v)? else {
        return Err(cx.throw_type_error("Second argument must be a buffer"));
    };
    if len >= HOLD as u64 {
        let mut parts = Parts::default();
        parts.push_view(cx, (buffer, from, len))?;
        return parts.write(cx, n, handle, req);
    }
    let rt = rt(cx)?;
    let wrote = if cx.is_shared_array_buffer(buffer) {
        // (another thread may write these bytes)
        let mut bytes = Vec::new();
        cx.read_buffer_bytes(buffer, from, len, &mut bytes)?;
        rt.lp
            .sock_write_with(id, |net, at| net.sock_send(id, bytes.into(), More::No, at))
    } else {
        // (the system takes them from their place)
        cx.fill_buffer_bytes(buffer, from, len, |bytes| {
            rt.lp.sock_write_with(id, |net, at| {
                net.sock_send_part(id, bytes, (None, More::No), at)
            })
        })?
    };
    after(cx, n, handle, req, (len, wrote))
}

/// The text `s` goes to the socket of `handle` in the encoding `enc`.
pub(super) fn write_string<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    (s, enc): (Local<'s, ep9_vm::JsString>, Enc),
    req: Local<'s>,
) -> JsResult<(u64, Written)> {
    let Some((id, _raw)) = writer_of(cx, n, handle)? else {
        return Ok(closed_write());
    };
    let flat = cx.flatten(s)?;
    let rt = rt(cx)?;
    let wrote = match cx.string_units(flat) {
        // (these bytes are the text itself)
        JsStr::Latin1(units)
            if matches!(enc, Enc::Latin1 | Enc::Ascii)
                || matches!(enc, Enc::Utf8) && simd_codec::is_ascii(units) =>
        {
            (
                units.len() as u64,
                rt.lp.sock_write(id, &[IoSlice::new(units)]),
            )
        }
        units => {
            let mut bytes = rt.lp.socks(|net| net.spare_bytes(most(units)));
            encode_to(units, enc, bytes.end());
            let count = bytes.len() as u64;
            let send = |net: &mut Net, at: Option<&Rt>| net.sock_send(id, bytes, More::No, at);
            (count, rt.lp.sock_write_with(id, send))
        }
    };
    after(cx, n, handle, req, wrote)
}

/// `units` have at most so many bytes in an encoding.
fn most(units: JsStr<'_>) -> usize {
    match units {
        JsStr::Latin1(u) => u.len() * 2,
        JsStr::Utf16(u) => u.len() * 3,
    }
}

/// The bytes of `units` in the encoding `enc`, at the end of `out`.
fn encode_to(units: JsStr<'_>, enc: Enc, out: &mut Vec<u8>) {
    match (units, enc) {
        (JsStr::Latin1(u), Enc::Latin1 | Enc::Ascii) => out.extend_from_slice(u),
        (JsStr::Latin1(u), Enc::Utf8) if simd_codec::is_ascii(u) => out.extend_from_slice(u),
        (JsStr::Latin1(u), Enc::Utf8) => simd_codec::latin1_to_utf8_vec(u, out),
        (units, enc) => {
            let room = codec::byte_len(units, enc);
            out.extend_from_slice(&codec::encode(units, enc, room));
        }
    }
}

/// A part of a write from this size on goes to the system from its place.
const LARGE: u64 = 1 << 14;
/// A part behind another one goes to the system from its place from this size on: the copy of a smaller one takes less
/// time than one more call.
const LARGE_BEHIND: u64 = 1 << 16;
/// A run takes no such part from this size on.
const LONG_RUN: usize = 1 << 18;
/// So many small parts are one call of the system, and the next ones wait for the next turn, as in libuv
/// ([`More::NextTurn`]).
const PARTS: u32 = 1024;

/// The parts of one write. Small ones are copied into one run of bytes. Large ones go to the system from their
/// place, and stay there while they wait: this module has a buffer of its own on the same bytes then
/// (`Cx::second_array_buffer`), because the program may give its buffer away before the write is over.
#[derive(Default)]
pub(super) struct Parts<'s> {
    runs: Vec<Run>,
    /// The run of bytes that the next small part goes to, and its parts.
    bytes: Room,
    small: u32,
    /// `[request, buffer, from, length, ..]` ([`wait_write`]): the large ones.
    views: Option<Local<'s, JsArray>>,
    count: u32,
}

enum Run {
    /// `true`: it is full.
    Bytes(Room, bool),
    View(u32),
}

impl<'s> Parts<'s> {
    fn end_run(&mut self) {
        if !self.bytes.is_empty() {
            let bytes = std::mem::take(&mut self.bytes);
            self.runs.push(Run::Bytes(bytes, self.small >= PARTS));
        }
        self.small = 0;
    }

    fn end_small(&mut self) {
        self.small += 1;
        if self.small >= PARTS {
            self.end_run();
        }
    }

    fn push_view(
        &mut self,
        cx: &mut Cx<'s>,
        (buffer, from, len): (Local<'s, JsObject>, u64, u64),
    ) -> JsResult<()> {
        let mut own = None;
        let is_first = self.runs.is_empty() && self.bytes.is_empty();
        let joins = !is_first && len < LARGE_BEHIND && self.bytes.len() < LONG_RUN;
        if len >= LARGE && !joins {
            let proto = cx.intrinsic(ep9_vm::IntrinsicId::ArrayBufferPrototype);
            own = cx.second_array_buffer(buffer, proto);
        }
        let Some(own) = own else {
            cx.read_buffer_bytes(buffer, from, len, self.bytes.end())?;
            self.end_small();
            return Ok(());
        };
        let views = match self.views {
            Some(views) => views,
            None => *self.views.insert(cx.new_record(&[Local::undefined()])),
        };
        let at = 1 + 3 * u64::from(self.count);
        let [from, len] = [from, len].map(|n| Local::number(n as f64));
        for (i, v) in (at..).zip([own.into(), from, len]) {
            cx.create_data_property_index_or_throw(views, i, v)?;
        }
        self.end_run();
        self.runs.push(Run::View(self.count));
        self.count += 1;
        Ok(())
    }

    /// The bytes of a chunk: a Buffer, or a text with its encoding.
    pub(super) fn push(
        &mut self,
        cx: &mut Cx<'s>,
        chunk: Local<'s>,
        encoding: Local<'s>,
    ) -> JsResult<()> {
        if let Some(s) = chunk.as_string() {
            let enc = buffer::name_enc(cx, encoding)?.unwrap_or(Enc::Utf8);
            let flat = cx.flatten(s)?;
            let rt = rt(cx)?;
            let units = cx.string_units(flat);
            if self.bytes.is_empty() {
                self.bytes = rt.lp.socks(|net| net.spare_bytes(most(units)));
            }
            encode_to(units, enc, self.bytes.end());
            self.end_small();
            return Ok(());
        }
        match crate::web::buffer_source(cx, chunk)? {
            Some(view) => self.push_view(cx, view),
            None => Err(cx.throw_type_error("a chunk must be a string or a Buffer")),
        }
    }

    /// Sends them all.
    pub(super) fn write(
        mut self,
        cx: &mut Cx<'s>,
        n: N<'s>,
        handle: Local<'s>,
        req: Local<'s>,
    ) -> JsResult<(u64, Written)> {
        let Some((id, _raw)) = writer_of(cx, n, handle)? else {
            return Ok(closed_write());
        };
        let rt = rt(cx)?;
        self.end_run();
        if self.runs.is_empty() {
            self.runs.push(Run::Bytes(Room::default(), false));
        }
        let (mut total, mut waits) = (0, false);
        let last = self.runs.len().saturating_sub(1);
        for (i, run) in self.runs.into_iter().enumerate() {
            let more = match &run {
                _ if i == last => More::No,
                Run::Bytes(_, true) => More::NextTurn,
                _ => More::Yes,
            };
            let wrote = match (run, self.views) {
                (Run::View(view), Some(views)) => {
                    let (buffer, from, len) = part_of(cx, views, view);
                    total += len;
                    cx.fill_buffer_bytes(buffer, from, len, |bytes| {
                        rt.lp.sock_write_with(id, |net, at| {
                            net.sock_send_part(id, bytes, (Some(view), more), at)
                        })
                    })?
                }
                (Run::Bytes(bytes, _), _) => {
                    total += bytes.len() as u64;
                    rt.lp
                        .sock_write_with(id, |net, at| net.sock_send(id, bytes, more, at))
                }
                // (a view has its record)
                (Run::View(_), None) => Wrote::All,
            };
            match wrote {
                Wrote::All => {}
                Wrote::Waits => waits = true,
                failed @ Wrote::Failed(_) => return after(cx, n, handle, req, (total, failed)),
            }
        }
        if !waits {
            return Ok((total, Written::Now(0)));
        }
        let req = bound(cx, "WRITEWRAP", req)?;
        let entry = match self.views {
            Some(views) => {
                cx.set_dense_item(views, 0, req);
                views.into()
            }
            None => req,
        };
        wait_write(cx, n, handle, entry)?;
        Ok((total, Written::Later))
    }
}

/// The request of a write method: the first argument, or a new object (node 24: `null` asks for one only if
/// the write waits).
fn request<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    if v.is_object() {
        return Ok(v);
    }
    let req = cx.new_object();
    define(cx, req, "writeStatus", Local::null())?;
    Ok(req.into())
}

/// What a write method gives: 0 or an error if the write is over, else the request.
fn written<'s>(given: Local<'s>, req: Local<'s>, w: Written) -> Local<'s> {
    match w {
        Written::Now(status) => Local::int32(status),
        Written::Later if given.is_object() => Local::int32(0),
        Written::Later => req,
    }
}

fn write_buffer<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, _) = this_of(cx, this, &args)?;
    let req = request(cx, args.get(0))?;
    let (_, w) = write_view(cx, n, this, args.get(1), req)?;
    Ok(written(args.get(0), req, w))
}

fn write_text<'s, const ENC: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, _) = this_of(cx, this, &args)?;
    let enc = match ENC {
        0 => Enc::Ascii,
        1 => Enc::Utf8,
        2 => Enc::Utf16le,
        _ => Enc::Latin1,
    };
    let Some(s) = args.get(1).as_string() else {
        return Err(cx.throw_type_error("Second argument must be a string"));
    };
    let req = request(cx, args.get(0))?;
    let (_, w) = write_string(cx, n, this, (s, enc), req)?;
    Ok(written(args.get(0), req, w))
}

/// `(req, chunks, allBuffers)`: a list of Buffers, or of chunks and encodings in turn.
fn writev<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, _) = this_of(cx, this, &args)?;
    let Some(chunks) = args.get(1).as_array() else {
        return Err(cx.throw_type_error("Second argument must be an array"));
    };
    let all_buffers = cx.to_boolean(args.get(2));
    let count = cx.get(chunks, "length")?.as_number().unwrap_or(0.0) as u64;
    let mut parts = Parts::default();
    let mut i = 0;
    while i < count {
        let chunk = cx.get_index(chunks, i)?;
        let encoding = if all_buffers {
            Local::undefined()
        } else {
            i += 1;
            cx.get_index(chunks, i)?
        };
        parts.push(cx, chunk, encoding)?;
        i += 1;
    }
    let req = request(cx, args.get(0))?;
    let (_, w) = parts.write(cx, n, this, req)?;
    Ok(written(args.get(0), req, w))
}

// ---- TCPWrap, PipeWrap ------------------------------------------------------------------------------------------

fn open<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let fd = cx.to_int32(args.get(0))?;
    let Some(id) = id else {
        return bad();
    };
    let rt = rt(cx)?;
    // (a number that `node:fs` knows too: one of the two has the descriptor, else both would close it)
    #[cfg(unix)]
    let had = rt.files.give_up(fd);
    #[cfg(not(unix))]
    let had = None;
    answer(rt.lp.socks(|net| net.sock_open(id, fd, had)))
}

/// The address of a call `(.., host, port)`: EINVAL for a text that is no address.
fn address_of<'s>(
    cx: &mut Cx<'s>,
    host: Local<'s>,
    port: Local<'s>,
) -> JsResult<io::Result<SocketAddr>> {
    let host = cx.to_rust_string(host)?;
    let port = cx.to_int32(port)? as u16;
    Ok(super::address::parse_ip(&host).map_or_else(
        || Err(crate::net::sock::invalid()),
        |(ip, scope)| Ok(super::address::with_port(ip, scope, port)),
    ))
}

/// `(host, port, flags)`.
fn bind<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let addr = address_of(cx, args.get(0), args.get(1))?;
    let flags = cx.to_int32(args.get(2))?;
    let Some(id) = id else {
        return bad();
    };
    let flags = BindFlags {
        v6_only: flags & V6_ONLY != 0,
        reuse_port: flags & REUSE_PORT != 0,
    };
    answer(match addr {
        Ok(addr) => rt(cx)?.lp.socks(|net| net.sock_bind(id, &addr, flags)),
        Err(e) => Err(e),
    })
}

/// The error that the bind of `handle` kept for its listen: 0 for none.
pub(super) fn take_late_error<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>) -> JsResult<i32> {
    let Some(id) = id_of(cx, n, handle)? else {
        return Ok(errno("EBADF"));
    };
    let late = rt(cx)?.lp.socks(|net| net.sock_late_error(id));
    Ok(late.map_or(0, |e| uv::of(&e).1))
}

/// `UV_TCP_IPV6ONLY` and `UV_TCP_REUSEPORT`.
pub(super) const V6_ONLY: i32 = 1;
pub(super) const REUSE_PORT: i32 = 2;

/// The bytes of a path: UTF-8, with lone surrogates as U+FFFD.
fn path_bytes<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<u8>> {
    let s = cx.to_string(v)?;
    buffer::utf8_bytes(cx, s)
}

fn bind_path<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let name = path_bytes(cx, args.get(0))?;
    let Some(id) = id else {
        return bad();
    };
    answer(rt(cx)?.lp.socks(|net| net.sock_bind_path(id, &name)))
}

fn listen<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let backlog = cx.to_int32(args.get(0))?;
    let Some(id) = id else {
        return bad();
    };
    answer(
        rt(cx)?
            .lp
            .socks_at(|net, rt| net.sock_listen(id, backlog, rt)),
    )
}

/// Keeps `req` until the connect of `handle` is over, and the async context of now for it.
fn wait_connect<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    (handle, id): (Local<'s>, u32),
    req: Local<'s>,
    r: io::Result<()>,
) -> JsResult<Local<'s>> {
    if r.is_ok() {
        let name = match kind_of(cx, n, handle)? {
            SockKind::Tcp => "TCPCONNECTWRAP",
            SockKind::Pipe => "PIPECONNECTWRAP",
        };
        scope::hold(cx, Held::Connect(id), name, req)?;
        let key = n.key(cx, It::PConnect)?;
        cx.private_set(handle, key, req);
    }
    answer(r)
}

/// `(req, host, port)`.
fn connect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, id) = this_of(cx, this, &args)?;
    let addr = address_of(cx, args.get(1), args.get(2))?;
    let Some(id) = id else {
        return bad();
    };
    let r = match addr {
        Ok(addr) => rt(cx)?
            .lp
            .socks_at(|net, rt| net.sock_connect(id, &addr, rt)),
        Err(e) => Err(e),
    };
    wait_connect(cx, n, (this, id), args.get(0), r)
}

/// `(req, path)`.
fn connect_path<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, id) = this_of(cx, this, &args)?;
    let name = path_bytes(cx, args.get(1))?;
    let Some(id) = id else {
        return bad();
    };
    let r = rt(cx)?
        .lp
        .socks_at(|net, rt| net.sock_connect_path(id, &name, rt));
    wait_connect(cx, n, (this, id), args.get(0), r)
}

/// Writes `address`, `family` and `port` to `out`: `AddressToJS` of node.
fn put_address<'s>(cx: &mut Cx<'s>, out: Local<'s>, addr: &SocketAddr) -> JsResult<()> {
    let ip = text(cx, &super::address::text_of(addr))?;
    let family = cx.key(if addr.is_ipv6() { "IPv6" } else { "IPv4" }).value();
    write(cx, out, "address", ip)?;
    write(cx, out, "family", family)?;
    write(cx, out, "port", Local::int32(i32::from(addr.port())))
}

fn name_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    f: impl FnOnce(&mut crate::net::Net, u32) -> io::Result<SocketAddr>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let Some(id) = id else {
        return bad();
    };
    match rt(cx)?.lp.socks(|net| f(net, id)) {
        Ok(addr) => {
            put_address(cx, args.get(0), &addr)?;
            Ok(Local::int32(0))
        }
        Err(e) => answer(Err(e)),
    }
}

fn getsockname<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    name_of(cx, this, args, |net, id| net.sock_local(id))
}

fn getpeername<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    name_of(cx, this, args, |net, id| net.sock_peer(id))
}

fn set_no_delay<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let on = cx.to_boolean(args.get(0));
    let Some(id) = id else {
        return bad();
    };
    answer(rt(cx)?.lp.socks(|net| net.sock_no_delay(id, on)))
}

/// `(enable, delay, interval, count)`, in seconds.
fn set_keep_alive<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let mut numbers = [0u32; 3];
    for (i, to) in numbers.iter_mut().enumerate() {
        *to = cx.to_uint32(args.get(i + 1))?;
    }
    let [delay, interval, count] = numbers;
    let on = cx.to_boolean(args.get(0));
    let Some(id) = id else {
        return bad();
    };
    let how = on.then_some(KeepAlive {
        delay,
        interval,
        count,
    });
    answer(rt(cx)?.lp.socks(|net| net.sock_keep_alive(id, how)))
}

fn set_type_of_service<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let v = cx.to_int32(args.get(0))?;
    let Some(id) = id else {
        return bad();
    };
    answer(rt(cx)?.lp.socks(|net| net.sock_set_service(id, v)))
}

fn get_type_of_service<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let Some(id) = id else {
        return bad();
    };
    match rt(cx)?.lp.socks(|net| net.sock_service(id)) {
        Ok(v) => Ok(Local::int32(v)),
        Err(e) => answer(Err(e)),
    }
}

/// `(callback)`: the peer reads an error; then as `close`.
fn reset<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, id) = this_of(cx, this, &args)?;
    let Some(id) = id else {
        return Ok(Local::int32(0));
    };
    let r = rt(cx)?.lp.socks(|net| net.sock_reset(id));
    if r.is_ok() {
        close_handle(cx, n, this, args.get(0))?;
    }
    answer(r)
}

/// `(mode)`: `UV_READABLE` and `UV_WRITABLE` for all users of the local socket.
#[cfg(unix)]
fn fchmod<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let mode = cx.to_int32(args.get(0))?;
    let Some(id) = id else {
        return bad();
    };
    let name = rt(cx)?.lp.socks(|net| net.sock_path(id));
    answer(match name {
        Some(name) => ep9_os::socket::set_path_mode(&name, mode & 1 != 0, mode & 2 != 0),
        None => Err(crate::net::sock::no_socket()),
    })
}

#[cfg(windows)]
fn fchmod<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    this_of(cx, this, &args)?;
    Ok(Local::int32(0))
}

// ---- the events -------------------------------------------------------------------------------------------------

/// The handle of the socket `id`.
fn handle_at<'s>(cx: &mut Cx<'s>, n: N<'s>, id: u32) -> JsResult<Local<'s>> {
    match n.item(cx, It::Handles).as_object() {
        Some(handles) => cx.get_index(handles, u64::from(id)),
        None => Ok(Local::undefined()),
    }
}

/// Puts the sockets, servers and handles that are open and have a reference at the end of `out`
/// (`process._getActiveHandles`).
pub(crate) fn active<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    out: Local<'s, JsArray>,
) -> JsResult<()> {
    let Some(n) = N::loaded(cx, k)? else {
        return Ok(());
    };
    let refed = rt(cx)?.lp.socks(|net| net.sock_refed());
    for id in refed {
        let handle = handle_at(cx, n, id)?;
        let owner = read_at(cx, n, handle, It::Owner)?;
        let shown = if owner.is_object() { owner } else { handle };
        let at = read(cx, out.into(), "length")?;
        let at = cx.to_length(at)?;
        cx.create_data_property_index_or_throw(out, at, shown)?;
    }
    Ok(())
}

/// Takes the value of a private field.
fn take<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>, field: It) -> JsResult<Local<'s>> {
    let key = n.key(cx, field)?;
    let v = cx.private_get(handle, key).unwrap_or(Local::undefined());
    if !v.is_undefined() {
        cx.private_set(handle, key, Local::undefined());
    }
    Ok(v)
}

/// Tells the request `req` of a program its status.
fn finish<'s>(cx: &mut Cx<'s>, handle: Local<'s>, req: Local<'s>, status: i32) -> JsResult<()> {
    if !req.is_object() {
        return Ok(());
    }
    let done = read(cx, req, "oncomplete")?;
    if done.is_callable() {
        let args = [Local::int32(status), handle, Local::undefined()];
        cx.call(done, req, &args)?;
    }
    Ok(())
}

/// A write of `handle` is over: `req` is the callback of a write of its socket, or a request.
fn finish_write<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    req: Local<'s>,
    status: i32,
) -> JsResult<()> {
    match req.is_callable() {
        true => socket::write_done(cx, n, handle, req, status),
        false => finish(cx, handle, req, status),
    }
}

/// The stream of the program below `handle` has ended its write side, with `status`.
pub(in crate::node) fn stream_ended<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    status: i32,
) -> JsResult<()> {
    let req = take(cx, n, handle, It::PShut)?;
    finish_end(cx, handle, req, status)
}

/// The write side of `handle` has ended.
fn finish_end<'s>(cx: &mut Cx<'s>, handle: Local<'s>, req: Local<'s>, status: i32) -> JsResult<()> {
    if req.is_callable() {
        call(cx, req, &[])?;
        return Ok(());
    }
    finish(cx, handle, req, status)
}

/// Tells the request of the connect of `handle` its status, in the async context of the connect.
fn connected<'s>(
    cx: &mut Cx<'s>,
    (handle, id): (Local<'s>, u32),
    req: Local<'s>,
    status: i32,
) -> JsResult<()> {
    scope::run_held(cx, Held::Connect(id), |cx| {
        scope::let_go(cx, Held::Connect(id));
        if !req.is_object() {
            return Ok(());
        }
        let done = read(cx, req, "oncomplete")?;
        if done.is_callable() {
            let good = Local::boolean(status == 0);
            cx.call(done, req, &[Local::int32(status), handle, req, good, good])?;
        }
        Ok(())
    })
}

/// Runs `f`, which ends the write or the end `req` of the socket `id`: a callback has its context with it ([`bound`]).
fn in_scope_of<'s>(
    cx: &mut Cx<'s>,
    id: u32,
    req: Local<'s>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<()>,
) -> JsResult<()> {
    match req.is_callable() {
        true => f(cx),
        false => scope::run_held(cx, Held::Socket(id), f),
    }
}

/// An event of the socket `id`, in a turn of its own (`turn.rs`).
pub(crate) fn deliver<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    event: SockEvent,
) -> JsResult<()> {
    let Some(n) = N::loaded(cx, k)? else {
        return Ok(());
    };
    let mut handle = handle_at(cx, n, id)?;
    if !handle.is_object() {
        return Ok(());
    }
    let below = handle;
    if rt(cx)?.lp.socks(|net| net.sock_is_tls(id)) {
        handle = above(cx, n, handle)?;
    }
    let (handle, event) = match event {
        SockEvent::Raw(event) => (below, *event),
        event => (handle, event),
    };
    let in_socket = |cx: &mut Cx<'s>, f: &mut dyn FnMut(&mut Cx<'s>) -> JsResult<()>| {
        scope::run_held(cx, Held::Socket(id), f)
    };
    match event {
        SockEvent::Read(count) => {
            let key = n.key(cx, It::PParser)?;
            match cx.private_get(handle, key).filter(|v| v.is_object()) {
                Some(channel) if let Some(record) = channel.as_array() => {
                    in_socket(cx, &mut |cx| channel::on_bytes(cx, k, record, count))
                }
                // (the callbacks of a parser run in its own context, and the socket has none here, as in node)
                Some(parser) => super::super::http::on_bytes(cx, k, parser, count),
                None => in_socket(cx, &mut |cx| {
                    socket::on_bytes(cx, n, k, (handle, id), count)
                }),
            }
        }
        SockEvent::Readable => in_socket(cx, &mut |cx| socket::on_readable(cx, n, k, (handle, id))),
        SockEvent::Eof | SockEvent::ReadFailed(_) => {
            let status = match event {
                SockEvent::ReadFailed(e) => uv::of(&e).1,
                _ => super::EOF,
            };
            let key = n.key(cx, It::PParser)?;
            let channel = cx.private_get(handle, key).and_then(|v| v.as_array());
            in_socket(cx, &mut |cx| match channel {
                Some(record) => channel::on_end(cx, k, record),
                None => socket::on_end(cx, n, handle, status),
            })
        }
        SockEvent::Writable(view) => send_held(cx, n, (handle, id), view),
        SockEvent::Written(r) => {
            let status = status(r);
            match next_write(cx, n, handle)? {
                Some(req) => {
                    in_scope_of(cx, id, req, |cx| finish_write(cx, n, handle, req, status))
                }
                None => Ok(()),
            }
        }
        SockEvent::Shut(r) => {
            if rt(cx)?.lp.socks(|net| net.sock_is_program(id)) {
                return super::super::tls::end_stream(cx, k, handle);
            }
            let mut req = take(cx, n, handle, It::PShut)?;
            if req.is_undefined() {
                req = take(cx, n, below, It::PShut)?;
            }
            let status = status(r);
            in_scope_of(cx, id, req, |cx| finish_end(cx, handle, req, status))
        }
        SockEvent::Connected(r) => {
            let req = take(cx, n, below, It::PConnect)?;
            connected(cx, (below, id), req, status(r))
        }
        SockEvent::Tls(mut event) => in_socket(cx, &mut |cx| {
            super::super::tls::on_event(cx, k, (handle, id), event.take())
        }),
        SockEvent::Wire(bytes) => in_socket(cx, &mut |cx| {
            super::super::tls::move_records(cx, k, (handle, id), &bytes)
        }),
        // (it is never in another one)
        SockEvent::Raw(_) => Ok(()),
        SockEvent::Accepted(r) => {
            // (a new connection is not of the context of its server, as in node)
            let (status, client) = match r {
                Ok(new) => {
                    let kind = kind_of(cx, n, handle)?;
                    (0, new_handle(cx, n, (kind, wrap_name(kind)), new)?)
                }
                Err(e) => (uv::of(&e).1, Local::undefined()),
            };
            in_socket(cx, &mut |cx| {
                let f = read(cx, handle, "onconnection")?;
                if f.is_callable() {
                    cx.call(f, handle, &[Local::int32(status), client])?;
                }
                Ok(())
            })
        }
    }
}

/// The end of the closed socket `id`, one step for each call: a request that did not end, or last (then
/// `more` is false) the callback of the close.
pub(crate) fn closed<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    more: &Cell<bool>,
) -> JsResult<()> {
    let Some(n) = N::loaded(cx, k)? else {
        more.set(false);
        return Ok(());
    };
    let handle = handle_at(cx, n, id)?;
    if !handle.is_object() {
        more.set(false);
        return Ok(());
    }
    let canceled = || errno("ECANCELED");
    let req = take(cx, n, handle, It::PConnect)?;
    if !req.is_undefined() {
        return connected(cx, (handle, id), req, canceled());
    }
    let tls = above(cx, n, handle)?;
    // (the writes of the handle below are the older ones)
    for h in [handle, tls] {
        if let Some(req) = next_write(cx, n, h)? {
            return in_scope_of(cx, id, req, |cx| finish_write(cx, n, h, req, canceled()));
        }
    }
    for h in [handle, tls] {
        let req = take(cx, n, h, It::PShut)?;
        if !req.is_undefined() {
            return in_scope_of(cx, id, req, |cx| finish_end(cx, h, req, canceled()));
        }
    }
    more.set(false);
    let done = take(cx, n, handle, It::PClose)?;
    let end = |cx: &mut Cx<'s>| {
        scope::let_go(cx, Held::Socket(id));
        rt(cx)?.lp.socks(|net| net.sock_gone(id));
        if let Some(handles) = n.item(cx, It::Handles).as_object() {
            cx.set_index(handles, u64::from(id), Local::null(), true)?;
        }
        if done.is_callable() {
            cx.call(done, handle, &[])?;
        }
        Ok(())
    };
    // (`HandleWrap::OnClose`: with no callback there is no event for a hook)
    match done.is_callable() {
        true => scope::run_held(cx, Held::Socket(id), end),
        false => end(cx),
    }
}

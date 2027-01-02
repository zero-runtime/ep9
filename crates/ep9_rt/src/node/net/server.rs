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
// Ported for ep9 from Node.js lib/net.js (v24.22.1).

//! `net.Server` and `net.BoundSocket` (`lib/net.js`).
//!
//! ```text
//!  listen(..) ─► normalize ─► a handle, a BoundSocket, { fd } ─────────┐
//!                         ├─► { host } ─► dns.lookup ──────────────────┤
//!                         ├─► { port } ────────────────────────────────┼─► _listen2 ─► 'listening' (next tick)
//!                         └─► { path } ────────────────────────────────┘
//!  Accepted ─► onconnection(status, handle) ─► new Socket({ handle }) ─► 'connection'
//! ```
//!
//! A `Server` is a function of the old kind on `EventEmitter`. Its workers are the processes that it has sent
//! connections to (`socket_list.rs` of `node/child/`): they count with its own connections.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, HostFn, HostKey, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local,
    PropAttrs, Throw, WellKnownSymbol,
};

use super::super::buffer::check::old_kind;
use super::super::errors::{self, Code, host, validate};
use super::super::{cluster, uv};
use super::connect::{dispose_of, listen_once, normalize_call};
use super::socket::{block_list_option, clamp_delay, handle_for, handle_of, method};
use super::{
    It, N, address, blocklist, call, call_m, child_class, copy_of, emit, errno, get, handle, is_a,
    is_pipe_name, is_true, port_of, read, read_at, seconds, tell, to_count, write, write_at,
};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::net::sock::SockKind;

old_kind! {
    listen2 => listen2_steps;
    listen => listen_steps;
    server_address => address_steps;
    get_connections => get_connections_steps;
    close => close_steps;
    emit_close_if_drained => emit_close_if_drained_steps;
    setup_worker => setup_worker_steps;
    ref_ => ref_steps;
    unref => unref_steps;
    on_rejection => on_rejection_steps;
}

fn table(t: &mut HostTable) {
    t.file("node:net");
    t.function_class("Server", 2, construct);
    let mut old = |key: HostKey, shown: &'static str, length: u32, f: HostFn| {
        t.method(key, length, f)
            .named(shown)
            .attrs(PropAttrs::ALL)
            .constructs();
    };
    old("_listen2".into(), "setupListenHandle", 6, listen2);
    old("listen".into(), "", 0, listen);
    t.getter("listening", get_listening)
        .named("get")
        .enumerable();
    let mut old = |key: HostKey, length: u32, f: HostFn| {
        t.method(key, length, f)
            .named("")
            .attrs(PropAttrs::ALL)
            .constructs();
    };
    old("address".into(), 0, server_address);
    old("getConnections".into(), 1, get_connections);
    old("close".into(), 1, close);
    old("_emitCloseIfDrained".into(), 0, emit_close_if_drained);
    old("_setupWorker".into(), 1, setup_worker);
    old("ref".into(), 0, ref_);
    old("unref".into(), 0, unref);
    t.method(WellKnownSymbol::ASYNC_DISPOSE, 0, async_dispose)
        .named("")
        .attrs(PropAttrs::ALL);
    t.method(HostKey::For("nodejs.rejection"), 3, on_rejection)
        .named("")
        .attrs(PropAttrs::ALL)
        .constructs();
}

fn bound_table(t: &mut HostTable) {
    t.file("node:net");
    t.class("BoundSocket", 0, construct_bound);
    t.method("address", 0, bound_address);
    t.method("fd", 0, bound_fd);
    t.method("close", 0, bound_close);
    t.getter("isPipe", bound_is_pipe);
    t.method(WellKnownSymbol::DISPOSE, 0, bound_dispose);
}

/// Makes the classes `Server` and `BoundSocket`.
pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, n: N<'s>) -> JsResult<()> {
    let class = child_class(cx, n, table, Some(It::Emitter))?;
    n.put(cx, It::Server, class)?;
    let class = child_class(cx, n, bound_table, None)?;
    n.put(cx, It::BoundSocket, class)
}

/// `net.createServer(options, listener)`.
pub(super) fn create_server<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let class = n.item(cx, It::Server);
    let server = cx.construct(class, &[args.get(0), args.get(1)], class)?;
    Ok(server.into())
}

/// `new Server(options, connectionListener)`.
fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let class = args.callee();
    let this = match nt.as_object() {
        Some(nt) => cx
            .ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?
            .into(),
        None => this,
    };
    if !cx.instance_of(this, class)? {
        return Ok(cx
            .construct(class, &[args.get(0), args.get(1)], class)?
            .into());
    }
    init(cx, n, this, args.get(0), args.get(1))?;
    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        this
    })
}

fn init<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    this: Local<'s>,
    given: Local<'s>,
    listener: Local<'s>,
) -> JsResult<()> {
    let emitter = n.item(cx, It::Emitter);
    cx.call(emitter, this, &[])?;
    let event = cx.key("connection").value();
    let options: Local<'s> = if given.is_callable() {
        call_m(cx, this, "on", &[event, given])?;
        cx.new_object().into()
    } else if given.is_undefined_or_null() || given.is_object() {
        let o = copy_of(cx, given)?;
        if listener.is_callable() {
            call_m(cx, this, "on", &[event, listener])?;
        }
        o.into()
    } else {
        let want = ["Object".into()];
        return Err(errors::invalid_arg_type(
            cx,
            &"options".into(),
            &want,
            given,
        ));
    };
    clamp_delay(cx, options)?;
    let mut mark = read(cx, options, "highWaterMark")?;
    let has_mark = !mark.is_undefined();
    if has_mark {
        validate::number(cx, mark, "options.highWaterMark".into(), None, None)?;
    }
    if !has_mark || mark.as_number().is_some_and(|m| m < 0.0) {
        let k = n.keep(cx)?;
        let stream = get(cx, k, "node:stream")?;
        mark = call_m(
            cx,
            stream,
            "getDefaultHighWaterMark",
            &[Local::boolean(false)],
        )?;
    }
    let no = Local::boolean(false);
    write(cx, this, "_connections", Local::int32(0))?;
    write_at(cx, n, this, It::AsyncId, Local::int32(-1))?;
    write(cx, this, "_handle", Local::null())?;
    write(cx, this, "_usingWorkers", no)?;
    let workers = cx.new_array();
    write(cx, this, "_workers", workers)?;
    write(cx, this, "_unref", no)?;
    write(cx, this, "_listeningId", Local::int32(1))?;

    let half = read(cx, options, "allowHalfOpen")?;
    let half = if cx.to_boolean(half) { half } else { no };
    write(cx, this, "allowHalfOpen", half)?;
    for name in ["pauseOnConnect", "noDelay", "keepAlive"] {
        let on = is_true(cx, options, name)?;
        write(cx, this, name, Local::boolean(on))?;
    }
    let delay = read(cx, options, "keepAliveInitialDelay")?;
    let delay = seconds(cx, delay)?;
    write(cx, this, "keepAliveInitialDelay", Local::int32(delay))?;
    write(cx, this, "highWaterMark", mark)?;
    let list = block_list_option(cx, n, options)?;
    if !list.is_undefined() {
        write(cx, this, "blockList", list)?;
    }
    Ok(())
}

// ---- listen ----------------------------------------------------------------------------------------------------------

/// `createServerHandle(address, port, addressType, fd, flags)`: a handle, or the number of an error.
fn make_handle<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    [address, port, kind, fd, flags]: [Local<'s>; 5],
) -> JsResult<Local<'s>> {
    let mut is_tcp = false;
    let handle = if fd.as_number().is_some_and(|fd| fd >= 0.0) {
        let handle = match handle_for(cx, n, fd) {
            Ok(h) => h,
            Err(t) => {
                // (not a descriptor that can listen)
                cx.catch_exception(t)?;
                return Ok(Local::int32(errno("EINVAL")));
            }
        };
        let status = call_m(cx, handle, "open", &[fd])?;
        if cx.to_boolean(status) {
            return Ok(status);
        }
        handle
    } else if port.as_number() == Some(-1.0) && kind.as_number() == Some(-1.0) {
        handle::fresh_server(cx, n, SockKind::Pipe)?
    } else {
        is_tcp = true;
        handle::fresh_server(cx, n, SockKind::Tcp)?
    };
    if !is_tcp && !cx.to_boolean(address) && !cx.to_boolean(port) {
        return Ok(handle);
    }
    let status = if !cx.to_boolean(address) {
        // IPv6 first; then IPv4.
        let any = cx.key("::").value();
        let status = call_m(cx, handle, "bind6", &[any, port, flags])?;
        if cx.to_boolean(status) {
            call_m(cx, handle, "close", &[])?;
            let none = Local::undefined();
            let any = cx.key("0.0.0.0").value();
            return make_handle(cx, n, [any, port, none, none, flags]);
        }
        status
    } else {
        let f = match kind.as_number() {
            Some(6.0) => "bind6",
            _ => "bind",
        };
        call_m(cx, handle, f, &[address, port, flags])?
    };
    if cx.to_boolean(status) {
        call_m(cx, handle, "close", &[])?;
        return Ok(status);
    }
    Ok(handle)
}

/// `net._createServerHandle(..)`.
pub(super) fn create_server_handle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    make_handle(cx, n, std::array::from_fn(|i| args.get(i)))
}

/// `emitErrorNT` in the next tick.
fn fail_later<'s>(cx: &mut Cx<'s>, n: N<'s>, server: Local<'s>, e: Local<'s>) -> JsResult<()> {
    let f = n.function(cx, It::EmitErrorNt, emit_error_nt, "emitErrorNT", 2)?;
    n.tick(cx, &[f, server, e])
}

fn emit_error_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    emit(cx, args.get(0), "error", &[args.get(1)])?;
    Ok(Local::undefined())
}

fn emit_listening_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if handle_of(cx, args.get(0))?.is_some() {
        emit(cx, args.get(0), "listening", &[])?;
    }
    Ok(Local::undefined())
}

/// `emitCloseNT(self)`.
pub(super) fn emit_close_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    emit(cx, args.get(0), "close", &[])?;
    Ok(Local::undefined())
}

/// `setupListenHandle(address, port, addressType, backlog, fd, flags)`.
fn listen2_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let none = Local::undefined();
    let [mut address, port, mut kind, backlog, fd, flags] = std::array::from_fn(|i| args.get(i));
    if handle_of(cx, this)?.is_none() {
        let mut made = None;
        if !cx.to_boolean(address) && !fd.is_number() {
            let any = cx.key("::").value();
            let first = make_handle(cx, n, [any, port, Local::int32(6), fd, flags])?;
            if first.is_number() {
                address = cx.key("0.0.0.0").value();
                kind = Local::int32(4);
            } else {
                address = any;
                kind = Local::int32(6);
                made = Some(first);
            }
        }
        let made = match made {
            Some(h) => h,
            None => make_handle(cx, n, [address, port, kind, fd, flags])?,
        };
        if made.is_number() {
            let e = host::listen_error(cx, uv::int(made), "listen", address, port)?;
            tell(
                cx,
                "tracing:net.server.listen:error",
                &[("server", this), ("error", e)],
            )?;
            fail_later(cx, n, this, e)?;
            return Ok(none);
        }
        write(cx, this, "_handle", made)?;
    }
    super::socket::set_async_id(cx, n, this)?;
    let handle = read(cx, this, "_handle")?;
    let f = n.function(cx, It::OnConnection, on_connection, "onconnection", 2)?;
    write(cx, handle, "onconnection", f)?;
    write_at(cx, n, handle, It::Owner, this)?;
    let backlog = match cx.to_boolean(backlog) {
        true => backlog,
        false => Local::int32(511),
    };
    let status = call_m(cx, handle, "listen", &[backlog])?;
    if cx.to_boolean(status) {
        let e = host::listen_error(cx, uv::int(status), "listen", address, port)?;
        let handle = read(cx, this, "_handle")?;
        call_m(cx, handle, "close", &[])?;
        write(cx, this, "_handle", Local::null())?;
        tell(
            cx,
            "tracing:net.server.listen:error",
            &[("server", this), ("error", e)],
        )?;
        fail_later(cx, n, this, e)?;
        return Ok(none);
    }
    tell(
        cx,
        "tracing:net.server.listen:asyncEnd",
        &[("server", this)],
    )?;
    let key = format!(
        "{}:{}:{}",
        cx.to_rust_string(kind)?,
        cx.to_rust_string(address)?,
        cx.to_rust_string(port)?
    );
    let key = super::text(cx, &key)?;
    write(cx, this, "_connectionKey", key)?;
    if is_true(cx, this, "_unref")? {
        call_m(cx, this, "unref", &[])?;
    }
    let f = n.function(
        cx,
        It::EmitListeningNt,
        emit_listening_nt,
        "emitListeningNT",
        1,
    )?;
    n.tick(cx, &[f, this])?;
    Ok(none)
}

/// Who may share a server with the other workers of a cluster, and how.
#[derive(Clone, Copy)]
enum Share {
    /// `exclusive`
    No,
    Yes,
    /// A local socket: for all to read, for all to write.
    Path(bool, bool),
}

/// `listenInCluster(server, ...)`: a worker of a cluster asks the primary for the handle.
fn start<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    server: Local<'s>,
    all: [Local<'s>; 6],
    share: Share,
) -> JsResult<()> {
    let k = n.keep(cx)?;
    if matches!(share, Share::No) || !cluster::is_worker(cx, k)? {
        call_m(cx, server, "_listen2", &all)?;
        return Ok(());
    }
    let query = cx.new_object();
    let [address, port, kind, backlog, fd, flags] = all;
    for (name, v) in [
        ("address", address),
        ("port", port),
        ("addressType", kind),
        ("fd", fd),
        ("flags", flags),
        ("backlog", backlog),
    ] {
        super::define(cx, query, name, v)?;
    }
    if let Share::Path(read, write) = share {
        for (name, on) in [("readableAll", read), ("writableAll", write)] {
            super::define(cx, query, name, Local::boolean(on))?;
        }
    }
    let id = read(cx, server, "_listeningId")?;
    let list = cx.new_record(&all);
    let f = n.closure(
        cx,
        on_primary_handle,
        "listenOnPrimaryHandle",
        2,
        &[server, id, list.into()],
    );
    cluster::get_server(cx, k, [server, query.into(), f])
}

/// `listenOnPrimaryHandle(err, handle)`.
fn on_primary_handle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let (_, state) = N::bound(cx, &args)?;
    let (server, handle) = (state.item(cx, 1), args.get(1));
    let now = read(cx, server, "_listeningId")?;
    if !cx.is_strictly_equal(now, state.item(cx, 2)) {
        // (node has a TypeError here for an answer that is an error)
        if handle.is_object() {
            call_m(cx, handle, "close", &[])?;
        }
        return Ok(none);
    }
    let Some(list) = state.item(cx, 3).as_array() else {
        return Ok(none);
    };
    let all: [Local<'s>; 6] = std::array::from_fn(|i| {
        cx.dense_element(list, i as u64)
            .unwrap_or(Local::undefined())
    });
    let [address, port, ..] = all;
    // `checkBindError`: the address is in use, and the system says so only at `listen`.
    let mut status = args.get(0);
    if status.as_number() == Some(0.0) && port.as_number().is_some_and(|p| p > 0.0) {
        let f = read(cx, handle, "getsockname")?;
        if f.is_callable() {
            let out: Local<'s> = cx.new_object().into();
            status = cx.call(f, handle, &[out])?;
            let real = read(cx, out, "port")?;
            if status.as_number() == Some(0.0) && !cx.is_strictly_equal(port, real) {
                status = Local::int32(errno("EADDRINUSE"));
            }
        }
    }
    if cx.to_boolean(status) {
        let e = host::connect_error(cx, uv::int(status), "bind", address, port, None)?;
        emit(cx, server, "error", &[e])?;
        return Ok(none);
    }
    if let Some(old) = handle_of(cx, server)? {
        call_m(cx, old, "close", &[])?;
    }
    write(cx, server, "_handle", handle)?;
    call_m(cx, server, "_listen2", &all)?;
    Ok(none)
}

/// `server._listeningId++`: what a lookup before it finds is of no use any more.
fn next_id<'s>(cx: &mut Cx<'s>, server: Local<'s>) -> JsResult<()> {
    let id = read(cx, server, "_listeningId")?;
    let id = cx.to_number(id)?;
    write(cx, server, "_listeningId", Local::number(id + 1.0))
}

/// `server.listen(..)`.
fn listen_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let (none, null) = (Local::undefined(), Local::null());
    let list = normalize_call(cx, n, &args)?;
    let mut options = cx.get_index(list, 0)?;
    let callback = cx.get_index(list, 1)?;
    if handle_of(cx, this)?.is_some() {
        return Err(errors::throw_with(cx, Code::ServerAlreadyListen, &[]));
    }
    let parts = [("server", this), ("options", options)];
    tell(cx, "tracing:net.server.listen:asyncStart", &parts)?;
    if !callback.is_null() {
        let event = cx.key("listening").value();
        call_m(cx, this, "once", &[event, callback])?;
    }
    // (handle, backlog), (path, backlog), (port, backlog), (port, host, backlog)
    let mut backlog = no_or_number(cx, args.len() > 1, args.get(1))?;
    if !cx.to_boolean(backlog) {
        backlog = no_or_number(cx, args.len() > 2, args.get(2))?;
    }

    let minus = Local::int32(-1);
    let given = read(cx, options, "handle")?;
    let bound = if is_a(cx, n, options, It::BoundSocket)? {
        Some(options)
    } else if is_a(cx, n, given, It::BoundSocket)? {
        Some(given)
    } else {
        None
    };
    if let Some(bound) = bound {
        let path = bound_path(cx, n, bound)?;
        let handle = consume(cx, n, bound)?;
        write(cx, this, "_handle", handle)?;
        if !path.is_undefined() {
            write(cx, this, "_pipeName", path)?;
        }
        super::socket::set_async_id(cx, n, this)?;
        next_id(cx, this)?;
        start(
            cx,
            n,
            this,
            [null, minus, minus, backlog, none, none],
            Share::No,
        )?;
        return Ok(this);
    }
    for name in ["_handle", "handle"] {
        let inner = read(cx, options, name)?;
        if cx.to_boolean(inner) {
            options = inner;
            break;
        }
    }
    let mut flags = 0;
    for (name, bit) in [
        ("ipv6Only", handle::V6_ONLY),
        ("reusePort", handle::REUSE_PORT),
    ] {
        if read(cx, options, name)?.as_bool() == Some(true) {
            flags |= bit;
        }
    }
    let flags = Local::int32(flags);
    next_id(cx, this)?;
    if is_a(cx, n, options, It::Tcp)? {
        write(cx, this, "_handle", options)?;
        super::socket::set_async_id(cx, n, this)?;
        start(
            cx,
            n,
            this,
            [null, minus, minus, backlog, none, none],
            Share::No,
        )?;
        return Ok(this);
    }
    add_abort_signal(cx, n, this, options)?;
    let fd = read(cx, options, "fd")?;
    if fd.as_number().is_some_and(|fd| fd >= 0.0) {
        start(
            cx,
            n,
            this,
            [null, null, null, backlog, fd, none],
            Share::Yes,
        )?;
        return Ok(this);
    }

    let mut port = read(cx, options, "port")?;
    let object = options.as_object();
    let has = |cx: &mut Cx<'s>, name: &str| match object {
        Some(o) => cx.has_property(o, name),
        None => Ok(false),
    };
    if args.is_empty()
        || args.get(0).is_callable()
        || port.is_undefined() && has(cx, "port")?
        || port.is_null()
    {
        port = Local::int32(0);
        write(cx, options, "port", port)?;
    }
    if port.is_number() || port.is_string() {
        let number = Local::int32(i32::from(port_of(cx, port, "options.port")?));
        let own = read(cx, options, "backlog")?;
        if cx.to_boolean(own) {
            backlog = own;
        }
        if read(cx, options, "reusePort")?.as_bool() == Some(true) {
            write(cx, options, "exclusive", Local::boolean(true))?;
        }
        let share = match is_true(cx, options, "exclusive")? {
            true => Share::No,
            false => Share::Yes,
        };
        let name = read(cx, options, "host")?;
        if cx.to_boolean(name) {
            lookup_and_listen(cx, n, this, [number, name, backlog, flags], share)?;
        } else {
            let all = [null, number, Local::int32(4), backlog, none, flags];
            start(cx, n, this, all, share)?;
        }
        return Ok(this);
    }

    let path = read(cx, options, "path")?;
    if cx.to_boolean(path) && is_pipe_name(cx, path)? {
        let mut mode = 0;
        for (name, bit) in [("readableAll", 1), ("writableAll", 2)] {
            let all = read(cx, options, name)?;
            if cx.to_boolean(all) && cx.to_rust_string(path)?.starts_with('\0') {
                let why = "can not set readableAll or writableAllt to true when path is abstract unix socket";
                return Err(errors::invalid_arg_value(
                    cx,
                    &"options".into(),
                    options,
                    &why.into(),
                ));
            }
            if all.as_bool() == Some(true) {
                mode |= bit;
            }
        }
        write(cx, this, "_pipeName", path)?;
        let own = read(cx, options, "backlog")?;
        if cx.to_boolean(own) {
            backlog = own;
        }
        let share = match is_true(cx, options, "exclusive")? {
            true => Share::No,
            false => Share::Path(mode & 1 != 0, mode & 2 != 0),
        };
        start(
            cx,
            n,
            this,
            [path, minus, minus, backlog, none, none],
            share,
        )?;
        if mode != 0
            && let Some(h) = handle_of(cx, this)?
        {
            let status = call_m(cx, h, "fchmod", &[Local::int32(mode)])?;
            if cx.to_boolean(status) {
                call_m(cx, h, "close", &[])?;
                write(cx, this, "_handle", null)?;
                let e = host::errno_error(cx, uv::int(status), "uv_pipe_chmod")?;
                return Err(cx.throw(e));
            }
        }
        return Ok(this);
    }

    let why = if !has(cx, "port")? && !has(cx, "path")? {
        "must have the property \"port\" or \"path\""
    } else {
        "is invalid"
    };
    Err(errors::invalid_arg_value(
        cx,
        &"options".into(),
        options,
        &why.into(),
    ))
}

/// `is && toNumber(v)`: a number that is not negative, or false.
fn no_or_number<'s>(cx: &mut Cx<'s>, is: bool, v: Local<'s>) -> JsResult<Local<'s>> {
    let v = if is { v } else { Local::boolean(false) };
    if v.is_callable() || v.is_object() && !v.is_callable() {
        // (`Number(object)` can run JS)
        let text = cx.to_number(v)?;
        return Ok(match text >= 0.0 {
            true => Local::number(text),
            false => Local::boolean(false),
        });
    }
    Ok(match to_count(cx, v)? {
        Some(count) => Local::number(count),
        None => Local::boolean(false),
    })
}

/// `addServerAbortSignalOption(server, options)`: an abort closes the server.
fn add_abort_signal<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    server: Local<'s>,
    options: Local<'s>,
) -> JsResult<()> {
    let signal = read(cx, options, "signal")?;
    if signal.is_undefined() {
        return Ok(());
    }
    validate::abort_signal(cx, signal, "options.signal".into())?;
    let f = n.closure(cx, on_aborted, "onAborted", 0, &[server]);
    if is_true(cx, signal, "aborted")? {
        return n.tick(cx, &[f]);
    }
    let disposable = listen_once(cx, n, signal, f)?;
    let dispose = dispose_of(cx, disposable)?;
    // (node gives the method itself; it does not look at its receiver)
    let event = cx.key("close").value();
    call_m(cx, server, "once", &[event, dispose])?;
    Ok(())
}

fn on_aborted<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = N::bound(cx, &args)?;
    let server = state.item(cx, 1);
    call_m(cx, server, "close", &[])?;
    Ok(Local::undefined())
}

/// `lookupAndListen(server, port, address, backlog, exclusive, flags)`.
fn lookup_and_listen<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    server: Local<'s>,
    [port, name, backlog, flags]: [Local<'s>; 4],
    share: Share,
) -> JsResult<()> {
    let k = n.keep(cx)?;
    let dns = get(cx, k, "node:dns")?;
    let id = read(cx, server, "_listeningId")?;
    let exclusive = Local::boolean(matches!(share, Share::No));
    let state = [server, id, port, backlog, flags, exclusive];
    let done = n.closure(cx, listen_found, "", 2, &state);
    let options = cx.new_object();
    super::define(cx, options, "all", Local::boolean(true))?;
    call_m(cx, dns, "lookup", &[name, options.into(), done])?;
    Ok(())
}

fn listen_found<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let (n, state) = N::bound(cx, &args)?;
    let server = state.item(cx, 1);
    let now = read(cx, server, "_listeningId")?;
    if !cx.is_strictly_equal(now, state.item(cx, 2)) {
        return Ok(none);
    }
    if cx.to_boolean(args.get(0)) {
        emit(cx, server, "error", &[args.get(0)])?;
        return Ok(none);
    }
    // The first address that belongs to no link; else the first one.
    let all = args.get(1);
    let Some(list) = all.as_object() else {
        return Ok(none);
    };
    let count = read(cx, all, "length")?;
    let mut chosen = cx.get_index(list, 0)?;
    for i in 0..cx.to_length(count)? {
        let entry = cx.get_index(list, i)?;
        let ip = read(cx, entry, "address")?;
        let ip = cx.to_rust_string(ip)?;
        let is_link = match address::parse_ip(&ip) {
            Some((std::net::IpAddr::V6(v6), _)) => v6.is_unicast_link_local(),
            _ => false,
        };
        if !is_link {
            chosen = entry;
            break;
        }
    }
    let ip = read(cx, chosen, "address")?;
    let mut family = read(cx, chosen, "family")?;
    if !cx.to_boolean(family) {
        family = Local::int32(4);
    }
    let (port, backlog, flags) = (state.item(cx, 3), state.item(cx, 4), state.item(cx, 5));
    let share = match state.item(cx, 6).as_bool() {
        Some(true) => Share::No,
        _ => Share::Yes,
    };
    start(
        cx,
        n,
        server,
        [ip, port, family, backlog, none, flags],
        share,
    )?;
    Ok(none)
}

// ---- connections -----------------------------------------------------------------------------------------------------------

/// `{ __proto__: null }` with the name that `f` of the handle gives.
fn name_from<'s>(cx: &mut Cx<'s>, handle: Local<'s>, f: &str) -> JsResult<Option<Local<'s>>> {
    let Some(f) = method(cx, handle, f)? else {
        return Ok(None);
    };
    let out: Local<'s> = cx.new_object_with_proto(Local::null()).into();
    cx.call(f, handle, &[out])?;
    Ok(Some(out))
}

/// `onconnection(err, clientHandle)`, with the handle of the server as `this`.
fn on_connection<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let none = Local::undefined();
    let (status, client) = (args.get(0), args.get(1));
    let server = read_at(cx, n, this, It::Owner)?;
    if cx.to_boolean(status) {
        let e = host::errno_error(cx, uv::int(status), "accept")?;
        emit(cx, server, "error", &[e])?;
        return Ok(none);
    }
    let most = read(cx, server, "maxConnections")?;
    if !most.is_undefined_or_null() {
        let count = read(cx, server, "_connections")?;
        if cx.to_number(count)? >= cx.to_number(most)? {
            drop_client(cx, server, client)?;
            return Ok(none);
        }
    }
    let list = read(cx, server, "blockList")?;
    if cx.to_boolean(list)
        && let Some(name) = name_from(cx, client, "getpeername")?
    {
        let ip = read(cx, name, "address")?;
        let version = address::version_of(cx, ip)?;
        if version != 0 && blocklist::check_text(cx, list, ip, version)? {
            call_m(cx, client, "close", &[])?;
            return Ok(none);
        }
    }
    let options = cx.new_object();
    let (half, paused) = (
        read(cx, server, "allowHalfOpen")?,
        read(cx, server, "pauseOnConnect")?,
    );
    let mark = read(cx, server, "highWaterMark")?;
    for (name, v) in [
        ("handle", client),
        ("allowHalfOpen", half),
        ("pauseOnCreate", paused),
        ("readable", Local::boolean(true)),
        ("writable", Local::boolean(true)),
        ("readableHighWaterMark", mark),
        ("writableHighWaterMark", mark),
    ] {
        super::define(cx, options, name, v)?;
    }
    let class = n.item(cx, It::Socket);
    let socket: Local<'s> = cx.construct(class, &[options.into()], class)?.into();
    let yes = Local::boolean(true);
    if is_true(cx, server, "noDelay")?
        && let Some(f) = method(cx, client, "setNoDelay")?
    {
        write_at(cx, n, socket, It::KNoDelay, yes)?;
        cx.call(f, client, &[yes])?;
    }
    if is_true(cx, server, "keepAlive")?
        && let Some(f) = method(cx, client, "setKeepAlive")?
    {
        let delay = read(cx, server, "keepAliveInitialDelay")?;
        write_at(cx, n, socket, It::KKeepAlive, yes)?;
        write_at(cx, n, socket, It::KKaDelay, delay)?;
        cx.call(f, client, &[yes, delay])?;
    }
    let count = read(cx, server, "_connections")?;
    let count = cx.to_number(count)?;
    write(cx, server, "_connections", Local::number(count + 1.0))?;
    write(cx, socket, "server", server)?;
    write(cx, socket, "_server", server)?;
    emit(cx, server, "connection", &[socket])?;
    tell(cx, "net.server.socket", &[("socket", socket)])?;
    Ok(none)
}

/// `'drop'`: the server has its most connections.
fn drop_client<'s>(cx: &mut Cx<'s>, server: Local<'s>, client: Local<'s>) -> JsResult<()> {
    let local = name_from(cx, client, "getsockname")?;
    let remote = name_from(cx, client, "getpeername")?;
    if local.is_some() || remote.is_some() {
        let data = cx.new_object_with_proto(Local::null());
        for (name, keys) in [
            (local, ["localAddress", "localPort", "localFamily"]),
            (remote, ["remoteAddress", "remotePort", "remoteFamily"]),
        ] {
            let Some(name) = name else {
                continue;
            };
            for (key, part) in keys.into_iter().zip(["address", "port", "family"]) {
                let v = read(cx, name, part)?;
                super::define(cx, data, key, v)?;
            }
        }
        emit(cx, server, "drop", &[data.into()])?;
    } else {
        emit(cx, server, "drop", &[])?;
    }
    call_m(cx, client, "close", &[])?;
    Ok(())
}

fn get_connections_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let count = read(cx, this, "_connections")?;
    if !is_true(cx, this, "_usingWorkers")? {
        n.tick(cx, &[args.get(0), Local::null(), count])?;
        return Ok(this);
    }
    let (workers, left) = workers_of(cx, this)?;
    let state = cx.new_record(&[Local::number(left as f64), count]);
    let f = n.closure(cx, on_count, "oncount", 2, &[args.get(0), state.into()]);
    for i in 0..left {
        let worker = cx.get_index(workers, i)?;
        call_m(cx, worker, "getConnections", &[f])?;
    }
    Ok(this)
}

/// `server._workers`, and how many there are.
fn workers_of<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<(Local<'s, JsObject>, u64)> {
    let workers = read(cx, this, "_workers")?;
    let workers = cx.to_object(workers)?;
    let count = cx.get(workers, "length")?;
    Ok((workers, cx.to_length(count)?))
}

/// The number `i` of the record `state`.
fn number_at<'s>(cx: &Cx<'s>, state: Local<'s, JsArray>, i: u64) -> f64 {
    let v = cx.dense_element(state, i);
    v.and_then(|v| v.as_number()).unwrap_or(0.0)
}

/// One worker has said how many connections it has.
fn on_count<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, all) = N::bound(cx, &args)?;
    let (callback, e) = (all.item(cx, 1), args.get(0));
    let Some(state) = all.item(cx, 2).as_array() else {
        return Ok(Local::undefined());
    };
    if cx.to_boolean(e) {
        cx.set_dense_item(state, 0, Local::int32(-1));
        n.tick(cx, &[callback, e, Local::undefined()])?;
        return Ok(Local::undefined());
    }
    let total = number_at(cx, state, 1) + cx.to_number(args.get(1))?;
    let left = number_at(cx, state, 0) - 1.0;
    cx.set_dense_item(state, 0, Local::number(left));
    cx.set_dense_item(state, 1, Local::number(total));
    if left == 0.0 {
        n.tick(cx, &[callback, Local::null(), Local::number(total)])?;
    }
    Ok(Local::undefined())
}

// ---- the rest of the class --------------------------------------------------------------------------------------------------

fn get_listening<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(is_true(cx, this, "_handle")?))
}

fn address_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    if let Some(h) = handle_of(cx, this)?
        && let Some(f) = method(cx, h, "getsockname")?
    {
        let out: Local<'s> = cx.new_object().into();
        let status = cx.call(f, h, &[out])?;
        if cx.to_boolean(status) {
            let e = host::errno_error(cx, uv::int(status), "address")?;
            return Err(cx.throw(e));
        }
        return Ok(out);
    }
    let name = read(cx, this, "_pipeName")?;
    Ok(match cx.to_boolean(name) {
        true => name,
        false => Local::null(),
    })
}

/// `server.close(callback)`.
fn close_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let callback = args.get(0);
    next_id(cx, this)?;
    let handle = handle_of(cx, this)?;
    if callback.is_callable() {
        let f = match handle {
            Some(_) => callback,
            None => n.closure(cx, not_running, "close", 0, &[callback]),
        };
        let event = cx.key("close").value();
        call_m(cx, this, "once", &[event, f])?;
    }
    if let Some(h) = handle_of(cx, this)? {
        call_m(cx, h, "close", &[])?;
        write(cx, this, "_handle", Local::null())?;
    }
    if !is_true(cx, this, "_usingWorkers")? {
        call_m(cx, this, "_emitCloseIfDrained", &[])?;
        return Ok(this);
    }
    let (workers, left) = workers_of(cx, this)?;
    let state = cx.new_record(&[Local::number(left as f64)]);
    let f = n.closure(
        cx,
        on_worker_close,
        "onWorkerClose",
        0,
        &[this, state.into()],
    );
    // (so `close` comes once, also if all connections end while the workers are asked)
    let count = read(cx, this, "_connections")?;
    let count = cx.to_number(count)?;
    write(cx, this, "_connections", Local::number(count + 1.0))?;
    for i in 0..left {
        let worker = cx.get_index(workers, i)?;
        call_m(cx, worker, "close", &[f])?;
    }
    Ok(this)
}

/// One worker has closed all its connections, or it has gone.
fn on_worker_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, all) = N::bound(cx, &args)?;
    let (server, Some(state)) = (all.item(cx, 1), all.item(cx, 2).as_array()) else {
        return Ok(Local::undefined());
    };
    let left = number_at(cx, state, 0) - 1.0;
    cx.set_dense_item(state, 0, Local::number(left));
    if left == 0.0 {
        write(cx, server, "_connections", Local::int32(0))?;
        call_m(cx, server, "_emitCloseIfDrained", &[])?;
    }
    Ok(Local::undefined())
}

fn not_running<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = N::bound(cx, &args)?;
    let e = host::error_of(cx, Code::ServerNotRunning, &[])?;
    let f = state.item(cx, 1);
    call(cx, f, &[e])?;
    Ok(Local::undefined())
}

fn emit_close_if_drained_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    if is_true(cx, this, "_handle")? || is_true(cx, this, "_connections")? {
        return Ok(Local::undefined());
    }
    let f = n.function(cx, It::EmitCloseNt, emit_close_nt, "emitCloseNT", 1)?;
    n.tick(cx, &[f, this])?;
    Ok(Local::undefined())
}

/// `server._setupWorker(socketList)`: another process has connections of this server.
fn setup_worker_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let list = args.get(0);
    write(cx, this, "_usingWorkers", Local::boolean(true))?;
    let workers = read(cx, this, "_workers")?;
    call_m(cx, workers, "push", &[list])?;
    let f = n.closure(cx, on_worker_exit, "", 1, &[this]);
    let event = cx.key("exit").value();
    call_m(cx, list, "once", &[event, f])?;
    Ok(Local::undefined())
}

fn on_worker_exit<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, all) = N::bound(cx, &args)?;
    let server = all.item(cx, 1);
    let workers = read(cx, server, "_workers")?;
    let at = call_m(cx, workers, "indexOf", &[args.get(0)])?;
    call_m(cx, workers, "splice", &[at, Local::int32(1)])
}

fn set_ref<'s>(cx: &mut Cx<'s>, this: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    write(cx, this, "_unref", Local::boolean(name == "unref"))?;
    if let Some(h) = handle_of(cx, this)? {
        call_m(cx, h, name, &[])?;
    }
    Ok(this)
}

fn ref_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    set_ref(cx, this, "ref")
}

fn unref_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    set_ref(cx, this, "unref")
}

/// `server[EventEmitter.captureRejectionSymbol](err, event, socket)`.
fn on_rejection_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let event = args.get(1);
    let is_connection = event.is_string() && cx.to_rust_string(event)? == "connection";
    if is_connection {
        call_m(cx, args.get(2), "destroy", &[args.get(0)])?;
    } else {
        emit(cx, this, "error", &[args.get(0)])?;
    }
    Ok(Local::undefined())
}

struct AsyncDispose;

impl Flow for AsyncDispose {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        if at > 0 {
            got.value(cx)?;
            return Ok(flow::done(Local::undefined()));
        }
        let this = s.this(cx);
        if handle_of(cx, this)?.is_none() {
            return Ok(flow::done(Local::undefined()));
        }
        let promise = cx.intrinsic(IntrinsicId::PromisePrototype);
        let promise = cx.new_promise(promise);
        let done = cx.new_builtin_closure(settle, "", 1, promise);
        call_m(cx, this, "close", &[done.into()])?;
        Ok(flow::wait(promise, 1))
    }
}

/// `(err) => err ? reject(err) : resolve()` for the promise of the function.
fn settle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(promise) = cx.closure_data(args.callee()).as_object() {
        match cx.to_boolean(args.get(0)) {
            true => cx.reject_promise(promise, args.get(0)),
            false => cx.fulfill_promise(promise, Local::undefined()),
        }
    }
    Ok(Local::undefined())
}

fn async_dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    flow::start::<AsyncDispose>(cx, (args.callee(), this), &[]).map(Into::into)
}

// ---- BoundSocket ----------------------------------------------------------------------------------------------------------------

/// The private record of a `BoundSocket`: its handle (null once it is gone), its address, its path.
const HANDLE: u64 = 0;
const ADDRESS: u64 = 1;
const PATH: u64 = 2;

fn bound_record<'s>(cx: &mut Cx<'s>, n: N<'s>, this: Local<'s>) -> JsResult<Local<'s, JsArray>> {
    let key = n.key(cx, It::PBound)?;
    match cx.private_get(this, key).and_then(|v| v.as_array()) {
        Some(list) => Ok(list),
        None => {
            let text =
                "Cannot read private member #handle from an object whose class did not declare it";
            Err(cx.throw_type_error(text))
        }
    }
}

fn bound_item<'s>(cx: &mut Cx<'s>, n: N<'s>, this: Local<'s>, i: u64) -> JsResult<Local<'s>> {
    let list = bound_record(cx, n, this)?;
    Ok(cx.dense_element(list, i).unwrap_or(Local::undefined()))
}

/// The path of a `BoundSocket`: undefined for TCP.
pub(super) fn bound_path<'s>(cx: &mut Cx<'s>, n: N<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    bound_item(cx, n, this, PATH)
}

/// The handle; `ERR_SOCKET_HANDLE_ADOPTED` if it is gone.
fn bound_handle<'s>(cx: &mut Cx<'s>, n: N<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let handle = bound_item(cx, n, this, HANDLE)?;
    match handle.is_object() {
        true => Ok(handle),
        false => Err(errors::throw_with(cx, Code::SocketHandleAdopted, &[])),
    }
}

/// Takes the handle out of a `BoundSocket`.
pub(super) fn consume<'s>(cx: &mut Cx<'s>, n: N<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let handle = bound_handle(cx, n, this)?;
    let list = bound_record(cx, n, this)?;
    cx.set_dense_item(list, HANDLE, Local::null());
    Ok(handle)
}

/// `new BoundSocket(options)`.
fn construct_bound<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = nt.as_object() else {
        return Err(
            cx.throw_type_error("Class constructor BoundSocket cannot be invoked without 'new'")
        );
    };
    let n = N::of(cx, &args)?;
    let this = cx.ordinary_create_from_constructor(target, IntrinsicId::ObjectPrototype)?;
    let options = match args.get(0).is_undefined() {
        true => cx.new_object().into(),
        false => args.get(0),
    };
    validate::object(cx, options, "options".into(), 0)?;
    let path = read(cx, options, "path")?;
    let (handle, address) = match path.is_undefined() {
        true => bind_tcp(cx, n, options)?,
        false => (bind_pipe(cx, n, options, path)?, cx.new_object().into()),
    };
    let list = cx.new_record(&[handle, address, path]);
    let key = n.key(cx, It::PBound)?;
    cx.private_define(this, key, list);
    Ok(this.into())
}

/// A handle with an address: the handle, and the address that the system gave it.
fn bind_tcp<'s>(cx: &mut Cx<'s>, n: N<'s>, options: Local<'s>) -> JsResult<(Local<'s>, Local<'s>)> {
    let port = read(cx, options, "port")?;
    let port = match port.is_undefined_or_null() {
        true => 0,
        false => port_of(cx, port, "options.port")?,
    };
    let port = Local::int32(i32::from(port));
    let mut flags = 0;
    for (name, label, bit) in [
        ("ipv6Only", "options.ipv6Only", handle::V6_ONLY),
        ("reusePort", "options.reusePort", handle::REUSE_PORT),
    ] {
        let on = read(cx, options, name)?;
        if !on.is_undefined_or_null() {
            validate::boolean(cx, on, label.into())?;
            if on.as_bool() == Some(true) {
                flags |= bit;
            }
        }
    }
    let mut host = read(cx, options, "host")?;
    let v6 = if host.is_undefined_or_null() {
        let v6 = flags & handle::V6_ONLY != 0;
        host = cx.key(if v6 { "::" } else { "0.0.0.0" }).value();
        v6
    } else {
        validate::string(cx, host, "options.host".into())?;
        let version = address::version_of(cx, host)?;
        if version == 0 {
            let why =
                "must be a numeric IP address; net.BoundSocket does not perform DNS resolution";
            return Err(errors::invalid_arg_value(
                cx,
                &"options.host".into(),
                host,
                &why.into(),
            ));
        }
        version == 6
    };
    let handle = handle::fresh(cx, n, SockKind::Tcp)?;
    let out: Local<'s> = cx.new_object().into();
    let f = if v6 { "bind6" } else { "bind" };
    let status = call_m(cx, handle, f, &[host, port, Local::int32(flags)])?;
    let mut status = uv::int(status);
    if status == 0 {
        // (the system tells of an address in use at the bind; libuv keeps it for the listen)
        status = handle::take_late_error(cx, n, handle)?;
    }
    if status == 0 {
        let named = call_m(cx, handle, "getsockname", &[out])?;
        status = uv::int(named);
    }
    if status != 0 {
        call_m(cx, handle, "close", &[])?;
        let e = host::connect_error(cx, status, "bind", host, port, None)?;
        return Err(cx.throw(e));
    }
    Ok((handle, out))
}

fn bind_pipe<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    options: Local<'s>,
    path: Local<'s>,
) -> JsResult<Local<'s>> {
    for name in ["host", "port", "ipv6Only", "reusePort"] {
        if !read(cx, options, name)?.is_undefined() {
            let why = "path is mutually exclusive with host, port, ipv6Only, and reusePort";
            return Err(errors::invalid_arg_value(
                cx,
                &"options".into(),
                options,
                &why.into(),
            ));
        }
    }
    validate::string(cx, path, "options.path".into())?;
    if cx.to_rust_string(path)?.starts_with('\0') && !cfg!(target_os = "linux") {
        let why = "abstract socket paths are only supported on Linux";
        return Err(errors::invalid_arg_value(
            cx,
            &"options.path".into(),
            path,
            &why.into(),
        ));
    }
    let handle = handle::fresh(cx, n, SockKind::Pipe)?;
    let status = call_m(cx, handle, "bind", &[path])?;
    if cx.to_boolean(status) {
        call_m(cx, handle, "close", &[])?;
        let e = host::errno_error(cx, uv::int(status), "bind")?;
        return Err(cx.throw(e));
    }
    Ok(handle)
}

fn bound_address<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    bound_handle(cx, n, this)?;
    let path = bound_path(cx, n, this)?;
    match path.is_undefined() {
        true => bound_item(cx, n, this, ADDRESS),
        false => Ok(path),
    }
}

fn bound_fd<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let handle = bound_handle(cx, n, this)?;
    read(cx, handle, "fd")
}

fn bound_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let handle = consume(cx, n, this)?;
    call_m(cx, handle, "close", &[])?;
    Ok(Local::undefined())
}

fn bound_dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    match bound_item(cx, n, this, HANDLE)?.is_object() {
        true => bound_close(cx, this, args, nt),
        false => Ok(Local::undefined()),
    }
}

fn bound_is_pipe<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let path = bound_path(cx, n, this)?;
    Ok(Local::boolean(!path.is_undefined()))
}

/// `net._TransferredBoundSocket()`: an object that gets its handle later.
pub(super) fn transferred<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    empty_bound(cx, n).map(Local::from)
}

fn empty_bound<'s>(cx: &mut Cx<'s>, n: N<'s>) -> JsResult<Local<'s, JsObject>> {
    let class = n.item(cx, It::BoundSocket);
    let proto = read(cx, class, "prototype")?;
    let this = cx.new_object_with_proto(proto);
    let address = cx.new_object();
    let record = cx.new_record(&[Local::null(), address.into(), Local::undefined()]);
    let key = n.key(cx, It::PBound)?;
    cx.private_define(this, key, record);
    Ok(this)
}

fn not_transferable<'s>(cx: &mut Cx<'s>) -> Throw {
    errors::throw_with(cx, Code::WorkerHandleNotTransferable, &["net.BoundSocket"])
}

/// A `BoundSocket` with the TCP handle `handle`, which came from another process.
pub(super) fn bound_of<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>) -> JsResult<Local<'s>> {
    if !is_a(cx, n, handle, It::Tcp)? {
        return Err(not_transferable(cx));
    }
    let this = empty_bound(cx, n)?;
    let address = bound_item(cx, n, this.into(), ADDRESS)?;
    let status = call_m(cx, handle, "getsockname", &[address])?;
    if cx.to_boolean(status) {
        call_m(cx, handle, "close", &[])?;
        return Err(not_transferable(cx));
    }
    let record = bound_record(cx, n, this.into())?;
    cx.set_dense_item(record, HANDLE, handle);
    Ok(this.into())
}

/// Takes the TCP handle out of a `BoundSocket` that no socket and no server has taken over.
pub(super) fn transfer<'s>(cx: &mut Cx<'s>, n: N<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let handle = bound_item(cx, n, this, HANDLE)?;
    if !is_a(cx, n, handle, It::Tcp)? {
        return Err(not_transferable(cx));
    }
    consume(cx, n, this)
}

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

//! `socket.connect` and `net.connect`: the forms of the arguments, the lookup of a host name, and the choice
//! between its addresses (`lib/net.js`).
//!
//! ```text
//!  connect(..) ─► normalize ─► path? ─► to_address(path)
//!                                 host is an address ─► next tick ─► to_address
//!                                 host is a name ─► dns.lookup ─► 1 address ─► to_address
//!                                                             └─► more ─► attempt(context) .. one after the other,
//!                                                                         the next one after an error or `timeout` ms
//!  Connected ─► after_connect ─► 'connect', 'ready', the first read
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, JsArray, JsResult, Local, WellKnownSymbol};

use super::super::errors::{self, Code, host, validate};
use super::super::perf_hooks::{self, Type};
use super::super::{timers, uv};
use super::address::version_of;
use super::socket::{self, handle_of, method};
use super::{
    It, N, blocklist, call_m, emit, errno, get, handle, int32, is_a, is_pipe_name, is_true,
    port_of, read, read_at, tell, text, timer_call, write, write_at,
};
use crate::net::sock::SockKind;

// ---- the arguments -------------------------------------------------------------------------------------------------

/// `normalizeArgs(args)`: `[options, callback]` with the mark of the module.
pub(super) fn normalize<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    count: usize,
    (first, second, last): (Local<'s>, Local<'s>, Local<'s>),
) -> JsResult<Local<'s, JsArray>> {
    let options: Local<'s> = if count > 0 && first.is_object() && !first.is_callable() {
        first
    } else {
        let o = cx.new_object();
        if count > 0 {
            if is_pipe_name(cx, first)? {
                super::define(cx, o, "path", first)?;
            } else {
                super::define(cx, o, "port", first)?;
                if count > 1 && second.is_string() {
                    super::define(cx, o, "host", second)?;
                }
            }
        }
        o.into()
    };
    let callback = match count > 0 && last.is_callable() {
        true => last,
        false => Local::null(),
    };
    let list = cx.create_array_from_list(&[options, callback])?;
    write_at(cx, n, list.into(), It::Normalized, Local::boolean(true))?;
    Ok(list)
}

/// [`normalize`] of the arguments of a call.
pub(super) fn normalize_call<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    args: &Args<'s>,
) -> JsResult<Local<'s, JsArray>> {
    let count = args.len();
    let last = args.get(count.saturating_sub(1));
    normalize(cx, n, count, (args.get(0), args.get(1), last))
}

/// `net._normalizeArgs(args)`.
pub(super) fn normalize_args<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let list = args.get(0);
    let count = read(cx, list, "length")?;
    let count = cx.to_length(count)?;
    let Some(list) = list.as_object() else {
        return Ok(normalize(
            cx,
            n,
            0,
            (Local::undefined(), Local::undefined(), Local::undefined()),
        )?
        .into());
    };
    let first = cx.get_index(list, 0)?;
    let second = cx.get_index(list, 1)?;
    let last = cx.get_index(list, count.saturating_sub(1))?;
    Ok(normalize(cx, n, count as usize, (first, second, last))?.into())
}

/// `net.connect(..)`.
pub(super) fn connect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let list = normalize_call(cx, n, &args)?;
    let options = cx.get_index(list, 0)?;
    let class = n.item(cx, It::Socket);
    let socket: Local<'s> = cx.construct(class, &[options], class)?.into();
    let timeout = read(cx, options, "timeout")?;
    if cx.to_boolean(timeout) {
        call_m(cx, socket, "setTimeout", &[timeout])?;
    }
    call_m(cx, socket, "connect", &[list.into()])
}

/// `socket.connect(..)`.
pub(super) fn socket_connect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_undefined() {
        return super::super::buffer::check::run_by_new(cx, args, nt, connect_steps);
    }
    connect_steps(cx, this, args)
}

fn connect_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let first = args.get(0);
    let known = match first.as_array() {
        Some(list) if is_mark(cx, n, first)? => Some(list),
        _ => None,
    };
    let list = match known {
        Some(list) => list,
        None => normalize_call(cx, n, &args)?,
    };
    let options = cx.get_index(list, 0)?;
    let callback = cx.get_index(list, 1)?;
    tell(cx, "net.client.socket", &[("socket", this)])?;
    if !callback.is_null() {
        let event = cx.key("connect").value();
        call_m(cx, this, "once", &[event, callback])?;
    }
    let parent = read(cx, this, "_parent")?;
    if !parent.is_undefined_or_null() && is_true(cx, parent, "connecting")? {
        return Ok(this);
    }
    let path = read(cx, options, "path")?;
    if read(cx, options, "port")?.is_undefined() && path.is_undefined_or_null() {
        return Err(errors::missing_any(cx, &["options", "port", "path"]));
    }
    let proto = n.item(cx, It::SocketProto);
    let first_write = read(cx, proto, "write")?;
    let now = read(cx, this, "write")?;
    if !cx.is_strictly_equal(now, first_write) {
        write(cx, this, "write", first_write)?;
    }
    if is_true(cx, this, "destroyed")? {
        for name in ["_handle", "_peername", "_sockname"] {
            write(cx, this, name, Local::null())?;
        }
    }
    let handle = handle_of(cx, this)?;
    let is_bound = read_at(cx, n, this, It::KBoundSource)?;
    let pipe = match handle {
        Some(h) if cx.to_boolean(is_bound) => is_a(cx, n, h, It::Pipe)?,
        _ => cx.to_boolean(path),
    };
    if handle.is_none() {
        let kind = if pipe { SockKind::Pipe } else { SockKind::Tcp };
        let made = handle::fresh(cx, n, kind)?;
        write(cx, this, "_handle", made)?;
        socket::init_handle(cx, n, this)?;
    }
    call_m(cx, this, "_unrefTimer", &[])?;
    write(cx, this, "connecting", Local::boolean(true))?;
    if pipe {
        validate::string(cx, path, "options.path".into())?;
        to_path(cx, n, this, path)?;
    } else {
        lookup_and_connect(cx, n, this, options)?;
    }
    Ok(this)
}

fn is_mark<'s>(cx: &mut Cx<'s>, n: N<'s>, list: Local<'s>) -> JsResult<bool> {
    let mark = read_at(cx, n, list, It::Normalized)?;
    Ok(cx.to_boolean(mark))
}

// ---- one address --------------------------------------------------------------------------------------------------------

/// Where a connect goes.
#[derive(Clone, Copy)]
struct Target<'s> {
    address: Local<'s>,
    port: Local<'s>,
    /// 4 or 6.
    version: i32,
    local_address: Local<'s>,
    local_port: Local<'s>,
}

/// `checkBindError(err, port, handle)`: a bind says only later that the address is in use.
pub(super) fn check_bind<'s>(
    cx: &mut Cx<'s>,
    status: i32,
    port: Local<'s>,
    handle: Local<'s>,
) -> JsResult<i32> {
    let port = port.as_number().unwrap_or(0.0);
    if status != 0 || port <= 0.0 {
        return Ok(status);
    }
    let Some(f) = method(cx, handle, "getsockname")? else {
        return Ok(0);
    };
    let out: Local<'s> = cx.new_object().into();
    let status = cx.call(f, handle, &[out])?;
    let status = uv::int(status);
    if status == 0 && read(cx, out, "port")?.as_number() != Some(port) {
        return Ok(errno("EADDRINUSE"));
    }
    Ok(status)
}

/// Binds the handle of `socket` to its local address, if the program asked for one: the error, if it failed.
fn bind_local<'s>(
    cx: &mut Cx<'s>,
    socket: Local<'s>,
    t: &mut Target<'s>,
) -> JsResult<Option<Local<'s>>> {
    if !cx.to_boolean(t.local_address) && !cx.to_boolean(t.local_port) {
        return Ok(None);
    }
    let (f, any) = match t.version {
        4 => ("bind", "0.0.0.0"),
        _ => ("bind6", "::"),
    };
    let address = match cx.to_boolean(t.local_address) {
        true => t.local_address,
        false => cx.key(any).value(),
    };
    // (the error of a connect that fails later names it)
    t.local_address = address;
    let handle = read(cx, socket, "_handle")?;
    let status = call_m(cx, handle, f, &[address, t.local_port])?;
    let status = check_bind(cx, uv::int(status), t.local_port, handle)?;
    if status == 0 {
        return Ok(None);
    }
    host::connect_error(cx, status, "bind", address, t.local_port, None).map(Some)
}

/// `blockList.check(address)` of the socket: the error, if it is blocked.
fn blocked<'s>(cx: &mut Cx<'s>, socket: Local<'s>, t: &Target<'s>) -> JsResult<Option<Local<'s>>> {
    let list = read(cx, socket, "blockList")?;
    if list.is_undefined_or_null() || !blocklist::check_text(cx, list, t.address, t.version)? {
        return Ok(None);
    }
    host::blocked_error(cx, t.address).map(Some)
}

/// `new TCPConnectWrap()` with what the error of a failed connect needs, and `handle.connect(req, ..)`.
fn start<'s>(
    cx: &mut Cx<'s>,
    socket: Local<'s>,
    t: &Target<'s>,
    done: Local<'s>,
) -> JsResult<(Local<'s>, i32)> {
    let req = cx.new_object();
    let version = Local::int32(t.version);
    for (name, v) in [
        ("oncomplete", done),
        ("address", t.address),
        ("port", t.port),
        ("localAddress", t.local_address),
        ("localPort", t.local_port),
        ("addressType", version),
    ] {
        super::define(cx, req, name, v)?;
    }
    let req: Local<'s> = req.into();
    let handle = read(cx, socket, "_handle")?;
    let f = if t.version == 4 {
        "connect"
    } else {
        "connect6"
    };
    let status = call_m(cx, handle, f, &[req, t.address, t.port])?;
    Ok((req, uv::int(status)))
}

/// The error of a connect that failed in the call.
fn failed<'s>(
    cx: &mut Cx<'s>,
    socket: Local<'s>,
    status: i32,
    address: Local<'s>,
    port: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = call_m(cx, socket, "_getsockname", &[])?;
    let details = if cx.to_boolean(name) {
        let local = read(cx, name, "address")?;
        let port = read(cx, name, "port")?;
        Some(format!(
            "{}:{}",
            cx.to_rust_string(local)?,
            cx.to_rust_string(port)?
        ))
    } else {
        None
    };
    host::connect_error(cx, status, "connect", address, port, details.as_deref())
}

fn destroy<'s>(cx: &mut Cx<'s>, socket: Local<'s>, e: Local<'s>) -> JsResult<()> {
    call_m(cx, socket, "destroy", &[e])?;
    Ok(())
}

/// `internalConnect(socket, address, port, addressType, localAddress, localPort)`.
fn to_address<'s>(cx: &mut Cx<'s>, n: N<'s>, socket: Local<'s>, mut t: Target<'s>) -> JsResult<()> {
    let t = &mut t;
    if let Some(e) = bind_local(cx, socket, t)? {
        return destroy(cx, socket, e);
    }
    let attempt = [t.address, t.port, Local::int32(t.version)];
    emit(cx, socket, "connectionAttempt", &attempt)?;
    if let Some(e) = blocked(cx, socket, t)? {
        return destroy(cx, socket, e);
    }
    let done = n.function(cx, It::AfterConnect, after_connect, "afterConnect", 5)?;
    let (_, status) = start(cx, socket, t, done)?;
    if status != 0 {
        let e = failed(cx, socket, status, t.address, t.port)?;
        return destroy(cx, socket, e);
    }
    time(cx, socket, t.address, t.port)
}

/// For an observer of 'net'.
fn time<'s>(
    cx: &mut Cx<'s>,
    socket: Local<'s>,
    address: Local<'s>,
    port: Local<'s>,
) -> JsResult<()> {
    perf_hooks::start(cx, socket, ("connect", Type::Net), |cx| {
        let o = cx.new_object();
        super::define(cx, o, "host", address)?;
        super::define(cx, o, "port", port)?;
        Ok(o)
    })
}

/// `internalConnect(socket, path)`.
fn to_path<'s>(cx: &mut Cx<'s>, n: N<'s>, socket: Local<'s>, path: Local<'s>) -> JsResult<()> {
    let none = Local::undefined();
    emit(cx, socket, "connectionAttempt", &[path, none, none])?;
    let done = n.function(cx, It::AfterConnect, after_connect, "afterConnect", 5)?;
    let req = cx.new_object();
    super::define(cx, req, "address", path)?;
    super::define(cx, req, "oncomplete", done)?;
    let handle = read(cx, socket, "_handle")?;
    let status = call_m(cx, handle, "connect", &[req.into(), path])?;
    if cx.to_boolean(status) {
        let e = failed(cx, socket, uv::int(status), path, none)?;
        return destroy(cx, socket, e);
    }
    Ok(())
}

/// The error of the connect `req` that failed later (`createConnectionError`).
fn late_error<'s>(cx: &mut Cx<'s>, req: Local<'s>, status: i32) -> JsResult<Local<'s>> {
    let address = read(cx, req, "address")?;
    let port = read(cx, req, "port")?;
    let local = read(cx, req, "localAddress")?;
    let local_port = read(cx, req, "localPort")?;
    let details = if cx.to_boolean(local) && cx.to_boolean(local_port) {
        let address = cx.to_rust_string(local)?;
        Some(format!("{address}:{}", cx.to_rust_string(local_port)?))
    } else {
        None
    };
    let e = host::connect_error(cx, status, "connect", address, port, details.as_deref())?;
    if details.is_some() {
        write(cx, e, "localAddress", local)?;
        write(cx, e, "localPort", local_port)?;
    }
    Ok(e)
}

/// `'connectionAttemptFailed'` of the connect `req`.
fn tell_failed<'s>(
    cx: &mut Cx<'s>,
    socket: Local<'s>,
    req: Local<'s>,
    e: Local<'s>,
) -> JsResult<()> {
    let address = read(cx, req, "address")?;
    let port = read(cx, req, "port")?;
    let version = read(cx, req, "addressType")?;
    emit(
        cx,
        socket,
        "connectionAttemptFailed",
        &[address, port, version, e],
    )?;
    Ok(())
}

/// `afterConnect(status, handle, req, readable, writable)`.
fn after_connect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let status = uv::int(args.get(0));
    let both = [args.get(3), args.get(4)].map(|v| cx.to_boolean(v));
    finish(cx, n, status, args.get(1), args.get(2), both)?;
    Ok(Local::undefined())
}

fn finish<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    status: i32,
    handle: Local<'s>,
    req: Local<'s>,
    [readable, writable]: [bool; 2],
) -> JsResult<()> {
    let socket = read_at(cx, n, handle, It::Owner)?;
    if is_true(cx, socket, "destroyed")? {
        return Ok(());
    }
    write(cx, socket, "connecting", Local::boolean(false))?;
    write(cx, socket, "_sockname", Local::null())?;
    if status != 0 {
        let e = late_error(cx, req, status)?;
        tell_failed(cx, socket, req, e)?;
        return destroy(cx, socket, e);
    }
    if is_true(cx, socket, "readable")? && !readable {
        call_m(cx, socket, "push", &[Local::null()])?;
        call_m(cx, socket, "read", &[])?;
    }
    if is_true(cx, socket, "writable")? && !writable {
        call_m(cx, socket, "end", &[])?;
    }
    call_m(cx, socket, "_unrefTimer", &[])?;
    set_options(cx, n, socket)?;
    emit(cx, socket, "connect", &[])?;
    emit(cx, socket, "ready", &[])?;
    if readable {
        let paused = call_m(cx, socket, "isPaused", &[])?;
        if !cx.to_boolean(paused) {
            call_m(cx, socket, "read", &[Local::int32(0)])?;
        }
    }
    perf_hooks::stop(cx, socket, Type::Net, |_, _| Ok(()))
}

/// Gives the connection the options that the socket got before.
fn set_options<'s>(cx: &mut Cx<'s>, n: N<'s>, socket: Local<'s>) -> JsResult<()> {
    let no_delay = read_at(cx, n, socket, It::KNoDelay)?;
    let handle = read(cx, socket, "_handle")?;
    if cx.to_boolean(no_delay)
        && let Some(f) = method(cx, handle, "setNoDelay")?
    {
        cx.call(f, handle, &[Local::boolean(true)])?;
    }
    let keep_alive = read_at(cx, n, socket, It::KKeepAlive)?;
    if cx.to_boolean(keep_alive)
        && let Some(f) = method(cx, handle, "setKeepAlive")?
    {
        let delay = read_at(cx, n, socket, It::KKaDelay)?;
        let interval = read_at(cx, n, socket, It::KKaInterval)?;
        let count = read_at(cx, n, socket, It::KKaCount)?;
        cx.call(f, handle, &[Local::boolean(true), delay, interval, count])?;
    }
    let service = read_at(cx, n, socket, It::KTos)?;
    if !service.is_undefined()
        && let Some(f) = method(cx, handle, "setTypeOfService")?
    {
        let status = cx.call(f, handle, &[service])?;
        let status = uv::int(status);
        if status != 0 && status != errno("EBADF") && !cfg!(windows) {
            let e = host::errno_error(cx, status, "setTypeOfService")?;
            emit(cx, socket, "error", &[e])?;
        }
    }
    Ok(())
}

// ---- a host ---------------------------------------------------------------------------------------------------------------

/// `lookupAndConnect(socket, options)`.
fn lookup_and_connect<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    socket: Local<'s>,
    options: Local<'s>,
) -> JsResult<()> {
    let local_address = read(cx, options, "localAddress")?;
    let local_port = read(cx, options, "localPort")?;
    let mut name = read(cx, options, "host")?;
    if !cx.to_boolean(name) {
        name = cx.key("localhost").value();
    }
    let port = read(cx, options, "port")?;
    let attempt = read(cx, options, "autoSelectFamilyAttemptTimeout")?;
    let mut auto = read(cx, options, "autoSelectFamily")?;
    validate::string(cx, name, "options.host".into())?;
    if cx.to_rust_string(name)?.contains('\0') {
        let why = "must be a string without null bytes".into();
        return Err(errors::invalid_arg_value(
            cx,
            &"options.host".into(),
            name,
            &why,
        ));
    }
    let is_bound = read_at(cx, n, socket, It::KBoundSource)?;
    let is_bound = cx.to_boolean(is_bound);
    if is_bound {
        if !local_address.is_undefined() || !local_port.is_undefined() {
            let why =
                "localAddress and localPort cannot be used with an adopted bound socket".into();
            return Err(errors::invalid_arg_value(
                cx,
                &"options".into(),
                options,
                &why,
            ));
        }
        auto = Local::boolean(false);
    }
    let has_local = cx.to_boolean(local_address);
    if has_local && version_of(cx, local_address)? == 0 {
        let shown = cx.to_rust_string(local_address)?;
        return Err(errors::throw_with(cx, Code::InvalidIpAddress, &[&shown]));
    }
    if cx.to_boolean(local_port) {
        validate::number(cx, local_port, "options.localPort".into(), None, None)?;
    }
    let mut to = 0;
    if !port.is_undefined() {
        if !port.is_number() && !port.is_string() {
            let want = ["number".into(), "string".into()];
            return Err(errors::invalid_arg_type(
                cx,
                &"options.port".into(),
                &want,
                port,
            ));
        }
        to = port_of(cx, port, "Port")?;
    }
    let port = Local::int32(i32::from(to));
    if auto.is_undefined_or_null() {
        auto = n.item(cx, It::AutoSelect);
    } else {
        validate::boolean(cx, auto, "options.autoSelectFamily".into())?;
    }
    let timeout = if attempt.is_undefined_or_null() {
        n.item(cx, It::AutoTimeout)
    } else {
        let label = "options.autoSelectFamilyAttemptTimeout";
        Local::int32(int32(cx, attempt, label, 1, i32::MAX)?.max(10))
    };

    let version = version_of(cx, name)?;
    if version != 0 {
        let target = Target {
            address: name,
            port,
            version,
            local_address,
            local_port,
        };
        if is_bound {
            return to_address(cx, n, socket, target);
        }
        let state = [
            socket,
            name,
            port,
            Local::int32(version),
            local_address,
            local_port,
        ];
        let later = n.closure(cx, connect_later, "", 0, &state);
        return n.tick(cx, &[later]);
    }

    let lookup = read(cx, options, "lookup")?;
    if !lookup.is_undefined_or_null() {
        validate::function(cx, lookup, "options.lookup".into())?;
    }
    let k = n.keep(cx)?;
    let dns = get(cx, k, "node:dns")?;
    let family = read(cx, options, "family")?;
    let family = match family.as_string() {
        Some(s) => match &*cx.to_rust_string(s)? {
            "IPv4" => Local::int32(4),
            "IPv6" => Local::int32(6),
            _ => family,
        },
        None => family,
    };
    let is_one = matches!(family.as_number(), Some(4.0 | 6.0));
    let mut hints = read(cx, options, "hints")?;
    if !cx.to_boolean(hints) {
        hints = Local::int32(0);
    }
    if !cfg!(windows) && !is_one && hints.as_number() == Some(0.0) {
        hints = read(cx, dns, "ADDRCONFIG")?;
    }
    write(cx, socket, "_host", name)?;
    let (f, this) = match cx.to_boolean(lookup) {
        // (node calls it with no receiver; a function of `dns` does not look at it)
        true => (lookup, Local::undefined()),
        false => (read(cx, dns, "lookup")?, Local::undefined()),
    };
    let query = cx.new_object();
    super::define(cx, query, "family", family)?;
    super::define(cx, query, "hints", hints)?;
    let many = !is_one && !has_local && cx.to_boolean(auto);
    let state = [
        socket,
        name,
        options,
        port,
        local_address,
        local_port,
        timeout,
    ];
    let done = if many {
        super::define(cx, query, "all", Local::boolean(true))?;
        n.closure(cx, found_all, "emitLookup", 2, &state)
    } else {
        n.closure(cx, found, "emitLookup", 3, &state)
    };
    cx.call(f, this, &[name, query.into(), done])?;
    Ok(())
}

/// The connect to an address starts in the next tick.
fn connect_later<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, state) = N::bound(cx, &args)?;
    let socket = state.item(cx, 1);
    if is_true(cx, socket, "connecting")? {
        let target = Target {
            address: state.item(cx, 2),
            port: state.item(cx, 3),
            version: uv::int(state.item(cx, 4)),
            local_address: state.item(cx, 5),
            local_port: state.item(cx, 6),
        };
        to_address(cx, n, socket, target)?;
    }
    Ok(Local::undefined())
}

/// `connectErrorNT` in the next tick: the program has no listener yet.
fn fail_later<'s>(cx: &mut Cx<'s>, n: N<'s>, socket: Local<'s>, e: Local<'s>) -> JsResult<()> {
    let f = n.function(
        cx,
        It::ConnectErrorNt,
        connect_error_nt,
        "connectErrorNT",
        2,
    )?;
    n.tick(cx, &[f, socket, e])
}

fn connect_error_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    destroy(cx, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

/// The error for an address that a lookup gave: no address, or of no family. `None`: it is good.
fn check_found<'s>(
    cx: &mut Cx<'s>,
    ip: Local<'s>,
    family: Local<'s>,
    options: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    if !ip.is_string() || version_of(cx, ip)? == 0 {
        let shown = cx.to_rust_string(ip)?;
        return host::error_of(cx, Code::InvalidIpAddress, &[&shown]).map(Some);
    }
    if !matches!(family.as_number(), Some(4.0 | 6.0)) {
        let name = read(cx, options, "host")?;
        let port = read(cx, options, "port")?;
        return host::address_family_error(cx, family, name, port).map(Some);
    }
    Ok(None)
}

/// `emitLookup(err, ip, addressType)`: one address.
fn found<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, state) = N::bound(cx, &args)?;
    let (socket, name, options) = (state.item(cx, 1), state.item(cx, 2), state.item(cx, 3));
    let (err, ip, family) = (args.get(0), args.get(1), args.get(2));
    emit(cx, socket, "lookup", &[err, ip, family, name])?;
    if !is_true(cx, socket, "connecting")? {
        return Ok(Local::undefined());
    }
    if cx.to_boolean(err) {
        fail_later(cx, n, socket, err)?;
    } else if let Some(e) = check_found(cx, ip, family, options)? {
        fail_later(cx, n, socket, e)?;
    } else {
        call_m(cx, socket, "_unrefTimer", &[])?;
        let target = Target {
            address: ip,
            port: state.item(cx, 4),
            version: uv::int(family),
            local_address: state.item(cx, 5),
            local_port: state.item(cx, 6),
        };
        to_address(cx, n, socket, target)?;
    }
    Ok(Local::undefined())
}

// ---- more than one address: happy eyeballs --------------------------------------------------------------------------------

/// The places of the context of the attempts.
const SOCKET: u64 = 0;
const ADDRESSES: u64 = 1;
const CURRENT: u64 = 2;
const PORT: u64 = 3;
const LOCAL_PORT: u64 = 4;
const TIMEOUT: u64 = 5;
const TIMER: u64 = 6;
const ERRORS: u64 = 7;

/// The state of the attempts for one socket.
#[derive(Clone, Copy)]
struct Attempts<'s>(Local<'s, JsArray>);

impl<'s> Attempts<'s> {
    fn of(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Attempts<'s>> {
        match v.as_array() {
            Some(list) => Ok(Attempts(list)),
            None => Err(cx.throw_type_error("ep9_rt: the state of a connect is missing")),
        }
    }

    fn item(self, cx: &Cx<'s>, i: u64) -> Local<'s> {
        cx.dense_element(self.0, i).unwrap_or(Local::undefined())
    }

    fn put(self, cx: &mut Cx<'s>, i: u64, v: Local<'s>) {
        cx.set_dense_item(self.0, i, v);
    }

    fn clear_timer(self, cx: &mut Cx<'s>, n: N<'s>) -> JsResult<()> {
        let timer = self.item(cx, TIMER);
        if timer.is_object() {
            timer_call(cx, n, timers::clear_timeout, &[timer])?;
        }
        Ok(())
    }

    fn add_error(self, cx: &mut Cx<'s>, e: Local<'s>) -> JsResult<()> {
        push(cx, self.item(cx, ERRORS), e)
    }
}

fn push<'s>(cx: &mut Cx<'s>, list: Local<'s>, v: Local<'s>) -> JsResult<()> {
    let Some(o) = list.as_object() else {
        return Ok(());
    };
    let at = read(cx, list, "length")?;
    let at = cx.to_length(at)?;
    cx.set_index(o, at, v, true)?;
    Ok(())
}

/// `const { address, family } = entry`; `name`: the entry as the message of node calls it.
fn entry_parts<'s>(cx: &mut Cx<'s>, entry: Local<'s>, name: &str) -> JsResult<[Local<'s>; 2]> {
    if entry.is_undefined_or_null() {
        let entry = if entry.is_undefined() {
            "undefined"
        } else {
            "null"
        };
        return Err(cx.throw_type_error(&format!(
            "Cannot destructure property 'address' of '{name}' as it is {entry}."
        )));
    }
    Ok([read(cx, entry, "address")?, read(cx, entry, "family")?])
}

/// `emitLookup(err, addresses)`: all addresses.
fn found_all<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, state) = N::bound(cx, &args)?;
    let (socket, name, options) = (state.item(cx, 1), state.item(cx, 2), state.item(cx, 3));
    let (err, all) = (args.get(0), args.get(1));
    let none = Local::undefined();
    if !is_true(cx, socket, "connecting")? {
        return Ok(none);
    }
    if cx.to_boolean(err) {
        emit(cx, socket, "lookup", &[err, none, none, name])?;
        fail_later(cx, n, socket, err)?;
        return Ok(none);
    }
    // The good addresses in two lists, the family of the first one first; each address once.
    let lists = [cx.new_array(), cx.new_array()];
    let mut seen: [Vec<String>; 2] = Default::default();
    let mut first_family = 0;
    let count = read(cx, all, "length")?;
    // (a lookup of the program that does not know `all` gives a text: node takes its characters for addresses, and the
    // socket fails)
    let all = cx.to_object(all)?;
    for i in 0..cx.to_length(count)? {
        let entry = cx.get_index(all, i)?;
        let [ip, family] = entry_parts(cx, entry, "address")?;
        emit(cx, socket, "lookup", &[err, ip, family, name])?;
        if !is_true(cx, socket, "connecting")? {
            return Ok(none);
        }
        let version = match family.as_number() {
            Some(4.0) => 4,
            Some(6.0) => 6,
            _ => continue,
        };
        if version_of(cx, ip)? == 0 {
            continue;
        }
        if first_family == 0 {
            first_family = version;
        }
        let which = usize::from(version != first_family);
        let shown = cx.to_rust_string(ip)?;
        if let (Some(list), Some(seen)) = (lists.get(which), seen.get_mut(which))
            && !seen.contains(&shown)
        {
            seen.push(shown);
            push(cx, (*list).into(), entry)?;
        }
    }
    if first_family == 0 {
        let entry = cx.get_index(all, 0)?;
        let [ip, family] = entry_parts(cx, entry, "addresses[0]")?;
        if let Some(e) = check_found(cx, ip, family, options)? {
            fail_later(cx, n, socket, e)?;
        }
        return Ok(none);
    }
    // One of each family in turn.
    let order = cx.new_array();
    let most = seen.iter().map(Vec::len).max().unwrap_or(0);
    for i in 0..most {
        for (list, seen) in lists.iter().zip(&seen) {
            if i < seen.len() {
                let entry = cx.get_index(*list, i as u64)?;
                push(cx, order.into(), entry)?;
            }
        }
    }
    let port = state.item(cx, 4);
    let local_port = state.item(cx, 6);
    if seen.iter().map(Vec::len).sum::<usize>() == 1 {
        let entry = cx.get_index(order, 0)?;
        call_m(cx, socket, "_unrefTimer", &[])?;
        let family = read(cx, entry, "family")?;
        let target = Target {
            address: read(cx, entry, "address")?,
            port,
            version: uv::int(family),
            local_address: state.item(cx, 5),
            local_port,
        };
        to_address(cx, n, socket, target)?;
        return Ok(none);
    }
    let attempted = cx.new_array();
    write(cx, socket, "autoSelectFamilyAttemptedAddresses", attempted)?;
    let errors = cx.new_array();
    let context = cx.new_record(&[
        socket,
        order.into(),
        Local::int32(0),
        port,
        local_port,
        state.item(cx, 7),
        Local::null(),
        errors.into(),
    ]);
    call_m(cx, socket, "_unrefTimer", &[])?;
    attempt(cx, n, Attempts(context), false)?;
    Ok(none)
}

/// `internalConnectMultiple(context, canceled)`: the next address.
fn attempt<'s>(cx: &mut Cx<'s>, n: N<'s>, c: Attempts<'s>, canceled: bool) -> JsResult<()> {
    let mut canceled = canceled;
    // (node calls itself for the next address)
    loop {
        c.clear_timer(cx, n)?;
        let socket = c.item(cx, SOCKET);
        if is_true(cx, socket, "_aborted")? {
            return Ok(());
        }
        let current = uv::int(c.item(cx, CURRENT));
        let addresses = c.item(cx, ADDRESSES);
        let count = read(cx, addresses, "length")?;
        let count = uv::int(count);
        if canceled || current == count {
            let errors = c.item(cx, ERRORS);
            let has_errors = uv::int(read(cx, errors, "length")?) > 0;
            let e = match errors.as_array() {
                Some(errors) if has_errors => host::aggregate_error(cx, errors)?,
                _ => host::error_of(cx, Code::SocketConnectionTimeout, &[])?,
            };
            return destroy(cx, socket, e);
        }
        // (a listener of `connectionAttemptFailed` closed the socket: node ends here with a failed assertion)
        if !is_true(cx, socket, "connecting")? {
            return Ok(());
        }
        canceled = false;
        c.put(cx, CURRENT, Local::int32(current + 1));
        if current > 0 {
            reinitialize(cx, n, socket)?;
        }
        let entry = match addresses.as_object() {
            Some(list) => cx.get_index(list, current as u64)?,
            None => return Ok(()),
        };
        let family = read(cx, entry, "family")?;
        let port = c.item(cx, PORT);
        let local_port = c.item(cx, LOCAL_PORT);
        let version = uv::int(family);
        let has_port = cx.to_boolean(local_port);
        let any = cx.key(if version == 4 { "0.0.0.0" } else { "::" }).value();
        let mut target = Target {
            address: read(cx, entry, "address")?,
            port,
            version,
            local_address: if has_port { any } else { Local::undefined() },
            local_port,
        };
        if has_port && let Some(e) = bind_local(cx, socket, &mut target)? {
            c.add_error(cx, e)?;
            continue;
        }
        let shown = [target.address, port, Local::int32(version)];
        let fail = |cx: &mut Cx<'s>, e: Local<'s>| {
            c.add_error(cx, e)?;
            let [address, port, version] = shown;
            emit(
                cx,
                socket,
                "connectionAttemptFailed",
                &[address, port, version, e],
            )
        };
        if let Some(e) = blocked(cx, socket, &target)? {
            fail(cx, e)?;
            continue;
        }
        emit(cx, socket, "connectionAttempt", &shown)?;
        let state = [c.0.into(), Local::int32(current)];
        let done = n.closure(cx, after_attempt, "bound afterConnectMultiple", 5, &state);
        let line = format!(
            "{}:{}",
            cx.to_rust_string(target.address)?,
            cx.to_rust_string(port)?
        );
        let line = text(cx, &line)?;
        let tried = read(cx, socket, "autoSelectFamilyAttemptedAddresses")?;
        push(cx, tried, line)?;
        let (req, status) = start(cx, socket, &target, done)?;
        if status != 0 {
            let e = failed(cx, socket, status, target.address, port)?;
            fail(cx, e)?;
            continue;
        }
        if current < count - 1 {
            let f = n.function(
                cx,
                It::AttemptOver,
                attempt_over,
                "internalConnectMultipleTimeout",
                3,
            )?;
            let handle = read(cx, socket, "_handle")?;
            let all = [f, c.item(cx, TIMEOUT), c.0.into(), req, handle];
            let timer = timer_call(cx, n, timers::set_timeout, &all)?;
            c.put(cx, TIMER, timer);
        }
        return Ok(());
    }
}

/// `socket[kReinitializeHandle](new TCP(..))`: a new handle for the next address.
fn reinitialize<'s>(cx: &mut Cx<'s>, n: N<'s>, socket: Local<'s>) -> JsResult<()> {
    let made = handle::fresh(cx, n, SockKind::Tcp)?;
    let k = n.keep(cx)?;
    if crate::node::tls::reinitialize(cx, k, socket, made)? {
        return socket::init_handle(cx, n, socket);
    }
    if let Some(h) = handle_of(cx, socket)? {
        call_m(cx, h, "close", &[])?;
    }
    write(cx, socket, "_handle", made)?;
    socket::init_handle(cx, n, socket)
}

/// `afterConnectMultiple(context, current, status, handle, req, readable, writable)`.
fn after_attempt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let (n, state) = N::bound(cx, &args)?;
    let context = state.item(cx, 1);
    let c = Attempts::of(cx, context)?;
    let current = uv::int(state.item(cx, 2));
    let (status, handle, req) = (uv::int(args.get(0)), args.get(1), args.get(2));
    c.clear_timer(cx, n)?;
    if status == 0 && current != uv::int(c.item(cx, CURRENT)) - 1 {
        // (it is connected, but its time was over)
        call_m(cx, handle, "close", &[])?;
        return Ok(none);
    }
    let socket = c.item(cx, SOCKET);
    if status != 0 {
        let e = late_error(cx, req, status)?;
        c.add_error(cx, e)?;
        tell_failed(cx, socket, req, e)?;
        if is_true(cx, socket, "connecting")? {
            attempt(cx, n, c, status == errno("ECANCELED"))?;
        }
        return Ok(none);
    }
    let (address, port) = (read(cx, req, "address")?, read(cx, req, "port")?);
    time(cx, socket, address, port)?;
    let handle = read(cx, socket, "_handle")?;
    let both = [args.get(3), args.get(4)].map(|v| cx.to_boolean(v));
    finish(cx, n, status, handle, req, both)?;
    Ok(none)
}

/// `internalConnectMultipleTimeout(context, req, handle)`.
fn attempt_over<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let c = Attempts::of(cx, args.get(0))?;
    let (req, handle) = (args.get(1), args.get(2));
    let socket = c.item(cx, SOCKET);
    let address = read(cx, req, "address")?;
    let port = read(cx, req, "port")?;
    let version = read(cx, req, "addressType")?;
    emit(
        cx,
        socket,
        "connectionAttemptTimeout",
        &[address, port, version],
    )?;
    write(cx, req, "oncomplete", Local::undefined())?;
    let e = late_error(cx, req, errno("ETIMEDOUT"))?;
    c.add_error(cx, e)?;
    call_m(cx, handle, "close", &[])?;
    if is_true(cx, socket, "connecting")? {
        attempt(cx, n, c, false)?;
    }
    Ok(Local::undefined())
}

// ---- options.signal ------------------------------------------------------------------------------------------------------------

/// `addClientAbortSignalOption(socket, options)`: the abort stops the attempts that are still to come.
pub(super) fn add_abort_signal<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    socket: Local<'s>,
    signal: Local<'s>,
) -> JsResult<()> {
    validate::abort_signal(cx, signal, "options.signal".into())?;
    let on_abort = n.closure(cx, on_abort, "onAbort", 0, &[socket, Local::undefined()]);
    if is_true(cx, signal, "aborted")? {
        return n.tick(cx, &[on_abort]);
    }
    let later = n.closure(cx, listen_to_abort, "", 0, &[signal, on_abort]);
    n.tick(cx, &[later])
}

fn listen_to_abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, state) = N::bound(cx, &args)?;
    let (signal, on_abort) = (state.item(cx, 1), state.item(cx, 2));
    let disposable = listen_once(cx, n, signal, on_abort)?;
    if let Some(list) = cx.closure_data(on_abort).as_array() {
        cx.set_dense_item(list, 2, disposable);
    }
    Ok(Local::undefined())
}

/// `addAbortListener(signal, f)` of `node:events`: an object that takes the listener away.
pub(super) fn listen_once<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    signal: Local<'s>,
    f: Local<'s>,
) -> JsResult<Local<'s>> {
    let emitter = n.item(cx, It::Emitter);
    call_m(cx, emitter, "addAbortListener", &[signal, f])
}

/// `disposable[Symbol.dispose]`.
pub(super) fn dispose_of<'s>(cx: &mut Cx<'s>, disposable: Local<'s>) -> JsResult<Local<'s>> {
    let key = cx.well_known_symbol(WellKnownSymbol::DISPOSE);
    cx.get_v(disposable, key)
}

fn on_abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = N::bound(cx, &args)?;
    let disposable = state.item(cx, 2);
    if disposable.is_object() {
        let f = dispose_of(cx, disposable)?;
        cx.call(f, disposable, &[])?;
    }
    let socket = state.item(cx, 1);
    write(cx, socket, "_aborted", Local::boolean(true))?;
    Ok(Local::undefined())
}

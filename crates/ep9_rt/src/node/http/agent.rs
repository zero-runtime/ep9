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
// Ported for ep9 from Node.js lib/_http_agent.js (v24.22.1).

//! The agent of `node:http`: `Agent`, `globalAgent` (`lib/_http_agent.js` of node v24.22.1).
//!
//! ```text
//!  addRequest(req, options) ─► name = getName(options) = 'host:port:localAddress'
//!      freeSockets[name] has one ──► hasPendingRead()? ─ yes ─► destroy it, try the next one
//!                                                       ─ no ──► reuseSocket ─► req.onSocket ─► sockets[name]
//!      below maxSockets ───────────► createSocket ─► createConnection ─► install listeners ─► req.onSocket
//!      else ───────────────────────► requests[name], with the async context of now
//!  socket 'free' ─► agent 'free' ─► the first of requests[name], or keepSocketAlive ─► freeSockets[name] + a guard
//!                                   (bytes on a socket that nobody uses destroy it), or destroy()
//!  socket 'close' ─► removeSocket ─► a new socket for a request that waits
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, HostTable, JsObject, JsResult, JsStr, JsString, Local, PropAttrs};

use super::super::async_hooks::scope;
use super::super::errors::validate;
use super::super::net;
use super::client::{
    copy_into, emit, give_socket, header, length, listener, net_module, off, on, once, symbols,
};
use super::common::with_text;
use super::outgoing::keys_of;
use super::{
    Data, H, It, Nm, at, at_if, bound, call, closure, define, is_on, keep_of, make_class, methods,
    number_at, proxy, put, read, send, send_to, this_of,
};

methods! {
    create_connection => create_connection_steps;
    get_name => get_name_steps;
    add_request => add_request_steps;
    create_socket => create_socket_steps;
    remove_socket => remove_socket_steps;
    keep_socket_alive => keep_socket_alive_steps;
    reuse_socket => reuse_socket_steps;
    destroy => destroy_steps;
    // listeners
    free_socket_error => free_socket_error_steps;
    enable_keylog => enable_keylog_steps;
}

/// The names that a program can import from `node:_http_agent`.
pub(super) const NAMES: &[&str] = &["Agent", "globalAgent"];

pub(super) fn exports(t: &mut HostTable) {
    t.file("node:_http_agent");
    t.item("Agent", It::Agent as u32).attrs(PropAttrs::ALL);
    export_global_agent(t);
}

/// `globalAgent`, also of `node:http`.
pub(super) fn export_global_agent(t: &mut HostTable) {
    t.accessor("globalAgent", get_global_agent, set_global_agent)
        .attrs(PropAttrs {
            writable: false,
            enumerable: true,
            configurable: true,
        });
}

fn table(t: &mut HostTable) {
    t.file("node:_http_agent");
    t.function_class("Agent", 1, construct);
    let rows: [(&'static str, u32, HostFn); 8] = [
        ("createConnection", 0, create_connection),
        ("getName", 0, get_name),
        ("addRequest", 4, add_request),
        ("createSocket", 3, create_socket),
        ("removeSocket", 2, remove_socket),
        ("keepSocketAlive", 1, keep_socket_alive),
        ("reuseSocket", 2, reuse_socket),
        ("destroy", 0, destroy),
    ];
    for (name, length, f) in rows {
        t.method(name, length, f).attrs(PropAttrs::ALL).constructs();
    }
}

pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    symbols(
        cx,
        h,
        &[
            (It::KOnKeylog, "onkeylog"),
            (It::KRequestOptions, "requestOptions"),
            (It::KRequestResource, "requestAsyncResource"),
            (It::KFreeGuard, "freeSocketDataGuard"),
            (It::KProxyConfig, "kProxyConfig"),
            (It::KWaitForTunnel, "kWaitForProxyTunnel"),
        ],
    )?;
    let k = keep_of(cx, h)?;
    let events = super::super::get(cx, k, "node:events")?;
    let emitter = read(cx, events, "EventEmitter")?;
    h.put(cx, It::Emitter, emitter)?;
    let class = make_class(cx, h, table, Some(It::Emitter), (It::Agent, None))?;
    define(
        cx,
        class.into(),
        "defaultMaxSockets",
        Local::number(f64::INFINITY),
    )?;
    let options = global_options(cx)?;
    let agent = cx.construct(class, &[options.into()], class)?;
    h.put(cx, It::GlobalAgent, agent)
}

/// The options of `getGlobalAgent(undefined, Agent)`.
pub(super) fn global_options<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let options = cx.new_object();
    define(cx, options, "keepAlive", Local::boolean(true))?;
    let lifo = cx.key("lifo").value();
    define(cx, options, "scheduling", lifo)?;
    define(cx, options, "timeout", Local::int32(5000))?;
    define(cx, options, "proxyEnv", Local::undefined())?;
    Ok(options)
}

fn get_global_agent<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    Ok(h.item(cx, It::GlobalAgent))
}

fn set_global_agent<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    h.put(cx, It::GlobalAgent, args.get(0))?;
    Ok(Local::undefined())
}

// ---- new Agent --------------------------------------------------------------------------------------------------

/// `new Agent(options)`, `Agent(options)`, or `Agent.call(this, options)` of a child class.
fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    if nt.is_undefined() {
        let class = h.item(cx, It::Agent);
        if !cx.instance_of(this, class)? {
            return Ok(cx.construct(class, &[args.get(0)], class)?.into());
        }
        init(cx, h, this, args.get(0))?;
        return Ok(Local::undefined());
    }
    let this = this_of(cx, this, nt)?;
    init(cx, h, this, args.get(0))?;
    Ok(this)
}

/// `options[key] || other`.
fn or<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    options: Local<'s>,
    key: Nm,
    other: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = at(cx, h, options, key)?;
    Ok(if cx.to_boolean(v) { v } else { other })
}

pub(super) fn init<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    given: Local<'s>,
) -> JsResult<()> {
    let emitter = h.item(cx, It::Emitter);
    cx.call(emitter, this, &[])?;
    let own = cx.new_object_with_proto(Local::null());
    copy_into(cx, own, given)?;
    let options: Local<'s> = own.into();
    put(cx, h, this, Nm::Options, options)?;
    let v = or(cx, h, options, Nm::DefaultPort, Local::int32(80))?;
    put(cx, h, this, Nm::DefaultPort, v)?;
    let http = cx.key("http:").value();
    let v = or(cx, h, options, Nm::Protocol, http)?;
    put(cx, h, this, Nm::Protocol, v)?;
    if at(cx, h, options, Nm::NoDelay)?.is_undefined() {
        put(cx, h, options, Nm::NoDelay, Local::boolean(true))?;
    }
    // (node:net must not take the path of a request for that of a local socket)
    put(cx, h, options, Nm::Path, Local::null())?;
    for name in [Nm::Requests, Nm::Sockets, Nm::FreeSockets] {
        let map = cx.new_object_with_proto(Local::null());
        put(cx, h, this, name, map)?;
    }
    let class = h.item(cx, It::Agent);
    let most = at(cx, h, class, Nm::DefaultMaxSockets)?;
    let lifo = cx.key("lifo").value();
    for (name, other) in [
        (Nm::KeepAliveMsecs, Local::int32(1000)),
        (Nm::KeepAlive, Local::boolean(false)),
        (Nm::MaxSockets, most),
        (Nm::MaxFreeSockets, Local::int32(256)),
        (Nm::Scheduling, lifo),
    ] {
        let v = or(cx, h, options, name, other)?;
        put(cx, h, this, name, v)?;
    }
    let v = at(cx, h, options, Nm::MaxTotalSockets)?;
    put(cx, h, this, Nm::MaxTotalSockets, v)?;
    put(cx, h, this, Nm::TotalSocketCount, Local::int32(0))?;
    let buffer = at(cx, h, options, Nm::TimeoutBuffer)?;
    let buffer = match buffer.as_number() {
        Some(n) if n >= 0.0 && n.is_finite() => buffer,
        _ => Local::int32(1000),
    };
    put(cx, h, this, Nm::TimeoutBuffer, buffer)?;
    let env = at(cx, h, options, Nm::ProxyEnv)?;
    if env.is_object() && !env.is_callable() {
        let protocol = at(cx, h, this, Nm::Protocol)?;
        let config = proxy::config_of(cx, h, env, protocol)?;
        put(cx, h, this, It::KProxyConfig, config)?;
    }
    let scheduling = at(cx, h, this, Nm::Scheduling)?;
    let words = ["fifo", "lifo"].map(|w| cx.key(w).value());
    if !words.iter().any(|w| cx.is_strictly_equal(scheduling, *w)) {
        let allowed = cx.create_array_from_list(&words)?;
        validate::one_of(cx, scheduling, "scheduling".into(), allowed)?;
    }
    let total = at(cx, h, this, Nm::MaxTotalSockets)?;
    if total.is_undefined() {
        put(
            cx,
            h,
            this,
            Nm::MaxTotalSockets,
            Local::number(f64::INFINITY),
        )?;
    } else {
        validate::number(cx, total, "maxTotalSockets".into(), Some(1.0), None)?;
    }
    let f = closure(cx, h, on_agent_free, ("", 2), &[this]);
    on(cx, h, this, Nm::Free, f)?;
    // (no 'keylog' of a socket before somebody listens)
    let f = listener(cx, h, It::EnableKeylog)?;
    on(cx, h, this, Nm::NewListener, f)
}

fn enable_keylog_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let keylog = h.item(cx, Nm::Keylog);
    if !cx.is_strictly_equal(args.get(0), keylog) {
        return Ok(Local::undefined());
    }
    let f = listener(cx, h, It::EnableKeylog)?;
    off(cx, h, this, Nm::NewListener, f)?;
    let f = closure(cx, h, on_keylog, ("onkeylog", 1), &[this]);
    put(cx, h, this, It::KOnKeylog, f)?;
    for name in [Nm::FreeSockets, Nm::Sockets] {
        each_socket(cx, h, this, name, |cx, socket| {
            on(cx, h, socket, Nm::Keylog, f)
        })?;
    }
    Ok(Local::undefined())
}

fn on_keylog<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let agent = state.item(cx, 1u64);
    emit(cx, h, agent, Nm::Keylog, &[args.get(0), this])?;
    Ok(Local::undefined())
}

/// Runs `f` for each socket of each list of `this[name]`.
fn each_socket<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    name: Nm,
    mut f: impl FnMut(&mut Cx<'s>, Local<'s>) -> JsResult<()>,
) -> JsResult<()> {
    let map = at(cx, h, this, name)?;
    let map = cx.to_object(map)?;
    let keys = keys_of(cx, map)?;
    for i in 0..length(cx, keys.into())? {
        let key = super::incoming::nth(cx, keys.into(), i)?;
        let key = cx.to_property_key(key)?;
        let list = cx.get(map, key)?;
        let mut n = 0;
        // (`f` can change the list: the loop reads its length each time)
        while n < length(cx, list)? {
            let socket = super::incoming::nth(cx, list, n)?;
            f(cx, socket)?;
            n += 1;
        }
    }
    Ok(())
}

// ---- the lists --------------------------------------------------------------------------------------------------

/// `map[name]`, a list.
fn list_of<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    map: Nm,
    name: Local<'s>,
) -> JsResult<(Local<'s>, Local<'s>)> {
    let map = at(cx, h, this, map)?;
    let key = cx.to_property_key(name)?;
    Ok((map, cx.get_v(map, key)?))
}

/// `map[name] ||= []`.
fn own_list<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    map: Nm,
    name: Local<'s>,
) -> JsResult<Local<'s>> {
    let (map, list) = list_of(cx, h, this, map, name)?;
    if cx.to_boolean(list) {
        return Ok(list);
    }
    let made: Local<'s> = cx.new_array().into();
    let key = cx.to_property_key(name)?;
    cx.put(map, key, made)?;
    Ok(made)
}

/// `delete map[name]`.
fn drop_list<'s>(cx: &mut Cx<'s>, map: Local<'s>, name: Local<'s>) -> JsResult<()> {
    if let Some(map) = map.as_object() {
        let key = cx.to_property_key(name)?;
        cx.delete(map, key)?;
    }
    Ok(())
}

/// `list.push(v)`.
fn push<'s>(cx: &mut Cx<'s>, h: H<'s>, list: Local<'s>, v: Local<'s>) -> JsResult<()> {
    match cx.array_length(list).zip(list.as_object()) {
        Some((n, list)) => cx.set_index(list, n, v, true).map(|_| ()),
        None => send(cx, h, list, Nm::Push, &[v]).map(|_| ()),
    }
}

/// `list.shift()`, or `list.pop()` with `is_last`.
fn take<'s>(cx: &mut Cx<'s>, h: H<'s>, list: Local<'s>, is_last: bool) -> JsResult<Local<'s>> {
    let n = cx.array_length(list);
    if (is_last || n == Some(1))
        && n.is_some_and(|n| n > 0)
        && let Some(o) = list.as_object()
        && let Some(v) = cx.dense_pop(o)
    {
        return Ok(v);
    }
    let name = if is_last { Nm::Pop } else { Nm::Shift };
    send(cx, h, list, name, &[])
}

/// Takes `socket` out of `this[map][name]`; a list with nothing left goes.
fn drop_socket<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    (map, name): (Nm, Local<'s>),
    socket: Local<'s>,
) -> JsResult<()> {
    let (map, list) = list_of(cx, h, this, map, name)?;
    if !cx.to_boolean(list) {
        return Ok(());
    }
    let len = length(cx, list)?;
    for i in 0..len {
        if !super::incoming::nth(cx, list, i)?.is_same_bits(&socket) {
            continue;
        }
        if i + 1 == len {
            take(cx, h, list, true)?;
        } else {
            let at = Local::number(i as f64);
            send(cx, h, list, Nm::Splice, &[at, Local::int32(1)])?;
        }
        break;
    }
    if length(cx, list)? == 0 && len > 0 {
        drop_list(cx, map, name)?;
    }
    Ok(())
}

/// `this[map][name]?.length`.
fn count_of<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    map: Nm,
    name: Local<'s>,
) -> JsResult<u64> {
    let (_, list) = list_of(cx, h, this, map, name)?;
    length(cx, list)
}

// ---- the name of a pool -----------------------------------------------------------------------------------------

/// `this.getName(options)`.
fn name_of<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = at(cx, h, this, Nm::GetName)?;
    if cx.runs_host(f, get_name) {
        return pool_name(cx, h, options);
    }
    send_to(cx, f, this, Nm::GetName, &[options])
}

fn get_name_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let mut options = args.get(0);
    if options.is_undefined() {
        options = cx.new_object().into();
    }
    pool_name(cx, h, options)
}

/// `'host:port:localAddress'`, with `:family` and `:socketPath` if they are there.
pub(super) fn pool_name<'s>(cx: &mut Cx<'s>, h: H<'s>, options: Local<'s>) -> JsResult<Local<'s>> {
    let mut host = at(cx, h, options, Nm::Host)?;
    if !cx.to_boolean(host) {
        host = cx.key("localhost").value();
    }
    let port = at(cx, h, options, Nm::Port)?;
    let address = at(cx, h, options, Nm::LocalAddress)?;
    let family = at(cx, h, options, Nm::Family)?;
    let path = at(cx, h, options, Nm::SocketPath)?;
    let has_address = cx.to_boolean(address);
    let has_family = matches!(family.as_number(), Some(n) if n == 4.0 || n == 6.0);
    let has_path = cx.to_boolean(path);
    // The requests of a program often go to one place: the last name is kept.
    let is_plain = !has_address && !has_family && !has_path && host.is_string();
    let last = Data::from(h.item(cx, It::PoolName));
    if is_plain
        && let Some(last) = last
        && last.item(cx, 1u64).is_same_bits(&port)
        && {
            let known = last.item(cx, 0u64);
            cx.is_strictly_equal(known, host)
        }
    {
        return Ok(last.item(cx, 2u64));
    }
    let colon = cx.new_string(":")?;
    let mut name = cx.to_string(host)?;
    // (the port and the local address have their colon always)
    for (has_colon, is_there, v) in [
        (true, cx.to_boolean(port), port),
        (true, has_address, address),
        (has_family, has_family, family),
        (has_path, has_path, path),
    ] {
        name = match (has_colon, is_there) {
            (false, _) => name,
            (true, false) => cx.concat_all(&[name, colon])?,
            (true, true) => {
                let v = cx.to_string(v)?;
                cx.concat_all(&[name, colon, v])?
            }
        };
    }
    // (as a key of an object: one string for each name)
    let name = cx.to_property_key(name)?.value();
    if is_plain {
        let last = cx.new_record(&[host, port, name]);
        h.put(cx, It::PoolName, last)?;
    }
    Ok(name)
}

/// `normalizeServerName(options, req)`: the name for TLS is that of the header Host, and none for an address.
fn server_name<'s>(cx: &mut Cx<'s>, h: H<'s>, options: Local<'s>, req: Local<'s>) -> JsResult<()> {
    let have = at(cx, h, options, Nm::Servername)?;
    if have.is_string() || cx.to_boolean(have) {
        return Ok(());
    }
    let mut name = at(cx, h, options, Nm::Host)?;
    let host = header(cx, h, req, "host")?;
    if cx.to_boolean(host) {
        validate::string(cx, host, "options.headers.host".into())?;
        if let Some(host) = host.as_string() {
            let (from, to) = with_text(cx, host, |t| match t {
                JsStr::Latin1(t) => name_part(t.len(), |i| t.get(i).copied().map(u16::from)),
                JsStr::Utf16(t) => name_part(t.len(), |i| t.get(i).copied()),
            })?;
            name = cx.substring(host, from, to)?.into();
        }
    }
    if net::version_of(cx, name)? != 0 {
        name = cx.new_string("")?.into();
    }
    put(cx, h, options, Nm::Servername, name)
}

/// The range of the name in a Host of `len` units: `abc:123` and `[::1]:123`.
fn name_part(len: usize, at: impl Fn(usize) -> Option<u16>) -> (usize, usize) {
    let find = |c: u8| (0..len).find(|&i| at(i) == Some(u16::from(c)));
    if at(0) == Some(u16::from(b'[')) {
        return find(b']').map_or((0, len), |end| (1, end));
    }
    (0, find(b':').unwrap_or(len))
}

// ---- addRequest -------------------------------------------------------------------------------------------------

/// `agent.addRequest(req, options)` of a new request. `options` is not seen by a program: it can be changed.
pub(super) fn start<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    req: Local<'s>,
    own: Local<'s, JsObject>,
) -> JsResult<()> {
    let f = at(cx, h, this, Nm::AddRequest)?;
    if cx.runs_host(f, add_request) {
        return add(cx, h, this, req, own);
    }
    send_to(cx, f, this, Nm::AddRequest, &[req, own.into()])?;
    Ok(())
}

fn add_request_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (req, options) = (args.get(0), args.get(1));
    let own = cx.new_object_with_proto(Local::null());
    if options.is_string() {
        // (the old form: `addRequest(req, host, port, localAddress)`)
        put(cx, h, own.into(), Nm::Host, options)?;
        put(cx, h, own.into(), Nm::Port, args.get(2))?;
        put(cx, h, own.into(), Nm::LocalAddress, args.get(3))?;
    } else {
        copy_into(cx, own, options)?;
    }
    add(cx, h, this, req, own)?;
    Ok(Local::undefined())
}

/// `options = { ...options, ...this.options }`: what the agent says wins.
fn merge<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    own: Local<'s, JsObject>,
    req: Local<'s>,
) -> JsResult<()> {
    let of_agent = at(cx, h, this, Nm::Options)?;
    copy_into(cx, own, of_agent)?;
    let options = own.into();
    let path = at(cx, h, options, Nm::SocketPath)?;
    if cx.to_boolean(path) {
        put(cx, h, options, Nm::Path, path)?;
    }
    server_name(cx, h, options, req)
}

/// `hasPendingRead(socket)`: the system has bytes, the end or an error that no event told yet.
fn has_pending<'s>(cx: &mut Cx<'s>, h: H<'s>, socket: Local<'s>) -> JsResult<bool> {
    if is_on(cx, h, socket, Nm::Connecting)? {
        return Ok(false);
    }
    let handle = at(cx, h, socket, Nm::Handle_)?;
    let f = at_if(cx, h, handle, Nm::HasPendingRead)?;
    Ok(f.is_callable() && cx.call(f, handle, &[])?.as_bool() == Some(true))
}

/// A socket of the pool `name` that a request can use, or undefined.
fn free_one<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    name: Local<'s>,
) -> JsResult<(Local<'s>, u64)> {
    let (map, list) = list_of(cx, h, this, Nm::FreeSockets, name)?;
    if !cx.to_boolean(list) {
        return Ok((Local::undefined(), 0));
    }
    while length(cx, list)? > 0 {
        let first = super::incoming::nth(cx, list, 0)?;
        if !is_on(cx, h, first, Nm::Destroyed)? {
            break;
        }
        take(cx, h, list, false)?;
    }
    let fifo = cx.key("fifo").value();
    let next = |cx: &mut Cx<'s>| -> JsResult<Local<'s>> {
        let scheduling = at(cx, h, this, Nm::Scheduling)?;
        let is_last = !cx.is_strictly_equal(scheduling, fifo);
        take(cx, h, list, is_last)
    };
    let mut socket = next(cx)?;
    while cx.to_boolean(socket) && has_pending(cx, h, socket)? {
        // What waits there would be read as the response of this request.
        send(cx, h, socket, Nm::Destroy, &[])?;
        socket = next(cx)?;
    }
    let left = length(cx, list)?;
    if left == 0 {
        drop_list(cx, map, name)?;
    }
    Ok((socket, left))
}

fn add<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    req: Local<'s>,
    own: Local<'s, JsObject>,
) -> JsResult<()> {
    let options: Local<'s> = own.into();
    merge(cx, h, this, own, req)?;
    let name = name_of(cx, h, this, options)?;
    own_list(cx, h, this, Nm::Sockets, name)?;
    let (socket, free) = free_one(cx, h, this, name)?;
    let used = free + count_of(cx, h, this, Nm::Sockets, name)?;

    if cx.to_boolean(socket) {
        let mark = at(cx, h, options, Nm::HighWaterMark)?;
        if !mark.is_undefined_or_null() {
            let has = at(cx, h, socket, Nm::WritableHighWaterMark)?;
            if !cx.is_strictly_equal(has, mark) {
                let state = at(cx, h, socket, Nm::WritableState_)?;
                put(cx, h, state, Nm::HighWaterMark, mark)?;
            }
        }
        reset_context(cx, h, socket)?;
        send(cx, h, this, Nm::ReuseSocket, &[socket, req])?;
        set_request_socket(cx, h, this, req, socket)?;
        let list = own_list(cx, h, this, Nm::Sockets, name)?;
        return push(cx, h, list, socket);
    }
    if (used as f64) < number_at(cx, h, this, Nm::MaxSockets)?
        && number_at(cx, h, this, Nm::TotalSocketCount)?
            < number_at(cx, h, this, Nm::MaxTotalSockets)?
    {
        let done = closure(cx, h, on_new_socket, ("", 2), &[this, req]);
        return make_socket(cx, h, this, (req, own), done);
    }
    // Over the limit: the request waits, with what `removeSocket` needs for a socket of another place.
    let list = own_list(cx, h, this, Nm::Requests, name)?;
    put(cx, h, req, It::KRequestOptions, options)?;
    let kept = scope::keep(cx, "QueuedRequest", Local::undefined())?;
    put(cx, h, req, It::KRequestResource, kept)?;
    push(cx, h, list, req)
}

/// `handleSocketAfterProxy(err, req)`: a tunnel that failed (made by a `createConnection` of the program).
fn after_proxy<'s>(cx: &mut Cx<'s>, h: H<'s>, err: Local<'s>, req: Local<'s>) -> JsResult<()> {
    if !super::client::has_code(cx, err, b"ERR_PROXY_TUNNEL")? {
        return Ok(());
    }
    let timed_out = read(cx, err, "proxyTunnelTimeout")?;
    if cx.to_boolean(timed_out) {
        emit(cx, h, req, Nm::Timeout, &[])?;
    }
    emit(cx, h, req, Nm::Error, &[err])?;
    Ok(())
}

/// The callback of `createSocket` for a request that did not wait.
fn on_new_socket<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let (agent, req) = (state.item(cx, 1u64), state.item(cx, 2u64));
    let (err, socket) = (args.get(0), args.get(1));
    if cx.to_boolean(err) {
        after_proxy(cx, h, err, req)?;
        give_socket(cx, h, req, socket, err)?;
    } else {
        set_request_socket(cx, h, agent, req, socket)?;
    }
    Ok(Local::undefined())
}

/// `setRequestSocket(agent, req, socket)`.
fn set_request_socket<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    agent: Local<'s>,
    req: Local<'s>,
    socket: Local<'s>,
) -> JsResult<()> {
    give_socket(cx, h, req, socket, Local::undefined())?;
    let timeout = at(cx, h, req, Nm::Timeout)?;
    if timeout.is_undefined() {
        return Ok(());
    }
    let options = at(cx, h, agent, Nm::Options)?;
    let of_agent = or(cx, h, options, Nm::Timeout, Local::int32(0))?;
    if !cx.is_strictly_equal(timeout, of_agent) {
        send(cx, h, socket, Nm::SetTimeout, &[timeout])?;
    }
    Ok(())
}

/// `asyncResetHandle(socket)`: from now on the events of the socket belong to the context of the next request.
fn reset_context<'s>(cx: &mut Cx<'s>, h: H<'s>, socket: Local<'s>) -> JsResult<()> {
    let handle = at(cx, h, socket, Nm::Handle_)?;
    let f = at_if(cx, h, handle, Nm::AsyncReset)?;
    if f.is_callable() {
        // (node: `new ReusedHandle(type, handle)`)
        let resource = cx.new_object();
        define(cx, resource, "handle", handle)?;
        cx.call(f, handle, &[resource.into()])?;
    }
    Ok(())
}

// ---- createSocket -----------------------------------------------------------------------------------------------

fn create_socket_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let own = cx.new_object_with_proto(Local::null());
    copy_into(cx, own, args.get(1))?;
    create(cx, h, this, (args.get(0), own), args.get(2))?;
    Ok(Local::undefined())
}

/// `this.createSocket(req, options, done)`; `options` is not seen by a program.
fn make_socket<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    (req, own): (Local<'s>, Local<'s, JsObject>),
    done: Local<'s>,
) -> JsResult<()> {
    let f = at(cx, h, this, Nm::CreateSocket)?;
    if cx.runs_host(f, create_socket) {
        return create(cx, h, this, (req, own), done);
    }
    send_to(cx, f, this, Nm::CreateSocket, &[req, own.into(), done])?;
    Ok(())
}

fn create<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    (req, own): (Local<'s>, Local<'s, JsObject>),
    done: Local<'s>,
) -> JsResult<()> {
    let options: Local<'s> = own.into();
    merge(cx, h, this, own, req)?;
    let mut timeout = at(cx, h, req, Nm::Timeout)?;
    if !cx.to_boolean(timeout) {
        let of_agent = at(cx, h, this, Nm::Options)?;
        timeout = at(cx, h, of_agent, Nm::Timeout)?;
    }
    if cx.to_boolean(timeout) {
        put(cx, h, options, Nm::Timeout, timeout)?;
    }
    let name = name_of(cx, h, this, options)?;
    put(cx, h, options, Nm::AgentKey_, name)?;
    put(cx, h, options, Nm::Encoding, Local::null())?;
    let state = [this, options, done, name, Local::boolean(false)];
    let created = closure(cx, h, on_create, ("", 0), &state);
    let keeps = at(cx, h, this, Nm::KeepAlive)?;
    if cx.to_boolean(keeps) {
        put(cx, h, options, Nm::KeepAlive, keeps)?;
        let delay = at(cx, h, this, Nm::KeepAliveMsecs)?;
        put(cx, h, options, Nm::KeepAliveDelay, delay)?;
    }
    let socket = send(cx, h, this, Nm::CreateConnection, &[options, created])?;
    if cx.to_boolean(socket) && !is_on(cx, h, socket, It::KWaitForTunnel)? {
        cx.call(created, Local::undefined(), &[Local::null(), socket])?;
    }
    Ok(())
}

/// `once((err, socket) => ..)`: the socket of `createConnection` is there. It is also a listener of 'connect', which
/// comes later and changes nothing.
fn on_create<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    if state.item(cx, 5u64).as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    state.put(cx, 5u64, Local::boolean(true))?;
    let [this, options, done, name] = [1u64, 2, 3, 4].map(|i| state.item(cx, i));
    let (err, socket) = (args.get(0), args.get(1));
    if cx.to_boolean(err) {
        return call(cx, done, &[err]);
    }
    let list = own_list(cx, h, this, Nm::Sockets, name)?;
    push(cx, h, list, socket)?;
    add_total(cx, h, this, 1.0)?;
    install_listeners(cx, h, this, (socket, options))?;
    call(cx, done, &[Local::null(), socket])
}

/// `this.totalSocketCount += n`.
fn add_total<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, n: f64) -> JsResult<()> {
    let count = number_at(cx, h, this, Nm::TotalSocketCount)?;
    put(cx, h, this, Nm::TotalSocketCount, Local::number(count + n))
}

fn create_connection_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let module = net_module(cx, h)?;
    let config = at(cx, h, this, It::KProxyConfig)?;
    if config.is_object()
        && let Some((is_tls, to)) = proxy::connection(cx, h, config, &args)?
    {
        if is_tls {
            let (k, none, [options, done]) = (keep_of(cx, h)?, Local::undefined(), to);
            return super::super::tls::connect(cx, k, [options, done, none, none], 2);
        }
        return send(cx, h, module, Nm::Connect, &to);
    }
    let f = at(cx, h, module, Nm::CreateConnection)?;
    cx.call_args(f, module, args.rest(0))
}

// ---- the listeners of a socket ----------------------------------------------------------------------------------

/// The items of the record that the four listeners of a socket share.
#[repr(u64)]
#[derive(Clone, Copy)]
enum Of {
    Agent = 1,
    Socket,
    Options,
    Free,
    Close,
    Timeout,
    Remove,
}

fn install_listeners<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    agent: Local<'s>,
    (socket, options): (Local<'s>, Local<'s>),
) -> JsResult<()> {
    let none = Local::undefined();
    let record = cx.new_record(&[h.value(), agent, socket, options, none, none, none, none]);
    let rows: [(Nm, Of, &'static str, u32, HostFn); 4] = [
        (Nm::Free, Of::Free, "onFree", 0, on_free),
        (Nm::Close, Of::Close, "onClose", 1, on_close),
        (Nm::Timeout, Of::Timeout, "onTimeout", 0, on_timeout),
        (Nm::AgentRemove, Of::Remove, "onRemove", 0, on_remove),
    ];
    let Some(state) = Data::from(record.into()) else {
        return Ok(());
    };
    for (event, place, name, length, f) in rows {
        let f: Local<'s> = cx.new_builtin_closure(f, name, length, record).into();
        state.put(cx, place as u64, f)?;
        on(cx, h, socket, event, f)?;
    }
    let keylog = at(cx, h, agent, It::KOnKeylog)?;
    if cx.to_boolean(keylog) {
        on(cx, h, socket, Nm::Keylog, keylog)?;
    }
    Ok(())
}

fn on_free<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let [agent, socket, options] =
        [Of::Agent, Of::Socket, Of::Options].map(|i| state.item(cx, i as u64));
    emit(cx, h, agent, Nm::Free, &[socket, options])?;
    Ok(Local::undefined())
}

/// The agent does not know the socket any more.
fn forget<'s>(cx: &mut Cx<'s>, h: H<'s>, state: Data<'s>) -> JsResult<()> {
    let [agent, socket, options] =
        [Of::Agent, Of::Socket, Of::Options].map(|i| state.item(cx, i as u64));
    add_total(cx, h, agent, -1.0)?;
    remove_socket_of(cx, h, agent, socket, options)
}

/// Each error of a socket ends with 'close' too: here a socket leaves the agent.
fn on_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    forget(cx, h, state)?;
    Ok(Local::undefined())
}

/// Nothing came for the time of `keepSocketAlive`: a socket that nobody uses goes.
fn on_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let agent = state.item(cx, Of::Agent as u64);
    let socket = state.item(cx, Of::Socket as u64);
    let mut is_free = false;
    each_socket(cx, h, agent, Nm::FreeSockets, |_, v| {
        is_free |= v.is_same_bits(&socket);
        Ok(())
    })?;
    if is_free {
        return send(cx, h, socket, Nm::Destroy, &[]);
    }
    Ok(Local::undefined())
}

/// 'agentRemove': the socket is not one of HTTP any more (an upgrade).
fn on_remove<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    forget(cx, h, state)?;
    let socket = state.item(cx, Of::Socket as u64);
    for (event, place) in [
        (Nm::Close, Of::Close),
        (Nm::Free, Of::Free),
        (Nm::Timeout, Of::Timeout),
        (Nm::AgentRemove, Of::Remove),
    ] {
        let f = state.item(cx, place as u64);
        off(cx, h, socket, event, f)?;
    }
    Ok(Local::undefined())
}

// ---- a socket is free -------------------------------------------------------------------------------------------

/// The listener of the agent for its 'free'.
fn on_agent_free<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let this = state.item(cx, 1u64);
    let (socket, options) = (args.get(0), args.get(1));
    let name = name_of(cx, h, this, options)?;
    let is_kept = is_on(cx, h, socket, Nm::Writable)? && {
        let (_, requests) = list_of(cx, h, this, Nm::Requests, name)?;
        if length(cx, requests)? > 0 {
            !has_pending(cx, h, socket)? && {
                next_request(cx, h, this, (name, requests), socket)?;
                true
            }
        } else {
            keep(cx, h, this, (name, options), socket)?
        }
    };
    if !is_kept {
        // (with a request that waits: 'close' makes a new socket for it)
        send(cx, h, socket, Nm::Destroy, &[])?;
    }
    Ok(Local::undefined())
}

/// The first request of the queue gets `socket`, in the context of its `addRequest`.
fn next_request<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    (name, requests): (Local<'s>, Local<'s>),
    socket: Local<'s>,
) -> JsResult<()> {
    let req = take(cx, h, requests, false)?;
    let kept = at(cx, h, req, It::KRequestResource)?;
    if cx.to_boolean(kept) {
        scope::run(cx, kept, |cx| {
            reset_context(cx, h, socket)?;
            set_request_socket(cx, h, this, req, socket)
        })?;
        put(cx, h, req, It::KRequestResource, Local::null())?;
        scope::over(cx, kept);
    } else {
        set_request_socket(cx, h, this, req, socket)?;
    }
    if length(cx, requests)? == 0 {
        let map = at(cx, h, this, Nm::Requests)?;
        drop_list(cx, map, name)?;
    }
    Ok(())
}

/// Nobody waits: the socket goes to the free ones, if the limits allow it.
fn keep<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    (name, options): (Local<'s>, Local<'s>),
    socket: Local<'s>,
) -> JsResult<bool> {
    let req = at(cx, h, socket, Nm::HttpMessage_)?;
    if !cx.to_boolean(req)
        || !is_on(cx, h, req, Nm::ShouldKeepAlive)?
        || !is_on(cx, h, this, Nm::KeepAlive)?
    {
        return Ok(false);
    }
    let (map, mut free) = list_of(cx, h, this, Nm::FreeSockets, name)?;
    if !cx.to_boolean(free) {
        free = cx.new_array().into();
    }
    let count = length(cx, free)?;
    let all = count + count_of(cx, h, this, Nm::Sockets, name)?;
    let is_over = number_at(cx, h, this, Nm::TotalSocketCount)?
        > number_at(cx, h, this, Nm::MaxTotalSockets)?
        || all as f64 > number_at(cx, h, this, Nm::MaxSockets)?
        || count as f64 >= number_at(cx, h, this, Nm::MaxFreeSockets)?;
    if is_over {
        return Ok(false);
    }
    let stays = send(cx, h, this, Nm::KeepSocketAlive, &[socket])?;
    if !cx.to_boolean(stays) {
        return Ok(false);
    }
    let key = cx.to_property_key(name)?;
    cx.put(map, key, free)?;
    put(cx, h, socket, Nm::HttpMessage_, Local::null())?;
    remove_socket_of(cx, h, this, socket, options)?;
    let f = listener(cx, h, It::FreeSocketError)?;
    once(cx, h, socket, Nm::Error, f)?;
    guard(cx, h, socket)?;
    push(cx, h, free, socket)?;
    Ok(true)
}

fn free_socket_error_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    send(cx, h, this, Nm::Destroy, &[])?;
    emit(cx, h, this, Nm::AgentRemove, &[])?;
    Ok(Local::undefined())
}

/// `installFreeSocketDataGuard(socket)`: bytes that come while nobody uses the socket are not the response to the
/// next request, so the socket goes.
fn guard<'s>(cx: &mut Cx<'s>, h: H<'s>, socket: Local<'s>) -> JsResult<()> {
    if number_at(cx, h, socket, Nm::ReadableLength)? > 0.0 {
        send(cx, h, socket, Nm::Destroy, &[])?;
        return Ok(());
    }
    if is_on(cx, h, socket, Nm::Connecting)? {
        let f = closure(cx, h, guard_later, ("onConnect", 0), &[socket]);
        put(cx, h, socket, It::KFreeGuard, f)?;
        return once(cx, h, socket, Nm::Connect, f);
    }
    let handle = at(cx, h, socket, Nm::Handle_)?;
    if !cx.to_boolean(handle) {
        return Ok(());
    }
    let before = at(cx, h, handle, Nm::Onread)?;
    let f = closure(
        cx,
        h,
        free_guard,
        ("freeSocketOnReadGuard", 0),
        &[socket, before],
    );
    put(cx, h, handle, Nm::Onread, f)?;
    if !is_on(cx, h, handle, Nm::Reading)? {
        put(cx, h, handle, Nm::Reading, Local::boolean(true))?;
        let status = send(cx, h, handle, Nm::ReadStart, &[])?;
        if cx.to_boolean(status) {
            send(cx, h, socket, Nm::Destroy, &[])?;
        }
    }
    Ok(())
}

fn guard_later<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let socket = state.item(cx, 1u64);
    put(cx, h, socket, It::KFreeGuard, Local::null())?;
    guard(cx, h, socket)?;
    Ok(Local::undefined())
}

/// `handle.onread` of a free socket: bytes, or the end.
fn free_guard<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let socket = state.item(cx, 1u64);
    send(cx, h, socket, Nm::Destroy, &[])?;
    Ok(Local::undefined())
}

/// `removeFreeSocketDataGuard(socket)`.
fn unguard<'s>(cx: &mut Cx<'s>, h: H<'s>, socket: Local<'s>) -> JsResult<()> {
    let f = at(cx, h, socket, It::KFreeGuard)?;
    if cx.to_boolean(f) {
        off(cx, h, socket, Nm::Connect, f)?;
        put(cx, h, socket, It::KFreeGuard, Local::null())?;
    }
    let handle = at(cx, h, socket, Nm::Handle_)?;
    let f = at_if(cx, h, handle, Nm::Onread)?;
    if cx.runs_host(f, free_guard)
        && let Some(state) = f.as_function().map(|f| cx.closure_data(f))
        && let Some(state) = Data::from(state)
    {
        let before = state.item(cx, 2u64);
        put(cx, h, handle, Nm::Onread, before)?;
    }
    Ok(())
}

// ---- removeSocket, keepSocketAlive, reuseSocket, destroy --------------------------------------------------------

fn remove_socket_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    remove(cx, h, this, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

/// `this.removeSocket(socket, options)`.
fn remove_socket_of<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    socket: Local<'s>,
    options: Local<'s>,
) -> JsResult<()> {
    let f = at(cx, h, this, Nm::RemoveSocket)?;
    if cx.runs_host(f, remove_socket) {
        return remove(cx, h, this, socket, options);
    }
    send_to(cx, f, this, Nm::RemoveSocket, &[socket, options])?;
    Ok(())
}

fn remove<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    socket: Local<'s>,
    mut options: Local<'s>,
) -> JsResult<()> {
    let name = name_of(cx, h, this, options)?;
    let is_over = !is_on(cx, h, socket, Nm::Writable)?;
    drop_socket(cx, h, this, (Nm::Sockets, name), socket)?;
    if is_over {
        drop_socket(cx, h, this, (Nm::FreeSockets, name), socket)?;
    }
    // There is room for one more socket now: for this place first, else for another one.
    let (map, waiting) = list_of(cx, h, this, Nm::Requests, name)?;
    let mut req = Local::undefined();
    if length(cx, waiting)? > 0 {
        req = super::incoming::nth(cx, waiting, 0)?;
    } else {
        let map = cx.to_object(map)?;
        let keys = keys_of(cx, map)?;
        if length(cx, keys.into())? > 0 {
            let other = super::incoming::nth(cx, keys.into(), 0)?;
            if count_of(cx, h, this, Nm::Sockets, other)? == 0 {
                let (_, list) = list_of(cx, h, this, Nm::Requests, other)?;
                req = super::incoming::nth(cx, list, 0)?;
                options = at(cx, h, req, It::KRequestOptions)?;
            }
        }
    }
    if !cx.to_boolean(req) || !cx.to_boolean(options) {
        return Ok(());
    }
    put(cx, h, req, It::KRequestOptions, Local::undefined())?;
    let done = closure(cx, h, on_later_socket, ("", 2), &[req]);
    // (these options can be those of the listeners of `socket`: a copy)
    let own = cx.new_object_with_proto(Local::null());
    copy_into(cx, own, options)?;
    make_socket(cx, h, this, (req, own), done)
}

/// The callback of `createSocket` for a request that waited: 'free' gives it the socket.
fn on_later_socket<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let req = state.item(cx, 1u64);
    let (err, socket) = (args.get(0), args.get(1));
    if cx.to_boolean(err) {
        after_proxy(cx, h, err, req)?;
        give_socket(cx, h, req, Local::null(), err)?;
    } else {
        emit(cx, h, socket, Nm::Free, &[])?;
    }
    Ok(Local::undefined())
}

/// The number of `timeout=<number>` at the start of a header Keep-Alive.
fn hint_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<f64>> {
    let text: Local<'s, JsString> = cx.to_string(v)?;
    with_text(cx, text, |t| {
        let JsStr::Latin1(t) = t else {
            return None;
        };
        let digits = t.strip_prefix(b"timeout=".as_slice())?;
        let n = digits.iter().take_while(|b| b.is_ascii_digit()).count();
        let digits = std::str::from_utf8(digits.get(..n)?).ok()?;
        digits.parse::<f64>().ok()
    })
}

pub(super) fn keep_socket_alive_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let socket = args.get(0);
    let delay = at(cx, h, this, Nm::KeepAliveMsecs)?;
    send(
        cx,
        h,
        socket,
        Nm::SetKeepAlive,
        &[Local::boolean(true), delay],
    )?;
    send(cx, h, socket, Nm::Unref, &[])?;
    let options = at(cx, h, this, Nm::Options)?;
    let mut timeout = or(cx, h, options, Nm::Timeout, Local::int32(0))?;
    let mut stays = true;
    let message = at(cx, h, socket, Nm::HttpMessage_)?;
    let res = at_if(cx, h, message, Nm::Res)?;
    if cx.to_boolean(res) {
        let headers = at(cx, h, res, Nm::Headers)?;
        let hint = read(cx, headers, "keep-alive")?;
        if cx.to_boolean(hint)
            && let Some(seconds) = hint_of(cx, hint)?
        {
            // Our timer ends before that of the server: else a request can meet the close.
            let ms = seconds * 1000.0 - number_at(cx, h, this, Nm::TimeoutBuffer)?;
            if ms > 0.0 {
                if ms < cx.to_number(timeout)? {
                    timeout = Local::number(ms);
                }
            } else {
                // (also if the program gave the agent a buffer that is no number)
                stays = false;
            }
        }
    }
    let now = at(cx, h, socket, Nm::Timeout)?;
    if !cx.is_strictly_equal(now, timeout) {
        send(cx, h, socket, Nm::SetTimeout, &[timeout])?;
    }
    Ok(Local::boolean(stays))
}

fn reuse_socket_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (socket, req) = (args.get(0), args.get(1));
    let f = listener(cx, h, It::FreeSocketError)?;
    off(cx, h, socket, Nm::Error, f)?;
    unguard(cx, h, socket)?;
    put(cx, h, req, Nm::ReusedSocket, Local::boolean(true))?;
    send(cx, h, socket, Nm::Ref, &[])?;
    Ok(Local::undefined())
}

fn destroy_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    for name in [Nm::FreeSockets, Nm::Sockets] {
        each_socket(cx, h, this, name, |cx, socket| {
            send(cx, h, socket, Nm::Destroy, &[]).map(|_| ())
        })?;
    }
    Ok(Local::undefined())
}

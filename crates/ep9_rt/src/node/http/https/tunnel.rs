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
// Ported for ep9 from Node.js lib/https.js (v24.22.1).

//! A request of `node:https` through a proxy (`HTTPS_PROXY` of the option `proxyEnv` of an agent):
//!
//! ```text
//!  connect to the proxy ─► CONNECT host:port ─► '200 ..' ─► TLS with the server over the same socket ─► cb(null, tls)
//!                                            ─► another status, the end, an error, a timeout ─► cb(error, socket)
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, JsObject, JsResult, Local};

use super::super::super::errors::{Code, host};
use super::super::super::net;
use super::super::super::tls;
use super::super::client::{copy_into, emit, has_code, net_module, off, on};
use super::super::{
    Data, H, It, Nm, at, bound, define, is_on, keep_of, proxy, put, read, send, text,
};

/// What `getTunnelConfigForProxiedHttps` gives.
pub(super) struct Hop<'s> {
    payload: String,
    max_header: u64,
    /// The options of the request behind the tunnel.
    request: Local<'s, JsObject>,
}

/// The plan for a request that goes through the proxy of `agent`.
pub(super) fn of<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    agent: Local<'s>,
    options: Local<'s>,
) -> JsResult<Option<Hop<'s>>> {
    let config = at(cx, h, agent, It::KProxyConfig)?;
    if !config.is_object() {
        return Ok(None);
    }
    let mut protocol = at(cx, h, options, Nm::Protocol)?;
    if !cx.to_boolean(protocol) {
        protocol = at(cx, h, agent, Nm::Protocol)?;
    }
    if cx.to_rust_string(protocol)? != "https:" || !proxy::is_used(cx, h, config, options)? {
        return Ok(None);
    }
    let name = at(cx, h, options, Nm::Host)?;
    let host = cx.to_rust_string(name)?;
    let version = net::ip_version(&host);
    let mut port = at(cx, h, options, Nm::Port)?;
    if !cx.to_boolean(port) {
        port = at(cx, h, agent, Nm::DefaultPort)?;
    }
    let port = cx.to_rust_string(port)?;
    let place = match version {
        6 => format!("[{host}]:{port}"),
        _ => format!("{host}:{port}"),
    };
    if place.contains(['\r', '\n']) {
        return Err(cx.throw_type_error("the host of a request has a line break"));
    }
    let mut payload = format!("CONNECT {place} HTTP/1.1\r\n");
    let auth = read(cx, config, "auth")?;
    if cx.to_boolean(auth) {
        let auth = cx.to_rust_string(auth)?;
        payload.push_str(&format!("proxy-authorization: {auth}\r\n"));
    }
    let most = at(cx, h, agent, Nm::MaxSockets)?;
    if is_on(cx, h, agent, Nm::KeepAlive)? || most.as_number() != Some(f64::INFINITY) {
        payload.push_str("proxy-connection: keep-alive\r\n");
    }
    payload.push_str(&format!("host: {place}\r\n\r\n"));
    let max_header = match at(cx, h, options, Nm::MaxHeaderSize)?.as_number() {
        Some(n) if n > 0.0 => n as u64,
        _ => {
            let rt = super::super::super::shared(cx)?;
            super::super::parser::max_header_size(&rt)
        }
    };
    let request = cx.new_object_with_proto(Local::null());
    let of_options = is_on(cx, h, options, Nm::Servername)?;
    let servername = if of_options || version != 0 {
        Local::undefined()
    } else {
        name
    };
    define(cx, request, "servername", servername)?;
    copy_into(cx, request, options)?;
    Ok(Some(Hop {
        payload,
        max_header,
        request,
    }))
}

/// The items of the record behind all listeners of one tunnel.
#[repr(u64)]
#[derive(Clone, Copy)]
enum Of {
    Agent = 1,
    Callback,
    Request,
    Payload,
    MaxHeader,
    Timeout,
    Socket,
    Inner,
    Bytes,
    IsDone,
    OnError,
    OnTimeout,
    OnEnd,
    OnProxyError,
    OnReadable,
    OnInnerError,
}
const ITEMS: usize = Of::OnInnerError as usize + 1;

fn item<'s>(cx: &mut Cx<'s>, state: Data<'s>, i: Of) -> Local<'s> {
    state.item(cx, i as u64)
}

/// Connects to the proxy. The socket of this call is the one to the proxy: `cb` gets the one of the request.
pub(super) fn open<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    agent: Local<'s>,
    (_, cb): (Local<'s>, Local<'s>),
    plan: Hop<'s>,
) -> JsResult<Local<'s>> {
    let config = at(cx, h, agent, It::KProxyConfig)?;
    let to = read(cx, config, "proxyConnectionOptions")?;
    let own = cx.new_object();
    copy_into(cx, own, to)?;
    let record = cx.new_record(&[Local::undefined(); ITEMS]);
    let state = match Data::from(record.into()) {
        Some(state) => state,
        None => return Err(cx.throw_type_error("ep9_rt: no record for a tunnel")),
    };
    state.put(cx, 0u64, h.value())?;
    let timeout = at(cx, h, plan.request.into(), Nm::Timeout)?;
    let payload = text(cx, &plan.payload)?;
    for (i, v) in [
        (Of::Agent, agent),
        (Of::Callback, cb),
        (Of::Request, plan.request.into()),
        (Of::Payload, payload),
        (Of::MaxHeader, Local::number(plan.max_header as f64)),
        (Of::Timeout, timeout),
    ] {
        state.put(cx, i as u64, v)?;
    }
    for (i, f) in [
        (Of::OnError, on_error as ep9_vm::HostFn),
        (Of::OnTimeout, on_timeout),
        (Of::OnEnd, on_end),
        (Of::OnProxyError, on_proxy_error),
        (Of::OnReadable, on_readable),
        (Of::OnInnerError, on_inner_error),
    ] {
        let f = cx.new_builtin_closure(f, "", 1, record);
        state.put(cx, i as u64, f)?;
    }
    let connected: Local<'s> = cx.new_builtin_closure(on_connected, "", 0, record).into();
    let protocol = read(cx, config, "protocol")?;
    let socket = if cx.to_rust_string(protocol)? == "http:" {
        let module = net_module(cx, h)?;
        send(cx, h, module, Nm::Connect, &[own.into(), connected])?
    } else {
        let (k, none) = (keep_of(cx, h)?, Local::undefined());
        tls::connect(cx, k, [own.into(), connected, none, none], 2)?
    };
    state.put(cx, Of::Socket as u64, socket)?;
    let f = item(cx, state, Of::OnError);
    on(cx, h, socket, Nm::Error, f)?;
    if cx.to_boolean(timeout) {
        let f = item(cx, state, Of::OnTimeout);
        send(cx, h, socket, Nm::SetTimeout, &[timeout, f])?;
    }
    put(cx, h, socket, It::KWaitForTunnel, Local::boolean(true))?;
    Ok(socket)
}

/// `new ERR_PROXY_TUNNEL(message)`.
fn failed<'s>(cx: &mut Cx<'s>, message: &str) -> JsResult<Local<'s>> {
    host::error_of(cx, Code::ProxyTunnel, &[message])
}

/// The tunnel stands, or never will: once.
fn finish<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    state: Data<'s>,
    err: Local<'s>,
    current: Local<'s>,
) -> JsResult<()> {
    if item(cx, state, Of::IsDone).as_bool() == Some(true) {
        return Ok(());
    }
    state.put(cx, Of::IsDone as u64, Local::boolean(true))?;
    let socket = item(cx, state, Of::Socket);
    for (event, f) in [(Nm::Error, Of::OnError), (Nm::Timeout, Of::OnTimeout)] {
        let f = item(cx, state, f);
        off(cx, h, socket, event, f)?;
    }
    // (with a status the connection is good: the request ends it)
    if has_code(cx, err, b"ERR_PROXY_TUNNEL")? {
        let status = read(cx, err, "statusCode")?;
        if !cx.to_boolean(status) {
            send(cx, h, socket, Nm::Destroy, &[])?;
        }
    }
    let cb = item(cx, state, Of::Callback);
    if cb.is_callable() {
        cx.call(cb, Local::undefined(), &[err, current])?;
    }
    Ok(())
}

/// Takes the listeners of the time before the answer away.
fn clean<'s>(cx: &mut Cx<'s>, h: H<'s>, state: Data<'s>) -> JsResult<()> {
    let socket = item(cx, state, Of::Socket);
    for (event, f) in [(Nm::End, Of::OnEnd), (Nm::Error, Of::OnProxyError)] {
        let f = item(cx, state, f);
        off(cx, h, socket, event, f)?;
    }
    let (name, f) = (cx.key("readable").value(), item(cx, state, Of::OnReadable));
    send(cx, h, socket, Nm::RemoveListener, &[name, f])?;
    send(cx, h, socket, Nm::SetTimeout, &[Local::int32(0)])?;
    Ok(())
}

fn on_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let socket = item(cx, state, Of::Socket);
    finish(cx, h, state, args.get(0), socket)?;
    Ok(Local::undefined())
}

fn on_proxy_error<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    clean(cx, h, state)?;
    on_error(cx, this, args, nt)
}

fn on_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let timeout = item(cx, state, Of::Timeout);
    let ms = cx.to_rust_string(timeout)?;
    clean(cx, h, state)?;
    let e = failed(
        cx,
        &format!("Connection to establish proxy tunnel timed out after {ms}ms"),
    )?;
    cx.put(e, "proxyTunnelTimeout", timeout)?;
    let socket = item(cx, state, Of::Socket);
    finish(cx, h, state, e, socket)?;
    Ok(Local::undefined())
}

fn on_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    clean(cx, h, state)?;
    let e = failed(
        cx,
        "Connection to establish proxy tunnel ended unexpectedly",
    )?;
    let socket = item(cx, state, Of::Socket);
    finish(cx, h, state, e, socket)?;
    Ok(Local::undefined())
}

/// `establishTunnel(..)`: the proxy is there.
fn on_connected<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let socket = item(cx, state, Of::Socket);
    let f = item(cx, state, Of::OnError);
    off(cx, h, socket, Nm::Error, f)?;
    for (event, f) in [(Nm::Error, Of::OnProxyError), (Nm::End, Of::OnEnd)] {
        let f = item(cx, state, f);
        on(cx, h, socket, event, f)?;
    }
    let payload = item(cx, state, Of::Payload);
    send(cx, h, socket, Nm::Write, &[payload])?;
    read_answer(cx, h, state)?;
    Ok(Local::undefined())
}

fn on_readable<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    read_answer(cx, h, state)?;
    Ok(Local::undefined())
}

fn read_answer<'s>(cx: &mut Cx<'s>, h: H<'s>, state: Data<'s>) -> JsResult<()> {
    let socket = item(cx, state, Of::Socket);
    loop {
        let chunk = send(cx, h, socket, Nm::Read, &[])?;
        if chunk.is_null() {
            break;
        }
        if on_chunk(cx, h, state, chunk)? {
            return Ok(());
        }
    }
    let (name, f) = (cx.key("readable").value(), item(cx, state, Of::OnReadable));
    send(cx, h, socket, Nm::Once, &[name, f])?;
    Ok(())
}

/// `onProxyData(chunk)`: true if the answer is there.
fn on_chunk<'s>(cx: &mut Cx<'s>, h: H<'s>, state: Data<'s>, chunk: Local<'s>) -> JsResult<bool> {
    let socket = item(cx, state, Of::Socket);
    // (one character for each byte)
    let latin1 = cx.key("latin1").value();
    let f = read(cx, chunk, "toString")?;
    let chunk = cx.call(f, chunk, &[latin1])?;
    let mut bytes = item(cx, state, Of::Bytes);
    bytes = match bytes.is_undefined() {
        true => chunk,
        false => {
            let (a, b) = (cx.to_string(bytes)?, cx.to_string(chunk)?);
            cx.concat_all(&[a, b])?.into()
        }
    };
    state.put(cx, Of::Bytes as u64, bytes)?;
    let head = cx.to_rust_string(bytes)?;
    let end = head.find("\r\n\r\n");
    let most = item(cx, state, Of::MaxHeader).as_number().unwrap_or(0.0);
    let size = match end {
        Some(end) => head.get(..end + 4).map_or(0, |s| s.chars().count()) as f64,
        None => head.chars().count() as f64,
    };
    if size > most {
        clean(cx, h, state)?;
        let e = failed(cx, &format!("Proxy response headers exceeded {most} bytes"))?;
        finish(cx, h, state, e, socket)?;
        return Ok(true);
    }
    if end.is_none() {
        return Ok(false);
    }
    clean(cx, h, state)?;
    let line = head.split("\r\n").next().unwrap_or_default();
    let status = line.split(' ').nth(1).unwrap_or_default();
    if status != "200" {
        let payload = item(cx, state, Of::Payload);
        let payload = cx.to_rust_string(payload)?;
        let place = payload.split(' ').nth(1).unwrap_or_default();
        let agent = item(cx, state, Of::Agent);
        let config = at(cx, h, agent, It::KProxyConfig)?;
        let href = read(cx, config, "href")?;
        let href = cx.to_rust_string(href)?;
        let e = failed(
            cx,
            &format!("Failed to establish tunnel to {place} via {href}: {line}"),
        )?;
        let code = status.parse::<u32>().map_or(f64::NAN, f64::from);
        cx.put(e, "statusCode", Local::number(code))?;
        finish(cx, h, state, e, socket)?;
        return Ok(true);
    }
    let request = item(cx, state, Of::Request);
    state.put(cx, Of::Request as u64, Local::undefined())?;
    put(cx, h, request, Nm::Socket, socket)?;
    let secure = cx.new_builtin_closure(on_secure, "", 0, state.value());
    let (k, none) = (keep_of(cx, h)?, Local::undefined());
    let inner = tls::connect(cx, k, [request, secure.into(), none, none], 2)?;
    state.put(cx, Of::Inner as u64, inner)?;
    if is_on(cx, h, request, It::KCheckIdentity)? {
        put(cx, h, inner, It::KCheckIdentity, Local::boolean(true))?;
    }
    let free: Local<'s> = cx.new_builtin_closure(on_free, "", 0, state.value()).into();
    on(cx, h, inner, Nm::Free, free)?;
    let f = item(cx, state, Of::OnInnerError);
    on(cx, h, inner, Nm::Error, f)?;
    Ok(true)
}

fn on_secure<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let inner = item(cx, state, Of::Inner);
    let f = item(cx, state, Of::OnInnerError);
    off(cx, h, inner, Nm::Error, f)?;
    finish(cx, h, state, Local::null(), inner)?;
    Ok(Local::undefined())
}

fn on_inner_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let inner = item(cx, state, Of::Inner);
    finish(cx, h, state, args.get(0), inner)?;
    Ok(Local::undefined())
}

fn on_free<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let socket = item(cx, state, Of::Socket);
    emit(cx, h, socket, Nm::Free, &[])
}

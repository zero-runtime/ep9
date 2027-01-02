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

//! `node:https` (`lib/https.js` of node v24.22.1): the server and the client of `node:http` on the connections of
//! `node:tls`.
//!
//! | File | What |
//! |---|---|
//! | `mod.rs` | the exports, `Server`, `request`, `get` |
//! | `agent.rs` | `Agent`: its pool has a name for all options of a connection, and it keeps the sessions |
//! | `tunnel.rs` | a request through a proxy: CONNECT, and the handshake with the server behind it |
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod agent;
mod tunnel;

use ep9_vm::{Args, Cx, HostTable, JsResult, Local, PropAttrs, WellKnownSymbol};

use super::super::errors::validate;
use super::super::get;
use super::client::{self, copy_into, symbols};
use super::server;
use super::{
    H, It, Nm, at, define, emit, function, keep_of, make_class, methods, put, read, send, this_of,
};

methods! {
    create_server => create_server_steps;
    close => close_steps;
    request => request_steps;
    get_ => get_steps;
    on_client_error => on_client_error_steps;
}

/// The names that a program can import, in the order of node.
pub(super) const NAMES: &[&str] = &[
    "Agent",
    "globalAgent",
    "Server",
    "createServer",
    "get",
    "request",
];

fn exports(t: &mut HostTable) {
    t.file("node:https");
    let all = PropAttrs::ALL;
    t.item("Agent", It::HttpsAgent as u32).attrs(all);
    t.item("globalAgent", It::None as u32).attrs(all);
    t.item("Server", It::HttpsServer as u32).attrs(all);
    t.method("createServer", 2, create_server)
        .attrs(all)
        .constructs();
    t.method("get", 3, get_).attrs(all).constructs();
    t.method("request", 0, request).attrs(all).constructs();
}

fn table(t: &mut HostTable) {
    t.file("node:https");
    t.function_class("Server", 2, construct);
    t.method("close", 0, close)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method(WellKnownSymbol::ASYNC_DISPOSE, 0, server::async_dispose)
        .named("[Symbol.asyncDispose]")
        .attrs(PropAttrs::ALL);
}

/// Makes the exports of `node:https`, and the classes at the first time.
pub(super) fn make<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<Local<'s>> {
    symbols(
        cx,
        h,
        &[(It::KCheckIdentity, "per-request checkServerIdentity")],
    )?;
    let k = keep_of(cx, h)?;
    let tls = get(cx, k, "node:tls")?;
    h.put(cx, It::Tls, tls)?;
    let above = read(cx, tls, "Server")?;
    h.put(cx, It::TlsServer, above)?;
    let class = make_class(cx, h, table, Some(It::TlsServer), (It::HttpsServer, None))?;
    let proto = cx.get(class, "prototype")?;
    let http = h.item(cx, It::Server);
    let of_http = read(cx, http, "prototype")?;
    for name in ["closeAllConnections", "closeIdleConnections", "setTimeout"] {
        let f = read(cx, of_http, name)?;
        cx.put(proto, name, f)?;
    }
    agent::make_class_of(cx, h)?;
    let out = cx.new_object();
    cx.define_host_members(out, exports, h.value())?;
    let agent = agent::global(cx, h)?;
    define(cx, out, "globalAgent", agent)?;
    h.put(cx, It::HttpsExports, out)?;
    Ok(out.into())
}

// ---- Server --------------------------------------------------------------------------------------------------

fn create_server_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let class = h.item(cx, It::HttpsServer);
    let made = cx.construct(class, &[args.get(0), args.get(1)], class)?;
    Ok(made.into())
}

fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let class = h.item(cx, It::HttpsServer);
    let this = this_of(cx, this, nt)?;
    if !cx.instance_of(this, class)? {
        return create_server_steps(cx, h, this, args);
    }
    init(cx, h, this, args.get(0), args.get(1))?;
    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        this
    })
}

fn init<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    mut options: Local<'s>,
    mut listener: Local<'s>,
) -> JsResult<()> {
    let mut has_protocols = false;
    if options.is_callable() {
        listener = options;
        options = Local::undefined();
    }
    if options.is_undefined_or_null() {
        options = cx.new_object_with_proto(Local::null()).into();
    } else {
        validate::object(cx, options, "options".into(), 0)?;
        for name in ["ALPNProtocols", "ALPNCallback"] {
            let v = read(cx, options, name)?;
            has_protocols |= cx.to_boolean(v);
        }
    }
    server::store(cx, h, this, options)?;
    let own = cx.new_object();
    define(cx, own, "noDelay", Local::boolean(true))?;
    let mut protocols = Local::undefined();
    if !has_protocols {
        let http = cx.key("http/1.1").value();
        protocols = cx.create_array_from_list(&[http])?.into();
    }
    define(cx, own, "ALPNProtocols", protocols)?;
    copy_into(cx, own, options)?;
    let above = h.item(cx, It::TlsServer);
    let f = h.item(cx, It::ConnectionListener);
    cx.call(above, this, &[own.into(), f])?;

    put(cx, h, this, Nm::HttpAllowHalfOpen, Local::boolean(false))?;
    if cx.to_boolean(listener) {
        server::on_listener(cx, h, this, "request", listener)?;
    }
    let f = function(
        cx,
        h,
        It::OnTlsClientError,
        ("addListener", 2),
        on_client_error,
    )?;
    server::on_listener(cx, h, this, "tlsClientError", f)?;
    put(cx, h, this, Nm::Timeout, Local::int32(0))?;
    put(cx, h, this, Nm::MaxHeadersCount, Local::null())?;
    let f = h.item(cx, It::SetupTracking);
    server::on_listener(cx, h, this, "listening", f)
}

fn on_client_error_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (e, socket) = (args.get(0), args.get(1));
    let is_heard = emit(cx, h, this, "clientError", &[e, socket])?;
    if !cx.to_boolean(is_heard) {
        send(cx, h, socket, Nm::Destroy, &[e])?;
    }
    Ok(Local::undefined())
}

fn close_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    server::end_tracking(cx, h, this)?;
    let class = h.item(cx, It::TlsServer);
    let proto = read(cx, class, "prototype")?;
    let f = read(cx, proto, "close")?;
    cx.call_args(f, this, args.rest(0))?;
    Ok(this)
}

// ---- request, get ------------------------------------------------------------------------------------------------

/// The agent for a request without one: a program can write `https.globalAgent`.
fn global_agent<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<Local<'s>> {
    let exports = h.item(cx, It::HttpsExports);
    read(cx, exports, "globalAgent")
}

/// `hasAgentCheckServerIdentity(options)`.
fn agent_checks<'s>(cx: &mut Cx<'s>, h: H<'s>, options: Local<'s>) -> JsResult<bool> {
    let mut agent = at(cx, h, options, Nm::Agent)?;
    if agent.as_bool() == Some(false) {
        return Ok(false);
    }
    if agent.is_undefined_or_null() {
        if at(cx, h, options, Nm::CreateConnection)?.is_callable() {
            return Ok(false);
        }
        agent = global_agent(cx, h)?;
    }
    if agent.is_undefined_or_null() {
        return Ok(false);
    }
    let options = at(cx, h, agent, Nm::Options)?;
    if options.is_undefined_or_null() {
        return Ok(false);
    }
    Ok(!read(cx, options, "checkServerIdentity")?.is_undefined())
}

fn request_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    new_request(cx, h, [args.get(0), args.get(1), args.get(2)])
}

fn new_request<'s>(cx: &mut Cx<'s>, h: H<'s>, args: [Local<'s>; 3]) -> JsResult<Local<'s>> {
    let (own, cb) = client::options_of(cx, h, args)?;
    let options: Local<'s> = own.into();
    let check = read(cx, options, "checkServerIdentity")?;
    if !check.is_undefined() {
        let tls = h.item(cx, It::Tls);
        let default = read(cx, tls, "checkServerIdentity")?;
        if !cx.is_strictly_equal(check, default) && !agent_checks(cx, h, options)? {
            // (a connection that another function checked is not for this request)
            let n = h.item(cx, It::CheckCount).as_number().unwrap_or(0.0) + 1.0;
            h.put(cx, It::CheckCount, Local::number(n))?;
            put(cx, h, options, It::KCheckIdentity, Local::number(n))?;
        }
    }
    let agent = global_agent(cx, h)?;
    put(cx, h, options, Nm::DefaultAgent_, agent)?;
    client::with_options(cx, h, own, cb)
}

fn get_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let req = new_request(cx, h, [args.get(0), args.get(1), args.get(2)])?;
    send(cx, h, req, Nm::End, &[])?;
    Ok(req)
}

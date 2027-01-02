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
// Ported for ep9 from Node.js lib/_http_server.js (v24.22.1).

//! The server of `node:http`: `Server`, `ServerResponse`, `createServer`, `_connectionListener`
//! (`lib/_http_server.js` of node v24.22.1).
//!
//! ```text
//!  net.Server 'connection' ─► connection.rs   a parser and the listeners of the socket
//!      bytes ─► HTTPParser ─► parserOnIncoming(req, keepAlive) ─► new ServerResponse(req) ─► 'request'
//!      'finish' of the answer ─► the next answer of the connection, or the keep-alive time
//!  every connectionsCheckingInterval ms ─► the connections whose head or message takes too long: 408
//! ```
//!
//! | File | What |
//! |---|---|
//! | `mod.rs` | the class `Server`, its options, the check of the times, the exports |
//! | `connection.rs` | one connection: its parser, its listeners, its queue of answers |
//! | `response.rs` | the class `ServerResponse` |
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod connection;
mod response;

pub(super) use response::makes_plain_head;

use ep9_vm::{
    Args, Cx, HostFn, HostKey, HostTable, IntrinsicId, JsResult, JsStr, Local, PropAttrs,
    WellKnownSymbol,
};

use super::super::errors::{self, validate};
use super::super::{diagnostics_channel as channels, get, timers};
use super::common::with_text;
use super::incoming::nth;
use super::{
    H, It, Nm, at, bound, closure, define, is_on, keep_of, make_class, methods, number_at,
    outgoing, put, read, send, this_of,
};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::keep;

methods! {
    create_server => create_server_steps;
    connection_listener => connection::listener_steps;
    close => close_steps;
    close_all => close_all_steps;
    close_idle => close_idle_steps;
    set_timeout => set_timeout_steps;
    on_rejection => on_rejection_steps;
    setup_tracking => setup_tracking_steps;
    store_options => store_options_steps;
    pre_close => pre_close_steps;
    should_upgrade => should_upgrade_steps;
}

/// The names that a program can import from `node:_http_server`, in the order of node.
pub(super) const NAMES: &[&str] = &[
    "STATUS_CODES",
    "Server",
    "ServerResponse",
    "setupConnectionsTracking",
    "storeHTTPOptions",
    "_connectionListener",
    "kServerResponse",
    "httpServerPreClose",
    "kConnectionsCheckingInterval",
];

pub(super) fn exports(t: &mut HostTable) {
    t.file("node:_http_server");
    let all = PropAttrs::ALL;
    t.item("STATUS_CODES", It::StatusCodes as u32).attrs(all);
    t.item("Server", It::Server as u32).attrs(all);
    t.item("ServerResponse", It::ServerResponse as u32)
        .attrs(all);
    t.item("setupConnectionsTracking", It::SetupTracking as u32)
        .attrs(all);
    t.method("storeHTTPOptions", 1, store_options)
        .attrs(all)
        .constructs();
    t.item("_connectionListener", It::ConnectionListener as u32)
        .attrs(all);
    t.item("kServerResponse", It::KServerResponse as u32)
        .attrs(all);
    t.method("httpServerPreClose", 1, pre_close)
        .attrs(all)
        .constructs();
    t.item("kConnectionsCheckingInterval", It::KChecking as u32)
        .attrs(all);
}

fn table(t: &mut HostTable) {
    t.file("node:_http_server");
    t.function_class("Server", 2, construct);
    let mut old = |key: HostKey, name: &'static str, length: u32, f: HostFn| {
        t.method(key, length, f)
            .named(name)
            .attrs(PropAttrs::ALL)
            .constructs();
    };
    old("close".into(), "close", 0, close);
    old(
        "closeAllConnections".into(),
        "closeAllConnections",
        0,
        close_all,
    );
    old(
        "closeIdleConnections".into(),
        "closeIdleConnections",
        0,
        close_idle,
    );
    old("setTimeout".into(), "setTimeout", 2, set_timeout);
    let rejection = HostKey::For("nodejs.rejection");
    old(rejection, "[nodejs.rejection]", 2, on_rejection);
    t.method(WellKnownSymbol::ASYNC_DISPOSE, 0, async_dispose)
        .named("[Symbol.asyncDispose]")
        .attrs(PropAttrs::ALL);
}

/// The functions that stand in two modules, or that a program finds as listeners.
fn shared_table(t: &mut HostTable) {
    t.file("node:_http_server");
    t.method("connectionListener", 1, connection_listener)
        .constructs();
    t.method("setupConnectionsTracking", 0, setup_tracking)
        .constructs();
    t.method("shouldUpgrade", 0, should_upgrade)
        .named("")
        .constructs();
}

pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    for (at, name) in [
        (It::KServerResponse, "ServerResponse"),
        (It::KOptimizeEmpty, "OptimizeEmptyRequestsOption"),
        (It::KConnections, "http.server.connections"),
        (It::KChecking, "http.server.connectionsCheckingInterval"),
    ] {
        let name = cx.new_string(name)?;
        let symbol = cx.new_symbol(name)?;
        h.put(cx, at, symbol)?;
    }
    let k = keep_of(cx, h)?;
    let net = get(cx, k, "node:net")?;
    h.put(cx, It::Net, net)?;
    let above = read(cx, net, "Server")?;
    h.put(cx, It::NetServer, above)?;
    response::make(cx, h)?;
    make_class(cx, h, table, Some(It::NetServer), (It::Server, None))?;
    let shared = cx.new_object();
    cx.define_host_members(shared, shared_table, h.value())?;
    for (at, name) in [
        (It::ConnectionListener, "connectionListener"),
        (It::SetupTracking, "setupConnectionsTracking"),
        (It::ShouldUpgrade, "shouldUpgrade"),
    ] {
        let f = cx.get(shared, name)?;
        h.put(cx, at, f)?;
    }
    Ok(())
}

// ---- small helpers ------------------------------------------------------------------------------------------

/// `v.on(event, f)`.
pub(super) fn on_listener<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    v: Local<'s>,
    event: &str,
    f: Local<'s>,
) -> JsResult<()> {
    let event = cx.key(event).value();
    send(cx, h, v, Nm::On, &[event, f])?;
    Ok(())
}

/// `v.listenerCount(event) > 0`.
fn has_listener<'s>(cx: &mut Cx<'s>, h: H<'s>, v: Local<'s>, event: &str) -> JsResult<bool> {
    let event = cx.key(event).value();
    let n = send(cx, h, v, Nm::ListenerCount, &[event])?;
    Ok(cx.to_number(n)? > 0.0)
}

/// Has some diagnostics channel of the program a subscriber?
fn is_heard(cx: &mut Cx<'_>) -> JsResult<bool> {
    Ok(channels::any(&*super::super::shared(cx)?))
}

/// The message of a diagnostics channel: an object with these fields.
fn message_of<'s>(cx: &mut Cx<'s>, fields: &[(&str, Local<'s>)]) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    for (name, v) in fields {
        define(cx, o, name, *v)?;
    }
    Ok(o.into())
}

/// A function of `node:timers` that no program can replace.
fn timer<'s>(cx: &mut Cx<'s>, h: H<'s>, f: HostFn, args: &[Local<'s>]) -> JsResult<Local<'s>> {
    let k = keep_of(cx, h)?;
    let data = keep::timers(cx, k)?;
    let f = cx.new_builtin_closure(f, "", args.len() as u32, data);
    cx.call(f, Local::undefined(), args)
}

/// `NumberIsFinite(v[key]) && v[key] >= 0 ? v[key] : or`.
fn time_at<'s>(cx: &mut Cx<'s>, h: H<'s>, v: Local<'s>, key: Nm, or: f64) -> JsResult<f64> {
    let n = at(cx, h, v, key)?.as_number();
    Ok(n.filter(|n| n.is_finite() && *n >= 0.0).unwrap_or(or))
}

// ---- the class ----------------------------------------------------------------------------------------------

fn create_server_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let class = h.item(cx, It::Server);
    let made = cx.construct(class, &[args.get(0), args.get(1)], class)?;
    Ok(made.into())
}

/// `new Server(options, requestListener)`.
fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let class = h.item(cx, It::Server);
    let this = this_of(cx, this, nt)?;
    if !cx.instance_of(this, class)? {
        let made = cx.construct(class, &[args.get(0), args.get(1)], class)?;
        return Ok(made.into());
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
    given: Local<'s>,
    mut listener: Local<'s>,
) -> JsResult<()> {
    let mut options = given;
    if given.is_callable() {
        listener = given;
        options = Local::undefined();
    }
    if options.is_undefined_or_null() {
        options = cx.new_object_with_proto(Local::null()).into();
    } else {
        validate::object(cx, options, "options".into(), 0)?;
    }
    store(cx, h, this, options)?;

    let of_net = cx.new_object();
    define(cx, of_net, "allowHalfOpen", Local::boolean(true))?;
    let mut no_delay = read(cx, options, "noDelay")?;
    if no_delay.is_undefined_or_null() {
        no_delay = Local::boolean(true);
    }
    define(cx, of_net, "noDelay", no_delay)?;
    for name in ["keepAlive", "keepAliveInitialDelay", "highWaterMark"] {
        let v = read(cx, options, name)?;
        define(cx, of_net, name, v)?;
    }
    let net = h.item(cx, It::Net);
    let above = read(cx, net, "Server")?;
    cx.call(above, this, &[of_net.into()])?;

    if cx.to_boolean(listener) {
        on_listener(cx, h, this, "request", listener)?;
    }
    put(cx, h, this, Nm::HttpAllowHalfOpen, Local::boolean(false))?;
    let f = h.item(cx, It::ConnectionListener);
    on_listener(cx, h, this, "connection", f)?;
    let f = h.item(cx, It::SetupTracking);
    on_listener(cx, h, this, "listening", f)?;
    put(cx, h, this, Nm::Timeout, Local::int32(0))?;
    put(cx, h, this, Nm::MaxHeadersCount, Local::null())?;
    put(cx, h, this, Nm::MaxRequestsPerSocket, Local::int32(0))?;
    let list = read(cx, options, "uniqueHeaders")?;
    let set = outgoing::unique_headers(cx, h, list)?;
    put(cx, h, this, It::KUniqueHeaders, set)
}

fn store_options_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    store(cx, h, this, args.get(0))?;
    Ok(Local::undefined())
}

const MOST: f64 = 9_007_199_254_740_991.0;

/// `storeHTTPOptions.call(this, options)`.
pub(super) fn store<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    options: Local<'s>,
) -> JsResult<()> {
    let (no, none) = (Local::boolean(false), Local::undefined());
    for (name, key, own) in [
        ("IncomingMessage", It::KIncomingMessage, It::Incoming),
        ("ServerResponse", It::KServerResponse, It::ServerResponse),
    ] {
        let mut class = read(cx, options, name)?;
        if !cx.to_boolean(class) {
            class = h.item(cx, own);
        }
        put(cx, h, this, key, class)?;
    }
    let size = read(cx, options, "maxHeaderSize")?;
    if !size.is_undefined() {
        validate::integer(cx, size, "maxHeaderSize".into(), (0.0, MOST))?;
    }
    put(cx, h, this, Nm::MaxHeaderSize, size)?;

    let flag = |cx: &mut Cx<'s>, name: &str| {
        let v = read(cx, options, name)?;
        if !v.is_undefined() {
            validate::boolean(cx, v, format!("options.{name}").as_str().into())?;
        }
        Ok(v)
    };
    let optimize = flag(cx, "optimizeEmptyRequests")?;
    let optimize = if optimize.is_undefined() {
        no
    } else {
        optimize
    };
    put(cx, h, this, It::KOptimizeEmpty, optimize)?;
    let insecure = flag(cx, "insecureHTTPParser")?;
    put(cx, h, this, Nm::InsecureHttpParser, insecure)?;
    let validation = read(cx, options, "httpValidation")?;
    if !validation.is_undefined() {
        let mut words = [none; 3];
        for (to, word) in words.iter_mut().zip(["strict", "relaxed", "insecure"]) {
            *to = cx.key(word).value();
        }
        let words = cx.create_array_from_list(&words)?;
        validate::one_of(cx, validation, "options.httpValidation".into(), words)?;
        if !insecure.is_undefined() {
            let name = "options.httpValidation".into();
            let why = "cannot be used together with options.insecureHTTPParser".into();
            return Err(errors::invalid_arg_value(cx, &name, validation, &why));
        }
    }
    put(cx, h, this, Nm::HttpValidation, validation)?;

    let whole = |cx: &mut Cx<'s>, name: &str, or: f64| {
        let v = read(cx, options, name)?;
        if v.is_undefined() {
            return Ok(Local::number(or));
        }
        validate::integer(cx, v, name.into(), (0.0, MOST))?;
        Ok(v)
    };
    let request = whole(cx, "requestTimeout", 300_000.0)?;
    put(cx, h, this, Nm::RequestTimeout, request)?;
    let request = number_at(cx, h, this, Nm::RequestTimeout)?;
    let head = whole(cx, "headersTimeout", request.min(60_000.0))?;
    put(cx, h, this, Nm::HeadersTimeout, head)?;
    let head = number_at(cx, h, this, Nm::HeadersTimeout)?;
    if request > 0.0 && head > 0.0 && head > request {
        let given = read(cx, options, "headersTimeout")?;
        let (name, range) = ("headersTimeout".into(), "<= requestTimeout");
        return Err(errors::out_of_range(cx, &name, range, given));
    }
    for (name, key, or) in [
        ("keepAliveTimeout", Nm::KeepAliveTimeout, 5_000.0),
        ("keepAliveTimeoutBuffer", Nm::KeepAliveTimeoutBuffer, 1000.0),
        (
            "connectionsCheckingInterval",
            Nm::ConnectionsCheckingInterval,
            30_000.0,
        ),
    ] {
        let v = whole(cx, name, or)?;
        put(cx, h, this, key, v)?;
    }

    let host = flag(cx, "requireHostHeader")?;
    let host = if host.is_undefined() {
        Local::boolean(true)
    } else {
        host
    };
    put(cx, h, this, Nm::RequireHostHeader, host)?;
    let join = flag(cx, "joinDuplicateHeaders")?;
    put(cx, h, this, Nm::JoinDuplicateHeaders, join)?;
    let rejects = flag(cx, "rejectNonStandardBodyWrites")?;
    let rejects = if rejects.is_undefined() { no } else { rejects };
    put(cx, h, this, Nm::RejectNonStandardBodyWrites, rejects)?;
    let mut upgrade = read(cx, options, "shouldUpgradeCallback")?;
    if upgrade.is_undefined() {
        upgrade = h.item(cx, It::ShouldUpgrade);
    } else {
        validate::function(cx, upgrade, "options.shouldUpgradeCallback".into())?;
    }
    put(cx, h, this, Nm::ShouldUpgradeCallback, upgrade)
}

/// The callback that decides about an upgrade if the program gave none.
fn should_upgrade_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(has_listener(cx, h, this, "upgrade")?))
}

// ---- the check of the times ---------------------------------------------------------------------------------

/// The listener of 'listening': `setupConnectionsTracking`.
fn setup_tracking_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if !is_on(cx, h, this, It::KConnections)? {
        let class = h.item(cx, It::ConnectionsList);
        let list = cx.construct(class, &[], class)?;
        put(cx, h, this, It::KConnections, list)?;
    }
    let old = at(cx, h, this, It::KChecking)?;
    if cx.to_boolean(old) {
        timer(cx, h, timers::clear_timeout, &[old])?;
    }
    let check = closure(cx, h, check_times, ("bound checkConnections", 0), &[this]);
    let every = at(cx, h, this, Nm::ConnectionsCheckingInterval)?;
    let made = timer(cx, h, timers::set_interval, &[check, every])?;
    let f = read(cx, made, "unref")?;
    let made = cx.call(f, made, &[])?;
    put(cx, h, this, It::KChecking, made)?;
    Ok(Local::undefined())
}

fn check_times<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let server = state.item(cx, 1u64);
    let head = time_at(cx, h, server, Nm::HeadersTimeout, 0.0)?;
    let whole = time_at(cx, h, server, Nm::RequestTimeout, 0.0)?;
    if head == 0.0 && whole == 0.0 {
        return Ok(Local::undefined());
    }
    let list = at(cx, h, server, It::KConnections)?;
    let f = read(cx, list, "expired")?;
    let late = cx.call(f, list, &[Local::number(head), Local::number(whole)])?;
    for i in 0..cx.array_length(late).unwrap_or(0) {
        let parser = nth(cx, late, i)?;
        let socket = at(cx, h, parser, Nm::Socket)?;
        if cx.to_boolean(socket) {
            connection::timed_out(cx, h, socket)?;
        }
    }
    Ok(Local::undefined())
}

// ---- the end ------------------------------------------------------------------------------------------------

fn pre_close_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    end_tracking(cx, h, args.get(0))?;
    Ok(Local::undefined())
}

/// `httpServerPreClose(server)`.
pub(super) fn end_tracking<'s>(cx: &mut Cx<'s>, h: H<'s>, server: Local<'s>) -> JsResult<()> {
    let f = read(cx, server, "closeIdleConnections")?;
    if !f.is_callable() {
        return Err(cx.throw_type_error("server.closeIdleConnections is not a function"));
    }
    cx.call(f, server, &[])?;
    let every = at(cx, h, server, It::KChecking)?;
    timer(cx, h, timers::clear_timeout, &[every])?;
    Ok(())
}

fn close_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    end_tracking(cx, h, this)?;
    let net = h.item(cx, It::Net);
    let class = read(cx, net, "Server")?;
    let proto = read(cx, class, "prototype")?;
    let f = read(cx, proto, "close")?;
    cx.call_args(f, this, args.rest(0))?;
    Ok(this)
}

/// The parsers of `list[which]()` with their sockets: `f` for each.
fn each_connection<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    server: Local<'s>,
    which: &str,
    is_idle_only: bool,
) -> JsResult<Local<'s>> {
    let list = at(cx, h, server, It::KConnections)?;
    if !cx.to_boolean(list) {
        return Ok(Local::undefined());
    }
    let f = read(cx, list, which)?;
    let all = cx.call(f, list, &[])?;
    for i in 0..cx.array_length(all).unwrap_or(0) {
        let parser = nth(cx, all, i)?;
        let socket = at(cx, h, parser, Nm::Socket)?;
        if is_idle_only {
            // (its answer is still on the way)
            let res = at(cx, h, socket, Nm::HttpMessage_)?;
            if cx.to_boolean(res) && !is_on(cx, h, res, Nm::Finished)? {
                continue;
            }
        }
        send(cx, h, socket, Nm::Destroy, &[])?;
    }
    Ok(Local::undefined())
}

fn close_all_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    each_connection(cx, h, this, "all", false)
}

fn close_idle_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    each_connection(cx, h, this, "idle", true)
}

fn set_timeout_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    put(cx, h, this, Nm::Timeout, args.get(0))?;
    if cx.to_boolean(args.get(1)) {
        on_listener(cx, h, this, "timeout", args.get(1))?;
    }
    Ok(this)
}

/// `server[EventEmitter.captureRejectionSymbol](err, event, ...args)`: an `async` listener threw.
fn on_rejection_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let is_request = match args.get(1).as_string() {
        Some(s) => with_text(cx, s, |t| matches!(t, JsStr::Latin1(b"request")))?,
        None => false,
    };
    if !is_request {
        let proto = h.item(cx, It::NetServer);
        let proto = read(cx, proto, "prototype")?;
        let name = cx.new_string("nodejs.rejection")?;
        let key = cx.symbol_for(name)?;
        let f = cx.get_v(proto, key)?;
        cx.call_args(f, this, args.rest(0))?;
        return Ok(Local::undefined());
    }
    let res = args.get(3);
    let is_sent = read(cx, res, "headersSent")?;
    if cx.to_boolean(is_sent) || {
        let ended = read(cx, res, "writableEnded")?;
        cx.to_boolean(ended)
    } {
        send(cx, h, res, Nm::Destroy, &[])?;
        return Ok(Local::undefined());
    }
    let f = read(cx, res, "getHeaderNames")?;
    let names = cx.call(f, res, &[])?;
    for i in 0..cx.array_length(names).unwrap_or(0) {
        let name = nth(cx, names, i)?;
        send(cx, h, res, Nm::RemoveHeader, &[name])?;
    }
    put(cx, h, res, Nm::StatusCode, Local::int32(500))?;
    let text = response::status_text(cx, h, 500)?;
    send(cx, h, res, Nm::End, &[text])?;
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
        let promise = cx.intrinsic(IntrinsicId::PromisePrototype);
        let promise = cx.new_promise(promise);
        let done = cx.new_builtin_closure(settle, "", 1, promise);
        let close = read(cx, this, "close")?;
        cx.call(close, this, &[done.into()])?;
        Ok(flow::wait(promise, 1))
    }
}

/// `(err) => err ? reject(err) : resolve()`.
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

pub(super) fn async_dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    flow::start::<AsyncDispose>(cx, (args.callee(), this), &[]).map(Into::into)
}

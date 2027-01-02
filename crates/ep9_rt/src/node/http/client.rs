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
// Ported for ep9 from Node.js lib/_http_client.js (v24.22.1).

//! The client of `node:http`: `ClientRequest`, `request`, `get` (`lib/_http_client.js` of node v24.22.1).
//!
//! ```text
//!  request(url, options, cb) ─► new ClientRequest ─► agent.addRequest(req, options)      agent.rs: a used socket, a new
//!                                     │                        │                         one, or a place in the queue
//!                                     │ no agent               ▼
//!                                     └─► createConnection ─► req.onSocket(socket) ─► next tick: tick_on_socket
//!
//!  tick_on_socket   a parser of the pool, the listeners on the socket, 'socket', then _flush(): the head goes out
//!  'data'           parser.execute(bytes) ─► on_incoming(res): 'continue', 'information', 'response', or an upgrade
//!  end of res       response_on_end ─► keep-alive: the socket is free (agent 'free'), else it closes
//!  'error', 'end', 'close' of the socket before the response: 'error' ECONNRESET "socket hang up", 'close'
//! ```
//!
//! The options of a call are copied once, into an object that only this module and the agent have. node makes a
//! copy at each step; here a step makes one where a program can see the object of the step before.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_http::node::Kind;
use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostTable, HostTableFn, JsObject, JsResult, JsStr, JsString,
    Local, PropAttrs,
};

use super::super::diagnostics_channel::tell;
use super::super::errors::{self, Code, validate};
use super::super::inspect::copy_data_properties;
use super::super::perf_hooks::{self, Type};
use super::super::{get as module, shared};
use super::common::{self, is_token_text, with_text};
use super::outgoing::{self, assertion, keys_of};
use super::{
    H, It, Nm, agent, at, at_if, bound, call, closure, define, fill, function, is_on, keep_fields,
    keep_of, make_class, methods, not_built, parser, perf_answer, perf_part, proxy, put, read,
    send, this_of, tick,
};

not_built! {
    no_web_socket "class http.WebSocket";
    no_close_event "class http.CloseEvent";
}

methods! {
    get_path => get_path_steps;
    set_path => set_path_steps;
    finish => finish_steps;
    implicit_header => implicit_header_steps;
    abort => abort_steps;
    destroy => destroy_steps;
    on_socket_method => on_socket_steps;
    defer_to_connect => defer_to_connect_steps;
    set_timeout => set_timeout_steps;
    set_no_delay => set_no_delay_steps;
    set_socket_keep_alive => set_socket_keep_alive_steps;
    clear_timeout => clear_timeout_steps;
    // listeners, and steps of the next tick
    on_drain => on_drain_steps;
    socket_close => socket_close_steps;
    socket_error => socket_error_steps;
    socket_end => socket_end_steps;
    socket_data => socket_data_steps;
    response_end => response_end_steps;
    response_timeout => response_timeout_steps;
    request_finish => request_finish_steps;
    request_timeout => request_timeout_steps;
    emit_free_nt => emit_free_nt_steps;
    emit_abort_nt => emit_abort_nt_steps;
    on_socket_nt => on_socket_nt_steps;
    parser_incoming => parser_incoming_steps;
}

/// The names that a program can import from `node:_http_client`.
pub(super) const NAMES: &[&str] = &["ClientRequest"];

pub(super) fn exports(t: &mut HostTable) {
    t.file("node:_http_client");
    t.item("ClientRequest", It::ClientRequest as u32)
        .attrs(PropAttrs::ALL);
}

fn table(t: &mut HostTable) {
    t.file("node:_http_client");
    t.function_class("ClientRequest", 3, construct);
    t.accessor("path", get_path, set_path)
        .named("get")
        .attrs(PropAttrs {
            writable: false,
            enumerable: true,
            configurable: true,
        });
    let rows: [(&'static str, u32, HostFn); 10] = [
        ("_finish", 0, finish),
        ("_implicitHeader", 0, implicit_header),
        ("abort", 0, abort),
        ("destroy", 1, destroy),
        ("onSocket", 2, on_socket_method),
        ("_deferToConnect", 2, defer_to_connect),
        ("setTimeout", 2, set_timeout),
        ("setNoDelay", 1, set_no_delay),
        ("setSocketKeepAlive", 2, set_socket_keep_alive),
        ("clearTimeout", 1, clear_timeout),
    ];
    for (name, length, f) in rows {
        t.method(name, length, f).attrs(PropAttrs::ALL).constructs();
    }
}

fn web_socket_table(t: &mut HostTable) {
    t.file("node:http");
    t.class("WebSocket", 1, no_web_socket);
}

fn close_event_table(t: &mut HostTable) {
    t.file("node:http");
    t.class("CloseEvent", 1, no_close_event);
}

/// New symbols with these names, as the items of the record.
pub(super) fn symbols<'s>(cx: &mut Cx<'s>, h: H<'s>, rows: &[(It, &'static str)]) -> JsResult<()> {
    for (at, name) in rows {
        let name = cx.new_string(name)?;
        let symbol = cx.new_symbol(name)?;
        h.put(cx, *at, symbol)?;
    }
    Ok(())
}

pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    symbols(
        cx,
        h,
        &[
            (It::KError, "kError"),
            (It::KPath, "kPath"),
            (It::KAuthority, "kAuthority"),
            (It::KProxyRewritten, "kProxyRewrittenToAbsolute"),
        ],
    )?;
    let above = Some(It::Outgoing);
    make_class(cx, h, table, above, (It::ClientRequest, None))?;
    for (at, table) in [
        (It::WebSocket, web_socket_table as HostTableFn),
        (It::CloseEvent, close_event_table),
    ] {
        make_class(cx, h, table, None, (at, None))?;
    }
    keep_fields(
        cx,
        h,
        It::ClientFieldsA,
        &[Nm::Agent.into(), Nm::SocketPath.into()],
    )?;
    let fields: [u64; 19] = [
        Nm::Method.into(),
        Nm::MaxHeaderSize.into(),
        Nm::InsecureHttpParser.into(),
        Nm::HttpValidation.into(),
        Nm::JoinDuplicateHeaders.into(),
        It::KPath.into(),
        Nm::Ended_.into(),
        Nm::Res.into(),
        Nm::Aborted.into(),
        Nm::TimeoutCb.into(),
        Nm::UpgradeOrConnect.into(),
        Nm::Parser.into(),
        Nm::MaxHeadersCount.into(),
        Nm::ReusedSocket.into(),
        Nm::Host.into(),
        Nm::Protocol.into(),
        It::KProxyRewritten.into(),
        It::KAuthority.into(),
        It::KUniqueHeaders.into(),
    ];
    keep_fields(cx, h, It::ClientFieldsB, &fields)
}

// ---- helpers for this file and agent.rs -----------------------------------------------------------------------

/// `v.on(event, f)`.
pub(super) fn on<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    v: Local<'s>,
    event: Nm,
    f: Local<'s>,
) -> JsResult<()> {
    let event = h.item(cx, event);
    send(cx, h, v, Nm::On, &[event, f])?;
    Ok(())
}

/// `v.once(event, f)`.
pub(super) fn once<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    v: Local<'s>,
    event: Nm,
    f: Local<'s>,
) -> JsResult<()> {
    let event = h.item(cx, event);
    send(cx, h, v, Nm::Once, &[event, f])?;
    Ok(())
}

/// `v.removeListener(event, f)`.
pub(super) fn off<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    v: Local<'s>,
    event: Nm,
    f: Local<'s>,
) -> JsResult<()> {
    let event = h.item(cx, event);
    send(cx, h, v, Nm::RemoveListener, &[event, f])?;
    Ok(())
}

/// `v.emit(event, ...args)`, with at most 3 arguments.
pub(super) fn emit<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    v: Local<'s>,
    event: Nm,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let mut all = [Local::undefined(); 4];
    if let Some(first) = all.first_mut() {
        *first = h.item(cx, event);
    }
    let n = args.len().min(3);
    for (to, v) in all.iter_mut().skip(1).zip(args) {
        *to = *v;
    }
    send(cx, h, v, Nm::Emit, all.get(..=n).unwrap_or_default())
}

/// The most fields of an object that [`copy_into`] copies in one step.
const MOST_FIELDS: usize = 40;

/// `Object.assign(to, from)` for a new object `to` with no setter: the own enumerable properties of `from`.
pub(super) fn copy_into<'s>(
    cx: &mut Cx<'s>,
    to: Local<'s, JsObject>,
    from: Local<'s>,
) -> JsResult<()> {
    if from.is_undefined_or_null() {
        return Ok(());
    }
    let from = match from.as_object() {
        Some(from) => from,
        None => cx.to_object(from)?,
    };
    let mut fields = [(cx.key("a"), Local::undefined()); MOST_FIELDS];
    match cx.own_enumerable_fields(from, &mut fields) {
        Some(n) => {
            for (key, v) in fields.iter().take(n) {
                cx.write_prop(to.into(), *key, *v)?;
            }
            Ok(())
        }
        None => copy_data_properties(cx, to, from),
    }
}

/// `v?.length`, for an Array and anything else with a length.
pub(super) fn length<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<u64> {
    if v.is_undefined_or_null() {
        return Ok(0);
    }
    if let Some(n) = cx.array_length(v) {
        return Ok(n);
    }
    let n = cx.get_v(v, "length")?;
    cx.to_length(n)
}

/// `getTimerDuration(ms, name)`: a timeout as the timers take it.
fn timer_duration<'s>(cx: &mut Cx<'s>, h: H<'s>, ms: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    let n = validate::number(cx, ms, name.into(), None, None)?;
    if n < 0.0 || !n.is_finite() {
        let range = "a non-negative finite number";
        return Err(errors::out_of_range(cx, &name.into(), range, ms));
    }
    let most = f64::from(i32::MAX);
    if n <= most {
        return Ok(ms);
    }
    let shown = cx.to_rust_string(ms)?;
    let text = format!(
        "{shown} does not fit into a 32-bit signed integer.\nTimer duration was truncated to {most}."
    );
    let text = super::text(cx, &text)?;
    let kind = cx.key("TimeoutOverflowWarning").value();
    let process = h.item(cx, It::Process);
    let warn = read(cx, process, "emitWarning")?;
    cx.call(warn, process, &[text, kind])?;
    Ok(Local::number(most))
}

/// `new ConnResetException(message)`: a plain error with the code ECONNRESET.
fn reset_error<'s>(cx: &mut Cx<'s>, message: &str) -> JsResult<Local<'s>> {
    let t = errors::throw_code(cx, ErrorKind::Error, message, "ECONNRESET");
    cx.catch_exception(t)
}

/// `emitErrorEvent(request, error)`.
fn emit_error<'s>(cx: &mut Cx<'s>, h: H<'s>, req: Local<'s>, error: Local<'s>) -> JsResult<()> {
    tell(cx, "http.client.request.error", |cx| {
        let o = cx.new_object();
        define(cx, o, "request", req)?;
        define(cx, o, "error", error)?;
        Ok(o.into())
    })?;
    emit(cx, h, req, Nm::Error, &[error])?;
    Ok(())
}

/// `{ request }` for a diagnostics channel.
fn tell_request<'s>(cx: &mut Cx<'s>, channel: &str, req: Local<'s>) -> JsResult<()> {
    tell(cx, channel, |cx| {
        let o = cx.new_object();
        define(cx, o, "request", req)?;
        Ok(o.into())
    })
}

/// The listener or the step `i`: made once, so that `removeListener` finds it.
pub(super) fn listener<'s>(cx: &mut Cx<'s>, h: H<'s>, i: It) -> JsResult<Local<'s>> {
    let v = h.item(cx, i);
    if !v.is_undefined() {
        return Ok(v);
    }
    let (name, length, f): (&'static str, u32, HostFn) = match i {
        It::OnDrain => ("ondrain", 0, on_drain),
        It::SocketClose => ("socketCloseListener", 0, socket_close),
        It::SocketError => ("socketErrorListener", 1, socket_error),
        It::SocketEnd => ("socketOnEnd", 0, socket_end),
        It::SocketData => ("socketOnData", 1, socket_data),
        It::ResponseEnd => ("responseOnEnd", 0, response_end),
        It::ResponseTimeout => ("responseOnTimeout", 0, response_timeout),
        It::RequestFinish => ("requestOnFinish", 0, request_finish),
        It::RequestTimeout => ("emitRequestTimeout", 0, request_timeout),
        It::EmitFreeNt => ("emitFreeNT", 1, emit_free_nt),
        It::EmitAbortNt => ("emitAbortNT", 1, emit_abort_nt),
        It::OnSocketNt => ("onSocketNT", 3, on_socket_nt),
        It::ParserIncoming => ("parserOnIncomingClient", 2, parser_incoming),
        It::FreeSocketError => ("freeSocketErrorListener", 1, agent::free_socket_error),
        _ => ("maybeEnableKeylog", 1, agent::enable_keylog),
    };
    function(cx, h, i, (name, length), f)
}

/// The exports of `node:net`.
pub(super) fn net_module<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<Local<'s>> {
    let v = h.item(cx, It::Net);
    if !v.is_undefined() {
        return Ok(v);
    }
    let k = keep_of(cx, h)?;
    let v = module(cx, k, "node:net")?;
    h.put(cx, It::Net, v)?;
    Ok(v)
}

/// `new URL(text)`.
pub(super) fn new_url<'s>(cx: &mut Cx<'s>, h: H<'s>, text: Local<'s>) -> JsResult<Local<'s>> {
    let class = of_url(cx, h, It::Url)?;
    Ok(cx.construct(class, &[text], class)?.into())
}

/// The class `URL` and the function `urlToHttpOptions`, from the first request with a URL on.
fn of_url<'s>(cx: &mut Cx<'s>, h: H<'s>, i: It) -> JsResult<Local<'s>> {
    if h.item(cx, i).is_undefined() {
        let k = keep_of(cx, h)?;
        let url = module(cx, k, "node:url")?;
        for (at, name) in [(It::Url, "URL"), (It::UrlOptions, "urlToHttpOptions")] {
            let v = read(cx, url, name)?;
            h.put(cx, at, v)?;
        }
    }
    Ok(h.item(cx, i))
}

/// `isURL(v)` of `lib/internal/url.js`: also the URL of another implementation, but not that of `url.parse`.
fn is_url<'s>(cx: &mut Cx<'s>, h: H<'s>, v: Local<'s>) -> JsResult<bool> {
    Ok(!v.is_undefined_or_null()
        && is_on(cx, h, v, Nm::Href)?
        && is_on(cx, h, v, Nm::Protocol)?
        && at(cx, h, v, Nm::Auth)?.is_undefined()
        && at(cx, h, v, Nm::Path)?.is_undefined())
}

// ---- request, get ---------------------------------------------------------------------------------------------

fn new_request<'s>(cx: &mut Cx<'s>, h: H<'s>, args: &Args<'s>) -> JsResult<Local<'s>> {
    let class = h.item(cx, It::ClientRequest);
    let args = [args.get(0), args.get(1), args.get(2)];
    Ok(cx.construct(class, &args, class)?.into())
}

/// `http.request(url, options, cb)`.
pub(super) fn request<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    new_request(cx, h, &args)
}

/// `http.get(url, options, cb)`.
pub(super) fn get<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let req = new_request(cx, h, &args)?;
    send(cx, h, req, Nm::End, &[])?;
    Ok(req)
}

/// `http.setGlobalProxyFromEnv(env)`: with no proxy in `env` as in node. A proxy must also hold for `fetch`, which
/// has none here: then it throws, and no program takes a request for one that went through the proxy.
pub(super) fn set_global_proxy<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let mut env = args.get(0);
    if env.is_undefined() {
        let process = h.item(cx, It::Process);
        env = read(cx, process, "env")?;
    }
    validate::object(cx, env, "proxyEnv".into(), 0)?;
    for is_https in [false, true] {
        if proxy::url_of_env(cx, env, is_https)?.is_some() {
            return Err(super::missing(
                cx,
                "http.setGlobalProxyFromEnv() with a proxy",
            ));
        }
    }
    Ok(closure(cx, h, nothing, ("", 0), &[]))
}

/// The function that puts the state before `setGlobalProxyFromEnv` back: nothing changed.
fn nothing<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

// ---- new ClientRequest ----------------------------------------------------------------------------------------

/// `new ClientRequest(input, options, cb)`, or `ClientRequest.call(this, ..)` of a child class.
fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let this = this_of(cx, this, nt)?;
    outgoing::init(cx, h, this, Local::undefined())?;
    let (options, cb) = options_of(cx, h, [args.get(0), args.get(1), args.get(2)])?;
    init(cx, h, this, options, cb)?;
    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        this
    })
}

/// `new ClientRequest(options, cb)` with options that are ours.
pub(super) fn with_options<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    own: Local<'s, JsObject>,
    cb: Local<'s>,
) -> JsResult<Local<'s>> {
    let class = h.object(cx, It::ClientRequest)?;
    let proto = ep9_vm::IntrinsicId::ObjectPrototype;
    let this = cx.ordinary_create_from_constructor(class, proto)?.into();
    outgoing::init(cx, h, this, Local::undefined())?;
    init(cx, h, this, own, cb)?;
    Ok(this)
}

/// The options of a call in one new object that no program has, and the callback.
pub(super) fn options_of<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    [input, mut options, mut cb]: [Local<'s>; 3],
) -> JsResult<(Local<'s, JsObject>, Local<'s>)> {
    let mut from_url = Local::null();
    if input.is_string() || is_url(cx, h, input)? {
        let url = if input.is_string() {
            new_url(cx, h, input)?
        } else {
            input
        };
        let f = of_url(cx, h, It::UrlOptions)?;
        from_url = call(cx, f, &[url])?;
    } else {
        (options, cb) = (input, options);
    }
    if options.is_callable() {
        (cb, options) = (options, Local::null());
    }
    // (the object of `urlToHttpOptions` is new, and has no prototype: it can be ours)
    let own = match from_url.as_object() {
        Some(own) => own,
        None => cx.new_object_with_proto(Local::null()),
    };
    copy_into(cx, own, options)?;
    Ok((own, cb))
}

/// `validateHost(host, name)`: true if there is one.
fn check_host<'s>(cx: &mut Cx<'s>, host: Local<'s>, name: &str) -> JsResult<bool> {
    if !host.is_undefined_or_null() && !host.is_string() {
        let expected = ["string".into(), "undefined".into(), "null".into()];
        return Err(errors::invalid_arg_type(cx, &name.into(), &expected, host));
    }
    Ok(cx.to_boolean(host))
}

/// Throws for a path with a character that no request line can have (`INVALID_PATH_REGEX`): the text of `path`.
fn check_path<'s>(cx: &mut Cx<'s>, path: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let path = cx.to_string(path)?;
    let is_good = with_text(cx, path, |t| match t {
        JsStr::Latin1(t) => t.iter().all(|&b| b >= 0x21),
        JsStr::Utf16(t) => t.iter().all(|u| (0x21..=0xff).contains(u)),
    })?;
    match is_good {
        true => Ok(path),
        false => Err(errors::throw_with(
            cx,
            Code::UnescapedCharacters,
            &["Request path"],
        )),
    }
}

/// `options.agent`, or the agent that the request gets with none; and the one with the defaults.
fn agent_of<'s>(cx: &mut Cx<'s>, h: H<'s>, options: Local<'s>) -> JsResult<(Local<'s>, Local<'s>)> {
    let agent = at(cx, h, options, Nm::Agent)?;
    let mut default_agent = at(cx, h, options, Nm::DefaultAgent_)?;
    if !cx.to_boolean(default_agent) {
        default_agent = h.item(cx, It::GlobalAgent);
    }
    if agent.as_bool() == Some(false) {
        let class = read(cx, default_agent, "constructor")?;
        if !cx.is_constructor(class) {
            let text = "defaultAgent.constructor is not a constructor";
            return Err(cx.throw_type_error(text));
        }
        return Ok((cx.construct(class, &[], class)?.into(), default_agent));
    }
    if agent.is_undefined_or_null() {
        // (with `createConnection` there is no agent)
        let is_own = at(cx, h, options, Nm::CreateConnection)?.is_callable();
        return Ok((if is_own { agent } else { default_agent }, default_agent));
    }
    if !at(cx, h, agent, Nm::AddRequest)?.is_callable() {
        let expected = [
            "Agent-like Object".into(),
            "undefined".into(),
            "false".into(),
        ];
        let name = "options.agent".into();
        return Err(errors::invalid_arg_type(cx, &name, &expected, agent));
    }
    Ok((agent, default_agent))
}

/// Methods with a body only if the program gives one.
fn is_bodiless(t: JsStr<'_>) -> bool {
    matches!(
        t,
        JsStr::Latin1(b"GET" | b"HEAD" | b"DELETE" | b"OPTIONS" | b"TRACE" | b"CONNECT")
    )
}

/// `options.method` in capitals, 'GET' with none.
fn method_of<'s>(cx: &mut Cx<'s>, h: H<'s>, options: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let method = at(cx, h, options, Nm::Method)?;
    if !method.is_undefined_or_null() {
        validate::string(cx, method, "options.method".into())?;
    }
    let Some(method) = method.as_string().filter(|m| cx.string_len(*m) > 0) else {
        let get = cx.key("GET").value();
        return cx.to_string(get);
    };
    if !is_token_text(cx, method)? {
        let shown = cx.to_rust_string(method)?;
        let words = ["Method", &shown];
        return Err(errors::throw_with(cx, Code::InvalidHttpToken, &words));
    }
    // (a token is ASCII)
    Ok(cx.string_ascii_case(method, true).unwrap_or(method))
}

/// `options.httpValidation`, checked.
fn validation_of<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    options: Local<'s>,
    insecure: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = at(cx, h, options, Nm::HttpValidation)?;
    if v.is_undefined() {
        return Ok(v);
    }
    let mut words = [Local::undefined(); 3];
    for (to, word) in words.iter_mut().zip(["strict", "relaxed", "insecure"]) {
        *to = cx.key(word).value();
    }
    let allowed = cx.create_array_from_list(&words)?;
    let name = "options.httpValidation";
    validate::one_of(cx, v, name.into(), allowed)?;
    if !insecure.is_undefined() {
        let why = "cannot be used together with options.insecureHTTPParser".into();
        return Err(errors::invalid_arg_value(cx, &name.into(), v, &why));
    }
    Ok(v)
}

/// The steps of the constructor behind the forms of the arguments. `options` is ours: it goes on to the agent.
fn init<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    own: Local<'s, JsObject>,
    cb: Local<'s>,
) -> JsResult<()> {
    let options: Local<'s> = own.into();
    let (yes, no, null) = (Local::boolean(true), Local::boolean(false), Local::null());
    let mark = at(cx, h, options, Nm::HighWaterMark)?;
    if !mark.is_undefined_or_null() {
        put(cx, h, this, It::KHighWaterMark, mark)?;
    }
    let (agent, default_agent) = agent_of(cx, h, options)?;
    let has_agent = cx.to_boolean(agent);

    let mut expected = at(cx, h, default_agent, Nm::Protocol)?;
    let mut protocol = at(cx, h, options, Nm::Protocol)?;
    if !cx.to_boolean(protocol) {
        protocol = expected;
    }
    let of_agent = at_if(cx, h, agent, Nm::Protocol)?;
    if cx.to_boolean(of_agent) {
        expected = of_agent;
    }
    let mut path = at(cx, h, options, Nm::Path)?;
    if cx.to_boolean(path) {
        check_path(cx, path)?;
    } else {
        path = cx.key("/").value();
    }
    if !cx.is_strictly_equal(protocol, expected) {
        let words = [cx.to_rust_string(protocol)?, cx.to_rust_string(expected)?];
        let words = [words.first(), words.last()].map(|w| w.map_or("", |w| w.as_str()));
        return Err(errors::throw_with(cx, Code::InvalidProtocol, &words));
    }

    let mut default_port = at(cx, h, options, Nm::DefaultPort)?;
    if !cx.to_boolean(default_port) {
        default_port = at_if(cx, h, agent, Nm::DefaultPort)?;
    }
    let mut port = at(cx, h, options, Nm::Port)?;
    if !cx.to_boolean(port) {
        port = if cx.to_boolean(default_port) {
            default_port
        } else {
            Local::int32(80)
        };
    }
    let mut host = at(cx, h, options, Nm::Hostname)?;
    if !check_host(cx, host, "options.hostname")? {
        host = at(cx, h, options, Nm::Host)?;
        if !check_host(cx, host, "options.host")? {
            host = cx.key("localhost").value();
        }
    }
    put(cx, h, options, Nm::Port, port)?;
    put(cx, h, options, Nm::Host, host)?;

    let is_bare = at(cx, h, options, Nm::SetDefaultHeaders)?.as_bool() == Some(false);
    let set_host = at(cx, h, options, Nm::SetHost)?;
    let sets_host = match set_host.is_undefined() {
        true => !is_bare,
        false => cx.to_boolean(set_host),
    };
    if is_bare {
        for name in [Nm::RemovedConnection_, Nm::RemovedContLen_, Nm::RemovedTe_] {
            put(cx, h, this, name, yes)?;
        }
    }
    let socket_path = at(cx, h, options, Nm::SocketPath)?;
    fill(cx, h, It::ClientFieldsA, this, &[agent, socket_path])?;
    let timeout = at(cx, h, options, Nm::Timeout)?;
    if !timeout.is_undefined() {
        let timeout = timer_duration(cx, h, timeout, "timeout")?;
        put(cx, h, this, Nm::Timeout, timeout)?;
    }
    // (the abort of a signal that is over comes before the checks below, as in node)
    let signal = at(cx, h, options, Nm::Signal)?;
    if cx.to_boolean(signal) {
        let stream = h.item(cx, It::Stream);
        let f = read(cx, stream, "addAbortSignal")?;
        cx.call(f, stream, &[signal, this])?;
        let key = h.key(cx, Nm::Signal)?;
        cx.delete(own, key)?;
    }

    let method = method_of(cx, h, options)?;
    let max = at(cx, h, options, Nm::MaxHeaderSize)?;
    if !max.is_undefined() {
        let limits = (0.0, 9_007_199_254_740_991.0);
        validate::integer(cx, max, "maxHeaderSize".into(), limits)?;
    }
    let insecure = at(cx, h, options, Nm::InsecureHttpParser)?;
    if !insecure.is_undefined() {
        validate::boolean(cx, insecure, "options.insecureHTTPParser".into())?;
    }
    let validation = validation_of(cx, h, options, insecure)?;
    let joins = at(cx, h, options, Nm::JoinDuplicateHeaders)?;
    if !joins.is_undefined() {
        validate::boolean(cx, joins, "options.joinDuplicateHeaders".into())?;
    }

    let is_bodiless = with_text(cx, method, is_bodiless)?;
    let bare_host = host_text(cx, host)?;
    let number = match port.as_int32() {
        Some(n) => f64::from(n),
        None => cx.to_number(port)?,
    };
    let is_default = default_port.as_number() == Some(number);
    let authority = if is_default {
        bare_host
    } else {
        let (colon, port) = (cx.new_string(":")?, cx.to_string(port)?);
        cx.concat_all(&[bare_host, colon, port])?
    };
    let values = [
        method.into(),
        max,
        insecure,
        validation,
        joins,
        path,
        no,
        null,
        no,
        null,
        no,
        null,
        null,
        no,
        host,
        protocol,
        no,
        authority.into(),
        null,
    ];
    fill(cx, h, It::ClientFieldsB, this, &values)?;
    if cx.to_boolean(cb) {
        once(cx, h, this, Nm::Response, cb)?;
    }
    if is_bodiless {
        put(cx, h, this, Nm::ChunkedByDefault, no)?;
    }
    if has_agent {
        // An agent that keeps no socket: the connection closes behind the response.
        let stays = is_on(cx, h, agent, Nm::KeepAlive)?
            || at(cx, h, agent, Nm::MaxSockets)?
                .as_number()
                .is_some_and(f64::is_finite);
        put(cx, h, this, Nm::Last_, Local::boolean(!stays))?;
        put(cx, h, this, Nm::ShouldKeepAlive, Local::boolean(stays))?;
    }

    let to = proxy::Target {
        host: bare_host,
        port,
    };
    set_all_headers(cx, h, this, options, (host, authority, sets_host), &to)?;
    let unique = at(cx, h, options, Nm::UniqueHeaders)?;
    if !unique.is_undefined() {
        let unique = outgoing::unique_headers(cx, h, unique)?;
        put(cx, h, this, It::KUniqueHeaders, unique)?;
    }

    if has_agent {
        agent::start(cx, h, agent, this, own)?;
    } else {
        put(cx, h, this, Nm::Last_, yes)?;
        put(cx, h, this, Nm::ShouldKeepAlive, no)?;
        connect(cx, h, this, own)?;
    }
    tell_request(cx, "http.client.request.created", this)
}

/// The host for the header Host: an IPv6 address goes into brackets.
fn host_text<'s>(cx: &mut Cx<'s>, host: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let host = cx.to_string(host)?;
    let is_v6 = with_text(cx, host, |t| match t {
        JsStr::Latin1(t) => {
            t.first() != Some(&b'[') && t.iter().filter(|b| **b == b':').count() > 1
        }
        JsStr::Utf16(t) => t.first() != Some(&0x5b) && t.iter().filter(|u| **u == 0x3a).count() > 1,
    })?;
    if !is_v6 {
        return Ok(host);
    }
    let (open, close) = (cx.new_string("[")?, cx.new_string("]")?);
    cx.concat_all(&[open, host, close])
}

/// `this.getHeader(name)`; `name` is in lower case.
pub(super) fn header<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    name: &str,
) -> JsResult<Local<'s>> {
    let f = at(cx, h, this, Nm::GetHeader)?;
    let key = cx.key(name);
    if !cx.runs_host(f, outgoing::get_header) {
        return super::send_to(cx, f, this, Nm::GetHeader, &[key.value()]);
    }
    let headers = at(cx, h, this, It::KOutHeaders)?;
    if headers.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    let entry = cx.read_prop(headers, key)?;
    if entry.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    super::incoming::nth(cx, entry, 1)
}

/// `this.setHeader(name, value)`.
pub(super) fn set_header<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    name: Local<'s>,
    value: Local<'s>,
) -> JsResult<()> {
    let f = at(cx, h, this, Nm::SetHeader)?;
    if cx.runs_host(f, outgoing::set_header) {
        return outgoing::set_one(cx, h, this, name, value);
    }
    super::send_to(cx, f, this, Nm::SetHeader, &[name, value])?;
    Ok(())
}

/// `this._storeHeader(this.method + ' ' + this.path + ' HTTP/1.1\r\n', headers)`.
fn store_head<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, headers: Local<'s>) -> JsResult<()> {
    let (method, path) = (at(cx, h, this, Nm::Method)?, at(cx, h, this, Nm::Path)?);
    let parts = [
        cx.to_string(method)?,
        cx.new_string(" ")?,
        cx.to_string(path)?,
        cx.new_string(" HTTP/1.1\r\n")?,
    ];
    let line = cx.concat_all(&parts)?.into();
    let f = at(cx, h, this, Nm::StoreHeader_)?;
    if cx.runs_host(f, outgoing::store_header) {
        return outgoing::store_head(cx, h, this, line, headers);
    }
    super::send_to(cx, f, this, Nm::StoreHeader_, &[line, headers])?;
    Ok(())
}

/// The headers of the options, then Host and Authorization. The head is made now for a list, and with 'Expect'.
fn set_all_headers<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    options: Local<'s>,
    (host, authority, sets_host): (Local<'s>, Local<'s, JsString>, bool),
    to: &proxy::Target<'s>,
) -> JsResult<()> {
    let headers = at(cx, h, options, Nm::Headers)?;
    if cx.is_array(headers) {
        proxy::rewrite(cx, h, this, options, to, proxy::Given::List(headers))?;
        return store_head(cx, h, this, headers);
    }
    if cx.to_boolean(headers) {
        set_each_header(cx, h, this, headers)?;
    }
    let user_host = header(cx, h, this, "host")?;
    if sets_host && cx.to_boolean(host) && !cx.to_boolean(user_host) {
        let name = cx.key("Host").value();
        set_header(cx, h, this, name, authority.into())?;
    }
    let auth = at(cx, h, options, Nm::Auth)?;
    if cx.to_boolean(auth) {
        let have = header(cx, h, this, "authorization")?;
        if !cx.to_boolean(have) {
            let value = basic(cx, h, auth)?;
            let name = cx.key("Authorization").value();
            set_header(cx, h, this, name, value)?;
        }
    }
    let expect = header(cx, h, this, "expect")?;
    let is_now = cx.to_boolean(expect);
    if is_now && is_on(cx, h, this, Nm::Header_)? {
        return Err(errors::throw_with(cx, Code::HttpHeadersSent, &["render"]));
    }
    proxy::rewrite(cx, h, this, options, to, proxy::Given::Host(user_host))?;
    if is_now {
        let headers = at(cx, h, this, It::KOutHeaders)?;
        store_head(cx, h, this, headers)?;
    }
    Ok(())
}

/// `this.setHeader(key, headers[key])` for each key of `headers`.
fn set_each_header<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    headers: Local<'s>,
) -> JsResult<()> {
    let from = cx.to_object(headers)?;
    let mut fields = [(cx.key("a"), Local::undefined()); MOST_FIELDS];
    if let Some(n) = cx.own_enumerable_fields(from, &mut fields)
        // (the check of another value can run code, which can change `headers`)
        && fields.iter().take(n).all(|(_, v)| v.is_string() || v.is_number())
    {
        for (name, value) in fields.iter().take(n) {
            set_header(cx, h, this, name.value(), *value)?;
        }
        return Ok(());
    }
    let keys = keys_of(cx, from)?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        let name = cx.dense_element(keys, i).unwrap_or(Local::undefined());
        let key = cx.to_property_key(name)?;
        let value = cx.get(from, key)?;
        set_header(cx, h, this, name, value)?;
    }
    Ok(())
}

/// `'Basic ' + Buffer.from(auth).toString('base64')`.
pub(super) fn basic<'s>(cx: &mut Cx<'s>, h: H<'s>, auth: Local<'s>) -> JsResult<Local<'s>> {
    let k = keep_of(cx, h)?;
    let buffer = module(cx, k, "node:buffer")?;
    let class = read(cx, buffer, "Buffer")?;
    let from = read(cx, class, "from")?;
    let bytes = cx.call(from, class, &[auth])?;
    let to_string = read(cx, bytes, "toString")?;
    let base64 = cx.key("base64").value();
    let text = cx.call(to_string, bytes, &[base64])?;
    let (head, text) = (cx.new_string("Basic ")?, cx.to_string(text)?);
    Ok(cx.string_concat(head, text)?.into())
}

/// The socket of a request with no agent.
fn connect<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    own: Local<'s, JsObject>,
) -> JsResult<()> {
    let mut options: Local<'s> = own.into();
    let path = at(cx, h, options, Nm::Path)?;
    let socket_path = at(cx, h, options, Nm::SocketPath)?;
    if cx.to_boolean(path) || cx.to_boolean(socket_path) {
        // (node: `{ ...options }`, an object with a prototype)
        let copy = cx.new_object();
        copy_into(cx, copy, options)?;
        options = copy.into();
        // `path` is that of a local socket for node:net, not that of the request.
        let path = if cx.to_boolean(socket_path) {
            socket_path
        } else {
            Local::undefined()
        };
        put(cx, h, options, Nm::Path, path)?;
    }
    let f = at(cx, h, options, Nm::CreateConnection)?;
    if !f.is_callable() {
        let net = net_module(cx, h)?;
        let socket = send(cx, h, net, Nm::CreateConnection, &[options])?;
        send(cx, h, this, Nm::OnSocket, &[socket])?;
        return Ok(());
    }
    let done = closure(cx, h, on_create, ("", 0), &[this, Local::boolean(false)]);
    let made = match cx.call(f, options, &[options, done]) {
        Ok(socket) if cx.to_boolean(socket) => [Local::null(), socket],
        Ok(_) => return Ok(()),
        Err(t) => [cx.catch_exception(t)?, Local::undefined()],
    };
    if let Err(t) = call(cx, done, &made) {
        // (node: the `catch` around `createConnection` gets what `onSocket` throws, and its callback runs only once)
        cx.catch_exception(t)?;
    }
    Ok(())
}

/// `once((err, socket) => ..)`: what `createConnection` of the program gave, or told its callback.
fn on_create<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    if state.item(cx, 2u64).as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    state.put(cx, 2u64, Local::boolean(true))?;
    let req = state.item(cx, 1u64);
    let (err, socket) = (args.get(0), args.get(1));
    if cx.to_boolean(err) {
        let later = closure(cx, h, error_later, ("", 0), &[req, err]);
        tick(cx, h, &[later])?;
    } else {
        send(cx, h, req, Nm::OnSocket, &[socket])?;
    }
    Ok(Local::undefined())
}

fn error_later<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let (req, err) = (state.item(cx, 1u64), state.item(cx, 2u64));
    emit_error(cx, h, req, err)?;
    Ok(Local::undefined())
}

// ---- the methods ----------------------------------------------------------------------------------------------

/// What the steps of a method give. (`gc-lint` knows a type by its name alone: this one stands nowhere else in the crate.)
type Nil<'s> = JsResult<Local<'s>>;

fn get_path_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, _args: Args<'s>) -> Nil<'s> {
    at(cx, h, this, It::KPath)
}

fn set_path_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, args: Args<'s>) -> Nil<'s> {
    let path = check_path(cx, args.get(0))?;
    put(cx, h, this, It::KPath, path)?;
    Ok(Local::undefined())
}

/// `_finish()`: all is written.
fn finish_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, args: Args<'s>) -> Nil<'s> {
    outgoing::finish_steps(cx, h, this, args)?;
    perf_hooks::start(cx, this, ("HttpClient", Type::Http), |cx| {
        let path = at(cx, h, this, Nm::Path)?;
        let url = if is_on(cx, h, this, It::KProxyRewritten)? {
            path
        } else {
            let (protocol, host) = (
                at(cx, h, this, Nm::Protocol)?,
                at(cx, h, this, It::KAuthority)?,
            );
            let mut url = cx.to_string(protocol)?;
            let slashes = cx.new_string("//")?;
            for part in [slashes.into(), host, path] {
                let part = cx.to_string(part)?;
                url = cx.string_concat(url, part)?;
            }
            url.into()
        };
        let f = read(cx, this, "getHeaders")?;
        let headers = cx.call(f, this, &[])?;
        let method = at(cx, h, this, Nm::Method)?;
        perf_part(
            cx,
            "req",
            [("method", method), ("url", url), ("headers", headers)],
        )
    })?;
    tell_request(cx, "http.client.request.start", this)?;
    Ok(Local::undefined())
}

fn implicit_header_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> Nil<'s> {
    if is_on(cx, h, this, Nm::Header_)? {
        return Err(errors::throw_with(cx, Code::HttpHeadersSent, &["render"]));
    }
    let headers = at(cx, h, this, It::KOutHeaders)?;
    store_head(cx, h, this, headers)?;
    Ok(Local::undefined())
}

fn abort_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, _args: Args<'s>) -> Nil<'s> {
    if is_on(cx, h, this, Nm::Aborted)? {
        return Ok(Local::undefined());
    }
    put(cx, h, this, Nm::Aborted, Local::boolean(true))?;
    let f = listener(cx, h, It::EmitAbortNt)?;
    tick(cx, h, &[f, this])?;
    send(cx, h, this, Nm::Destroy, &[])?;
    Ok(Local::undefined())
}

fn emit_abort_nt_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, _this: Local<'s>, args: Args<'s>) -> Nil<'s> {
    emit(cx, h, args.get(0), Nm::Abort, &[])?;
    Ok(Local::undefined())
}

fn destroy_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, args: Args<'s>) -> Nil<'s> {
    if is_on(cx, h, this, Nm::Destroyed)? {
        return Ok(this);
    }
    put(cx, h, this, Nm::Destroyed, Local::boolean(true))?;
    let res = at(cx, h, this, Nm::Res)?;
    if cx.to_boolean(res) {
        send(cx, h, res, Nm::Dump_, &[])?;
    }
    // All is sent and all has come: the socket is on its way back to the agent, and an error on it would have no
    // listener.
    if is_on(cx, h, this, Nm::WritableFinished)? {
        let res = at(cx, h, this, Nm::Res)?;
        let whole = at_if(cx, h, res, Nm::Complete)?;
        if cx.to_boolean(whole) {
            return Ok(this);
        }
    }
    let err = args.get(0);
    put(cx, h, this, It::KError, err)?;
    let socket = at(cx, h, this, Nm::Socket)?;
    if !socket.is_undefined_or_null() {
        send(cx, h, socket, Nm::Destroy, &[err])?;
    }
    Ok(this)
}

/// `_deferToConnect(method, args)`: calls a method of the socket once it is there and can write.
fn defer<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    method: Local<'s>,
    args: Local<'s>,
) -> JsResult<()> {
    let socket = at(cx, h, this, Nm::Socket)?;
    if cx.to_boolean(socket) {
        return call_or_wait(cx, h, this, method, args);
    }
    let later = closure(
        cx,
        h,
        on_deferred_socket,
        ("onSocket", 0),
        &[this, method, args],
    );
    once(cx, h, this, Nm::Socket, later)
}

fn defer_to_connect_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> Nil<'s> {
    defer(cx, h, this, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

fn on_deferred_socket<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let [req, method, list] = [1u64, 2, 3].map(|i| state.item(cx, i));
    call_or_wait(cx, h, req, method, list)?;
    Ok(Local::undefined())
}

fn call_or_wait<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    req: Local<'s>,
    method: Local<'s>,
    args: Local<'s>,
) -> JsResult<()> {
    let socket = at(cx, h, req, Nm::Socket)?;
    if is_on(cx, h, socket, Nm::Writable)? {
        return call_on_socket(cx, h, req, method, args);
    }
    let later = closure(
        cx,
        h,
        on_deferred_connect,
        ("callSocketMethod", 0),
        &[req, method, args],
    );
    once(cx, h, socket, Nm::Connect, later)
}

fn on_deferred_connect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let [req, method, list] = [1u64, 2, 3].map(|i| state.item(cx, i));
    call_on_socket(cx, h, req, method, list)?;
    Ok(Local::undefined())
}

/// `if (method) ReflectApply(req.socket[method], req.socket, args)`.
fn call_on_socket<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    req: Local<'s>,
    method: Local<'s>,
    args: Local<'s>,
) -> JsResult<()> {
    if !cx.to_boolean(method) {
        return Ok(());
    }
    let socket = at(cx, h, req, Nm::Socket)?;
    let key = cx.to_property_key(method)?;
    let f = cx.get_v(socket, key)?;
    if !f.is_callable() {
        return Err(cx.throw_type_error("Function.prototype.apply was called on undefined"));
    }
    let mut list = [Local::undefined(); 8];
    let n = usize::try_from(length(cx, args)?)
        .unwrap_or(list.len())
        .min(list.len());
    for (i, to) in (0u64..).zip(list.iter_mut().take(n)) {
        *to = super::incoming::nth(cx, args, i)?;
    }
    cx.call(f, socket, list.get(..n).unwrap_or_default())?;
    Ok(())
}

fn set_no_delay_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, args: Args<'s>) -> Nil<'s> {
    defer_method(cx, h, this, "setNoDelay", &[args.get(0)])
}

fn set_socket_keep_alive_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> Nil<'s> {
    defer_method(cx, h, this, "setKeepAlive", &[args.get(0), args.get(1)])
}

/// `this._deferToConnect(name, args)`.
fn defer_method<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    name: &str,
    args: &[Local<'s>],
) -> Nil<'s> {
    let (name, args) = (cx.key(name).value(), cx.create_array_from_list(args)?);
    send(cx, h, this, Nm::DeferToConnect_, &[name, args.into()])?;
    Ok(Local::undefined())
}

fn set_timeout_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, args: Args<'s>) -> Nil<'s> {
    if is_on(cx, h, this, Nm::Ended_)? {
        return Ok(this);
    }
    listen_timeout(cx, h, this)?;
    let ms = timer_duration(cx, h, args.get(0), "msecs")?;
    if cx.to_boolean(args.get(1)) {
        once(cx, h, this, Nm::Timeout, args.get(1))?;
    }
    let socket = at(cx, h, this, Nm::Socket)?;
    if cx.to_boolean(socket) {
        set_socket_timeout(cx, h, socket, ms)?;
    } else {
        let later = closure(cx, h, on_timed_socket, ("", 1), &[ms]);
        once(cx, h, this, Nm::Socket, later)?;
    }
    Ok(this)
}

fn on_timed_socket<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let ms = state.item(cx, 1u64);
    set_socket_timeout(cx, h, args.get(0), ms)?;
    Ok(Local::undefined())
}

/// `setSocketTimeout(sock, ms)`: the time counts from the connect on.
fn set_socket_timeout<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    socket: Local<'s>,
    ms: Local<'s>,
) -> JsResult<()> {
    if is_on(cx, h, socket, Nm::Connecting)? {
        let later = closure(cx, h, on_timed_connect, ("", 0), &[socket, ms]);
        return once(cx, h, socket, Nm::Connect, later);
    }
    send(cx, h, socket, Nm::SetTimeout, &[ms])?;
    Ok(())
}

fn on_timed_connect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let (socket, ms) = (state.item(cx, 1u64), state.item(cx, 2u64));
    send(cx, h, socket, Nm::SetTimeout, &[ms])?;
    Ok(Local::undefined())
}

fn clear_timeout_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, args: Args<'s>) -> Nil<'s> {
    send(cx, h, this, Nm::SetTimeout, &[Local::int32(0), args.get(0)])?;
    Ok(Local::undefined())
}

/// `listenSocketTimeout(req)`: 'timeout' of the socket is one of the request.
fn listen_timeout<'s>(cx: &mut Cx<'s>, h: H<'s>, req: Local<'s>) -> JsResult<()> {
    if is_on(cx, h, req, Nm::TimeoutCb)? {
        return Ok(());
    }
    let f = listener(cx, h, It::RequestTimeout)?;
    put(cx, h, req, Nm::TimeoutCb, f)?;
    let socket = at(cx, h, req, Nm::Socket)?;
    if cx.to_boolean(socket) {
        return once(cx, h, socket, Nm::Timeout, f);
    }
    let later = closure(cx, h, on_listened_socket, ("", 1), &[]);
    on(cx, h, req, Nm::Socket, later)
}

fn on_listened_socket<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, _) = bound(cx, &args)?;
    let f = listener(cx, h, It::RequestTimeout)?;
    once(cx, h, args.get(0), Nm::Timeout, f)?;
    Ok(Local::undefined())
}

fn request_timeout_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> Nil<'s> {
    let req = at(cx, h, this, Nm::HttpMessage_)?;
    if cx.to_boolean(req) {
        emit(cx, h, req, Nm::Timeout, &[])?;
    }
    Ok(Local::undefined())
}

// ---- the socket is there --------------------------------------------------------------------------------------

/// `req.onSocket(socket, err)`.
pub(super) fn give_socket<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    req: Local<'s>,
    socket: Local<'s>,
    err: Local<'s>,
) -> JsResult<()> {
    let f = at(cx, h, req, Nm::OnSocket)?;
    if cx.runs_host(f, on_socket_method) {
        return on_socket(cx, h, req, socket, err);
    }
    let args = [socket, err];
    let n = if err.is_undefined() { 1 } else { 2 };
    super::send_to(cx, f, req, Nm::OnSocket, args.get(..n).unwrap_or_default())?;
    Ok(())
}

fn on_socket<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    socket: Local<'s>,
    err: Local<'s>,
) -> JsResult<()> {
    // An error before the next tick (a block list) is one of the request too.
    if cx.to_boolean(socket) && !cx.to_boolean(err) {
        put(cx, h, socket, Nm::HttpMessage_, this)?;
        let f = listener(cx, h, It::SocketError)?;
        on(cx, h, socket, Nm::Error, f)?;
    }
    let f = listener(cx, h, It::OnSocketNt)?;
    tick(cx, h, &[f, this, socket, err])
}

fn on_socket_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, args: Args<'s>) -> Nil<'s> {
    on_socket(cx, h, this, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

fn on_socket_nt_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, _this: Local<'s>, args: Args<'s>) -> Nil<'s> {
    let (req, socket, err) = (args.get(0), args.get(1), args.get(2));
    let has_error = cx.to_boolean(err);
    if !has_error && !is_on(cx, h, req, Nm::Destroyed)? {
        tick_on_socket(cx, h, req, socket)?;
        send(cx, h, req, Nm::Flush_, &[])?;
        return Ok(Local::undefined());
    }
    put(cx, h, req, Nm::Destroyed, Local::boolean(true))?;
    if cx.to_boolean(socket) {
        let is_free =
            !has_error && is_on(cx, h, req, Nm::Agent)? && !is_on(cx, h, socket, Nm::Destroyed)?;
        if !is_free {
            let e = error_or_own(cx, h, req, err)?;
            let socket_now = send(cx, h, socket, Nm::Destroy, &[e])?;
            let done = closure(cx, h, on_destroyed, ("", 1), &[req, socket, err]);
            let finished = h.item(cx, It::Finished);
            call(cx, finished, &[socket_now, done])?;
            return Ok(Local::undefined());
        }
        emit(cx, h, socket, Nm::Free, &[])?;
        let f = listener(cx, h, It::SocketError)?;
        off(cx, h, socket, Nm::Error, f)?;
    }
    let e = error_or_own(cx, h, req, err)?;
    end_request(cx, h, req, socket, e)?;
    Ok(Local::undefined())
}

/// `err || req[kError]`.
fn error_or_own<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    req: Local<'s>,
    err: Local<'s>,
) -> JsResult<Local<'s>> {
    match cx.to_boolean(err) {
        true => Ok(err),
        false => at(cx, h, req, It::KError),
    }
}

/// The socket of a request that ended before it got it is at its end.
fn on_destroyed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let [req, socket, err] = [1u64, 2, 3].map(|i| state.item(cx, i));
    let mut e = args.get(0);
    if has_code(cx, e, b"ERR_STREAM_PREMATURE_CLOSE")? {
        e = Local::null();
    }
    let e = if cx.to_boolean(e) { e } else { err };
    end_request(cx, h, req, socket, e)?;
    Ok(Local::undefined())
}

/// `err?.code === code`.
pub(super) fn has_code<'s>(cx: &mut Cx<'s>, err: Local<'s>, code: &[u8]) -> JsResult<bool> {
    if err.is_undefined_or_null() {
        return Ok(false);
    }
    match read(cx, err, "code")?.as_string() {
        Some(s) => with_text(cx, s, |t| matches!(t, JsStr::Latin1(t) if t == code)),
        None => Ok(false),
    }
}

/// `_destroy(req, err)` of `onSocketNT`: 'error' if nobody told it yet, and 'close'.
fn end_request<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    req: Local<'s>,
    socket: Local<'s>,
    mut err: Local<'s>,
) -> JsResult<()> {
    if !cx.to_boolean(err) && !is_on(cx, h, req, Nm::Aborted)? {
        err = reset_error(cx, "socket hang up")?;
    }
    if cx.to_boolean(err) && !has_code(cx, err, b"ERR_PROXY_TUNNEL")? {
        let told = at_if(cx, h, socket, Nm::HadError_)?;
        if !cx.to_boolean(told) {
            emit_error(cx, h, req, err)?;
        }
    }
    close_request(cx, h, req)
}

/// `req._closed = true; req.emit('close')`.
fn close_request<'s>(cx: &mut Cx<'s>, h: H<'s>, req: Local<'s>) -> JsResult<()> {
    put(cx, h, req, Nm::Closed_, Local::boolean(true))?;
    emit(cx, h, req, Nm::Close, &[])?;
    Ok(())
}

/// `new HTTPClientAsyncResource('HTTPINCOMINGMESSAGE', req)`: only a hook of `node:async_hooks` sees it.
fn resource_of<'s>(cx: &mut Cx<'s>, req: Local<'s>) -> JsResult<Local<'s>> {
    if !shared(cx)?.hooks.is_on() {
        return Ok(Local::undefined());
    }
    let o = cx.new_object();
    let kind = cx.key("HTTPINCOMINGMESSAGE").value();
    define(cx, o, "type", kind)?;
    define(cx, o, "req", req)?;
    Ok(o.into())
}

/// `tickOnSocket(req, socket)`: a parser for the response, the listeners, and 'socket'.
fn tick_on_socket<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    req: Local<'s>,
    socket: Local<'s>,
) -> JsResult<()> {
    let pool = h.item(cx, It::Parsers);
    let parser = send(cx, h, pool, Nm::Alloc, &[])?;
    put(cx, h, req, Nm::Socket, socket)?;
    let validation = at(cx, h, req, Nm::HttpValidation)?;
    let insecure = at(cx, h, req, Nm::InsecureHttpParser)?;
    let flags = common::lenient_flags(cx, validation, insecure)?;
    let max = at(cx, h, req, Nm::MaxHeaderSize)?;
    let max = max.as_number().unwrap_or(0.0) as u64;
    if let Some(id) = parser::id_of(cx, h, parser)? {
        let resource = resource_of(cx, req)?;
        let none = Local::undefined();
        parser::start(
            cx,
            h,
            (parser, id),
            Kind::Response,
            resource,
            (max, flags),
            none,
        )?;
    }
    put(cx, h, parser, Nm::Socket, socket)?;
    put(cx, h, parser, Nm::Outgoing, req)?;
    put(cx, h, req, Nm::Parser, parser)?;
    put(cx, h, socket, Nm::Parser, parser)?;
    put(cx, h, socket, Nm::HttpMessage_, req)?;
    let most = at(cx, h, req, Nm::MaxHeadersCount)?;
    if most.is_number() {
        let most = cx.to_int32(most)?.wrapping_shl(1);
        put(cx, h, parser, Nm::MaxHeaderPairs, Local::int32(most))?;
    }
    let joins = at(cx, h, req, Nm::JoinDuplicateHeaders)?;
    put(cx, h, parser, Nm::JoinDuplicateHeaders, joins)?;
    let f = listener(cx, h, It::ParserIncoming)?;
    put(cx, h, parser, Nm::OnIncoming, f)?;
    for (event, f) in [
        (Nm::Data, It::SocketData),
        (Nm::End, It::SocketEnd),
        (Nm::Close, It::SocketClose),
        (Nm::Drain, It::OnDrain),
    ] {
        let f = listener(cx, h, f)?;
        on(cx, h, socket, event, f)?;
    }
    let mut is_timed = !at(cx, h, req, Nm::Timeout)?.is_undefined();
    if !is_timed {
        let agent = at(cx, h, req, Nm::Agent)?;
        let options = at_if(cx, h, agent, Nm::Options)?;
        let timeout = at_if(cx, h, options, Nm::Timeout)?;
        is_timed = cx.to_boolean(timeout);
    }
    if is_timed {
        listen_timeout(cx, h, req)?;
    }
    emit(cx, h, req, Nm::Socket, &[socket])?;
    Ok(())
}

// ---- the listeners on the socket ------------------------------------------------------------------------------

fn on_drain_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, _args: Args<'s>) -> Nil<'s> {
    let message = at(cx, h, this, Nm::HttpMessage_)?;
    if cx.to_boolean(message)
        && !is_on(cx, h, message, Nm::Finished)?
        && is_on(cx, h, message, It::KNeedDrain)?
    {
        put(cx, h, message, It::KNeedDrain, Local::boolean(false))?;
        emit(cx, h, message, Nm::Drain, &[])?;
    }
    Ok(Local::undefined())
}

/// `parser.finish(); freeParser(parser, req, socket)`.
fn end_parser<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    parser: Local<'s>,
    req: Local<'s>,
    socket: Local<'s>,
) -> JsResult<()> {
    match parser::id_of(cx, h, parser)? {
        Some(id) => {
            parser::feed_end(cx, h, (parser, id))?;
        }
        None => {
            send(cx, h, parser, Nm::Finish, &[])?;
        }
    }
    common::free_parser(cx, h, parser, req, socket)
}

/// `req.socket._hadError`, which becomes true: was it?
fn had_error<'s>(cx: &mut Cx<'s>, h: H<'s>, req: Local<'s>) -> JsResult<bool> {
    let socket = at(cx, h, req, Nm::Socket)?;
    let had = is_on(cx, h, socket, Nm::HadError_)?;
    if !had {
        put(cx, h, socket, Nm::HadError_, Local::boolean(true))?;
    }
    Ok(had)
}

fn socket_close_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, _args: Args<'s>) -> Nil<'s> {
    let req = at(cx, h, this, Nm::HttpMessage_)?;
    // (read now: the listeners below can take it away)
    let parser = at(cx, h, this, Nm::Parser)?;
    let res = at(cx, h, req, Nm::Res)?;
    put(cx, h, req, Nm::Destroyed, Local::boolean(true))?;
    if cx.to_boolean(res) {
        if !is_on(cx, h, res, Nm::Complete)? {
            let e = reset_error(cx, "aborted")?;
            send(cx, h, res, Nm::Destroy, &[e])?;
        }
        close_request(cx, h, req)?;
        if !is_on(cx, h, res, Nm::Aborted)? && is_on(cx, h, res, Nm::Readable)? {
            send(cx, h, res, Nm::Push, &[Local::null()])?;
        }
    } else {
        if !had_error(cx, h, req)? {
            let e = reset_error(cx, "socket hang up")?;
            emit_error(cx, h, req, e)?;
        }
        close_request(cx, h, req)?;
    }
    let queue = at(cx, h, req, Nm::OutputData)?;
    if cx.to_boolean(queue) && cx.array_length(queue) != Some(0) {
        cx.put(queue, "length", Local::int32(0))?;
    }
    if cx.to_boolean(parser) {
        end_parser(cx, h, parser, req, this)?;
    }
    Ok(Local::undefined())
}

/// Takes the listeners for bytes and for the end off `socket`.
fn stop_listening<'s>(cx: &mut Cx<'s>, h: H<'s>, socket: Local<'s>) -> JsResult<()> {
    for (event, f) in [(Nm::Data, It::SocketData), (Nm::End, It::SocketEnd)] {
        let f = listener(cx, h, f)?;
        off(cx, h, socket, event, f)?;
    }
    Ok(())
}

fn socket_error_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, args: Args<'s>) -> Nil<'s> {
    let req = at(cx, h, this, Nm::HttpMessage_)?;
    if cx.to_boolean(req) {
        put(cx, h, this, Nm::HadError_, Local::boolean(true))?;
        emit_error(cx, h, req, args.get(0))?;
    }
    let parser = at(cx, h, this, Nm::Parser)?;
    if cx.to_boolean(parser) {
        end_parser(cx, h, parser, req, this)?;
    }
    stop_listening(cx, h, this)?;
    send(cx, h, this, Nm::Destroy, &[])?;
    Ok(Local::undefined())
}

fn socket_end_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, _args: Args<'s>) -> Nil<'s> {
    let req = at(cx, h, this, Nm::HttpMessage_)?;
    let parser = at(cx, h, this, Nm::Parser)?;
    if !is_on(cx, h, req, Nm::Res)? && !had_error(cx, h, req)? {
        let e = reset_error(cx, "socket hang up")?;
        emit_error(cx, h, req, e)?;
    }
    if cx.to_boolean(parser) {
        end_parser(cx, h, parser, req, this)?;
    }
    send(cx, h, this, Nm::Destroy, &[])?;
    Ok(Local::undefined())
}

fn socket_data_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, args: Args<'s>) -> Nil<'s> {
    let bytes = args.get(0);
    let req = at(cx, h, this, Nm::HttpMessage_)?;
    let parser = at(cx, h, this, Nm::Parser)?;
    if !cx.to_boolean(parser) || !at(cx, h, parser, Nm::Socket)?.is_same_bits(&this) {
        return Err(assertion(cx));
    }
    let ret = send(cx, h, parser, Nm::Execute, &[bytes])?;
    if ret.is_object() {
        common::prepare_error_of(cx, ret, parser, bytes)?;
        common::free_parser(cx, h, parser, req, this)?;
        stop_listening(cx, h, this)?;
        send(cx, h, this, Nm::Destroy, &[])?;
        had_error(cx, h, req)?;
        emit_error(cx, h, req, ret)?;
        return Ok(Local::undefined());
    }
    let res = at(cx, h, parser, Nm::Incoming)?;
    if res.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    if is_on(cx, h, res, Nm::Upgrade)? {
        upgrade(cx, h, this, (req, parser, res), (bytes, ret))?;
    } else if is_on(cx, h, res, Nm::Complete)? {
        let status = at(cx, h, res, Nm::StatusCode)?;
        // Behind a 1xx the real response comes: the parser stays.
        if !is_informational(status) {
            stop_listening(cx, h, this)?;
            let f = listener(cx, h, It::OnDrain)?;
            off(cx, h, this, Nm::Drain, f)?;
            common::free_parser(cx, h, parser, req, this)?;
        }
    }
    Ok(Local::undefined())
}

/// The answer to CONNECT, or a 101: from here on the socket belongs to the program. `parsed`: the count of the bytes
/// of the head; those behind it are not ours.
fn upgrade<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    socket: Local<'s>,
    (req, parser, res): (Local<'s>, Local<'s>, Local<'s>),
    (bytes, parsed): (Local<'s>, Local<'s>),
) -> JsResult<()> {
    put(cx, h, req, Nm::Res, res)?;
    stop_listening(cx, h, socket)?;
    let f = listener(cx, h, It::OnDrain)?;
    off(cx, h, socket, Nm::Drain, f)?;
    let timeout_cb = at(cx, h, req, Nm::TimeoutCb)?;
    if cx.to_boolean(timeout_cb) {
        off(cx, h, socket, Nm::Timeout, timeout_cb)?;
    }
    let f = listener(cx, h, It::ResponseTimeout)?;
    off(cx, h, socket, Nm::Timeout, f)?;
    end_parser(cx, h, parser, req, socket)?;

    let slice = read(cx, bytes, "slice")?;
    let end = read(cx, bytes, "length")?;
    let head = cx.call(slice, bytes, &[parsed, end])?;
    let is_connect = has_method(cx, h, req, b"CONNECT")?;
    let event = if is_connect { Nm::Connect } else { Nm::Upgrade };
    let name = h.item(cx, event);
    let count = send(cx, h, req, Nm::ListenerCount, &[name])?;
    if cx.to_number(count)? <= 0.0 {
        send(cx, h, socket, Nm::Destroy, &[])?;
        return Ok(());
    }
    put(cx, h, req, Nm::UpgradeOrConnect, Local::boolean(true))?;
    emit(cx, h, socket, Nm::AgentRemove, &[])?;
    for (event, f) in [(Nm::Close, It::SocketClose), (Nm::Error, It::SocketError)] {
        let f = listener(cx, h, f)?;
        off(cx, h, socket, event, f)?;
    }
    put(cx, h, socket, Nm::HttpMessage_, Local::null())?;
    put(cx, h, socket, Nm::ReadableFlowing, Local::null())?;
    emit(cx, h, req, event, &[res, socket, head])?;
    put(cx, h, req, Nm::Destroyed, Local::boolean(true))?;
    close_request(cx, h, req)
}

/// `req.method === name`.
fn has_method<'s>(cx: &mut Cx<'s>, h: H<'s>, req: Local<'s>, name: &[u8]) -> JsResult<bool> {
    match at(cx, h, req, Nm::Method)?.as_string() {
        Some(s) => with_text(cx, s, |t| matches!(t, JsStr::Latin1(t) if t == name)),
        None => Ok(false),
    }
}

/// `statusIsInformational(status)`: 1xx, but not 101.
fn is_informational(status: Local<'_>) -> bool {
    status
        .as_number()
        .is_some_and(|n| (100.0..200.0).contains(&n) && n != 101.0)
}

// ---- the response ---------------------------------------------------------------------------------------------

/// `parserOnIncomingClient(res, shouldKeepAlive)`: a head has come. The answer is that of `parser.onIncoming`.
fn parser_incoming_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> Nil<'s> {
    let (res, stays) = (args.get(0), args.get(1));
    let answer = |n: i32| Ok(Local::int32(n));
    let socket = at(cx, h, this, Nm::Socket)?;
    let req = at(cx, h, socket, Nm::HttpMessage_)?;
    let first = at(cx, h, req, Nm::Res)?;
    if cx.to_boolean(first) {
        // The server sent a second response.
        send(cx, h, socket, Nm::Destroy, &[])?;
        let parser = at(cx, h, socket, Nm::Parser)?;
        if cx.to_boolean(parser) {
            put(cx, h, parser, Nm::Incoming, first)?;
            put(cx, h, first, It::KSkipPending, Local::boolean(true))?;
        }
        return answer(0);
    }
    put(cx, h, req, Nm::Res, res)?;
    if is_on(cx, h, res, Nm::Upgrade)? {
        return answer(2);
    }
    if has_method(cx, h, req, b"CONNECT")? {
        put(cx, h, res, Nm::Upgrade, Local::boolean(true))?;
        return answer(2);
    }
    let status = at(cx, h, res, Nm::StatusCode)?;
    if is_informational(status) {
        inform(cx, h, req, res, status)?;
        return answer(1);
    }
    if !cx.to_boolean(stays)
        && is_on(cx, h, req, Nm::ShouldKeepAlive)?
        && !is_on(cx, h, req, Nm::UpgradeOrConnect)?
    {
        put(cx, h, req, Nm::ShouldKeepAlive, Local::boolean(false))?;
    }
    perf_hooks::stop(cx, req, Type::Http, |cx, o| {
        let headers = at(cx, h, res, Nm::Headers)?;
        let message = at(cx, h, res, Nm::StatusMessage)?;
        perf_answer(cx, o, [status, message, headers])
    })?;
    tell(cx, "http.client.response.finish", |cx| {
        let o = cx.new_object();
        define(cx, o, "request", req)?;
        define(cx, o, "response", res)?;
        Ok(o.into())
    })?;
    put(cx, h, req, Nm::Res, res)?;
    put(cx, h, res, Nm::Req, req)?;
    // Our listeners come first: the socket is in order before the program hears of the end.
    for (v, event, f) in [
        (res, Nm::End, It::ResponseEnd),
        (req, Nm::Finish, It::RequestFinish),
        (socket, Nm::Timeout, It::ResponseTimeout),
    ] {
        let f = listener(cx, h, f)?;
        on(cx, h, v, event, f)?;
    }
    let is_heard = !is_on(cx, h, req, Nm::Aborted)? && {
        let heard = emit(cx, h, req, Nm::Response, &[res])?;
        cx.to_boolean(heard)
    };
    if !is_heard {
        send(cx, h, res, Nm::Dump_, &[])?;
    }
    if has_method(cx, h, req, b"HEAD")? {
        return answer(1);
    }
    if at(cx, h, res, Nm::StatusCode)?.as_number() == Some(304.0) {
        put(cx, h, res, Nm::Complete, Local::boolean(true))?;
        return answer(1);
    }
    answer(0)
}

/// 'continue' and 'information' for a 1xx: the response is still to come.
fn inform<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    req: Local<'s>,
    res: Local<'s>,
    status: Local<'s>,
) -> JsResult<()> {
    put(cx, h, req, Nm::Res, Local::null())?;
    if status.as_number() == Some(100.0) {
        emit(cx, h, req, Nm::Continue, &[])?;
    }
    let info = cx.new_object();
    for name in [
        Nm::StatusCode,
        Nm::StatusMessage,
        Nm::Version,
        Nm::VersionMajor,
        Nm::VersionMinor,
        Nm::Headers,
        Nm::RawHeaders,
    ] {
        let v = at(cx, h, res, name)?;
        put(cx, h, info.into(), name, v)?;
    }
    emit(cx, h, req, Nm::Information, &[info.into()])?;
    Ok(())
}

/// `responseKeepAlive(req)`: the socket goes back to the agent, behind the 'end' listeners of the program.
fn keep_alive<'s>(cx: &mut Cx<'s>, h: H<'s>, req: Local<'s>) -> JsResult<()> {
    let socket = at(cx, h, req, Nm::Socket)?;
    let timeout_cb = at(cx, h, req, Nm::TimeoutCb)?;
    if cx.to_boolean(timeout_cb) {
        send(
            cx,
            h,
            socket,
            Nm::SetTimeout,
            &[Local::int32(0), timeout_cb],
        )?;
        put(cx, h, req, Nm::TimeoutCb, Local::null())?;
    }
    for (event, f) in [
        (Nm::Close, It::SocketClose),
        (Nm::Error, It::SocketError),
        (Nm::Data, It::SocketData),
        (Nm::End, It::SocketEnd),
    ] {
        let f = listener(cx, h, f)?;
        off(cx, h, socket, event, f)?;
    }
    let f = listener(cx, h, It::EmitFreeNt)?;
    tick(cx, h, &[f, req])?;
    put(cx, h, req, Nm::Destroyed, Local::boolean(true))?;
    let res = at(cx, h, req, Nm::Res)?;
    if cx.to_boolean(res) {
        // (`res.destroy()` must not end the socket of the next request)
        put(cx, h, res, Nm::Socket, Local::null())?;
    }
    Ok(())
}

fn emit_free_nt_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, _this: Local<'s>, args: Args<'s>) -> Nil<'s> {
    let req = args.get(0);
    close_request(cx, h, req)?;
    let socket = at(cx, h, req, Nm::Socket)?;
    if cx.to_boolean(socket) {
        emit(cx, h, socket, Nm::Free, &[])?;
    }
    Ok(Local::undefined())
}

fn response_end_steps<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, _args: Args<'s>) -> Nil<'s> {
    let req = at(cx, h, this, Nm::Req)?;
    let socket = at(cx, h, req, Nm::Socket)?;
    let detach = at(cx, h, this, It::KDetachAbort)?;
    cx.call(detach, this, &[])?;
    if cx.to_boolean(socket) {
        if is_on(cx, h, req, Nm::TimeoutCb)? {
            let f = listener(cx, h, It::RequestTimeout)?;
            off(cx, h, socket, Nm::Timeout, f)?;
        }
        let f = listener(cx, h, It::ResponseTimeout)?;
        off(cx, h, socket, Nm::Timeout, f)?;
    }
    put(cx, h, req, Nm::Ended_, Local::boolean(true))?;
    if !is_on(cx, h, req, Nm::ShouldKeepAlive)? {
        if is_on(cx, h, socket, Nm::Writable)? {
            let f = at(cx, h, socket, Nm::DestroySoon)?;
            if f.is_callable() {
                cx.call(f, socket, &[])?;
            } else {
                send(cx, h, socket, Nm::End, &[])?;
            }
        }
        if is_on(cx, h, socket, Nm::Writable)? {
            return Err(assertion(cx));
        }
    } else if is_on(cx, h, req, Nm::WritableFinished)? && !is_on(cx, h, this, Nm::Aborted)? {
        // All of the request is with the system, so the next one can use the socket.
        if !is_on(cx, h, req, Nm::Finished)? {
            return Err(assertion(cx));
        }
        keep_alive(cx, h, req)?;
    }
    Ok(Local::undefined())
}

fn response_timeout_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> Nil<'s> {
    let req = at(cx, h, this, Nm::HttpMessage_)?;
    if !cx.to_boolean(req) {
        return Ok(Local::undefined());
    }
    let res = at(cx, h, req, Nm::Res)?;
    if cx.to_boolean(res) {
        emit(cx, h, res, Nm::Timeout, &[])?;
    }
    Ok(Local::undefined())
}

/// The whole response came before the end of the request: the socket is free now.
fn request_finish_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> Nil<'s> {
    if is_on(cx, h, this, Nm::ShouldKeepAlive)?
        && is_on(cx, h, this, Nm::Ended_)?
        && !is_on(cx, h, this, Nm::Destroyed)?
    {
        keep_alive(cx, h, this)?;
    }
    Ok(Local::undefined())
}

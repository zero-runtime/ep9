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

//! One connection of a server: `connectionListenerInternal` and what hangs on it.
//!
//! ```text
//!  listen_to(server, socket)   a parser of the pool, the listeners of the socket, one record for them all ([`HttpConn`])
//!
//!  the socket is plain        ─► its handle gives the bytes to the parser (`parser.consume`): no Buffer, no 'data'
//!  'data' or 'readable' is heard, or the socket has no handle ─► on_data ─► parser.execute(buffer)
//!          │
//!          ▼
//!  on_incoming(req, stays) ─► new ServerResponse ─► assignSocket, or the queue ─► 'request'
//!  after_execute(count or Error) ─► an Error: 'clientError', else 400, 408, 413, 431
//!                                ─► an upgrade: 'upgrade' or 'connect' with the rest of the bytes
//!  on_finish (the answer is out) ─► the next answer of the queue, the end, or the keep-alive time
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_http::node::Kind;
use ep9_vm::{Args, Cx, HostFn, IntrinsicId, JsResult, JsStr, Local, PropertyDescriptor};

use super::super::super::errors::{self, Code, host};
use super::super::super::{buffer, net, shared};
use super::super::common::{self, has_word, with_text};
use super::super::{
    H, It, Nm, at, at_if, bound, closure, emit, function, is_on, keep_of, number_at, outgoing,
    parser, put, read, send, send_to, status_name, text,
};
use super::{has_listener, is_heard, message_of, on_listener, response, time_at};
use crate::node::crypto::data::Data;
use crate::node::diagnostics_channel as channels;

/// The record of a connection: the closure data of its functions. Item 0 is the record of the module.
type HttpConn<'s> = Data<'s>;

const SERVER: u64 = 1;
const SOCKET: u64 = 2;
const PARSER: u64 = 3;
/// The four listeners that an upgrade takes away.
const ON_DATA: u64 = 4;
const ON_END: u64 = 5;
const ON_CLOSE: u64 = 6;
const ON_DRAIN: u64 = 7;
/// `updateOutgoingData` for the answers of this connection; made with the first one.
const ON_PENDING: u64 = 8;
/// The bytes that wait in answers whose turn has not come.
const OUT_BYTES: u64 = 9;
const COUNT: u64 = 10;
const KEEPS_TIME: u64 = 11;
/// The requests that have no whole answer, and the answers that wait: a [`Queue`] each.
const REQUESTS: Queue = Queue(12);
const ANSWERS: Queue = Queue(15);
const ITEMS: usize = 18;

/// A queue in three items of a record: the first value, an Array with the rest, the place of its first one. Most
/// connections never have a second value.
#[derive(Clone, Copy)]
struct Queue(u64);

/// So many places of the Array can be empty before the values behind them move to a new one.
const MOST_EMPTY: u64 = 32;

impl Queue {
    fn first<'s>(self, cx: &Cx<'s>, c: HttpConn<'s>) -> Local<'s> {
        c.item(cx, self.0)
    }

    fn is_empty<'s>(self, cx: &Cx<'s>, c: HttpConn<'s>) -> bool {
        self.first(cx, c).is_undefined()
    }

    fn push<'s>(self, cx: &mut Cx<'s>, c: HttpConn<'s>, v: Local<'s>) -> JsResult<()> {
        if self.is_empty(cx, c) {
            return c.put(cx, self.0, v);
        }
        let list = match c.item(cx, self.0 + 1).as_array() {
            Some(list) => list,
            None => {
                let list = cx.new_array();
                c.put(cx, self.0 + 1, list)?;
                c.put(cx, self.0 + 2, Local::int32(0))?;
                list
            }
        };
        let n = cx.array_length(list).unwrap_or(0);
        cx.create_data_property_index_or_throw(list, n, v)
    }

    /// Takes the first value: undefined if there is none.
    fn shift<'s>(self, cx: &mut Cx<'s>, c: HttpConn<'s>) -> JsResult<Local<'s>> {
        let first = self.first(cx, c);
        let mut next = Local::undefined();
        if let Some(list) = c.item(cx, self.0 + 1).as_array() {
            let from = c.item(cx, self.0 + 2).as_number().unwrap_or(0.0) as u64;
            next = cx.dense_element(list, from).unwrap_or(next);
            cx.set_dense_item(list, from, Local::undefined());
            let (from, end) = (from + 1, cx.array_length(list).unwrap_or(0));
            if from >= end {
                c.put(cx, self.0 + 1, Local::undefined())?;
            } else if from >= MOST_EMPTY && from >= end - from {
                // (a client that always has requests waiting never comes to the end of the Array)
                let rest = cx.new_array();
                for (to, i) in (0..).zip(from..end) {
                    let v = cx.dense_element(list, i).unwrap_or(Local::undefined());
                    cx.create_data_property_index_or_throw(rest, to, v)?;
                }
                c.put(cx, self.0 + 1, rest)?;
                c.put(cx, self.0 + 2, Local::int32(0))?;
            } else {
                c.put(cx, self.0 + 2, Local::number(from as f64))?;
            }
        }
        c.put(cx, self.0, next)?;
        Ok(first)
    }

    fn last<'s>(self, cx: &Cx<'s>, c: HttpConn<'s>) -> Local<'s> {
        let list = c.item(cx, self.0 + 1).as_array();
        let last = list.and_then(|list| {
            let n = cx.array_length(list)?;
            cx.dense_element(list, n.checked_sub(1)?)
        });
        last.unwrap_or(self.first(cx, c))
    }
}

/// The record of the connection whose function runs, and that of the module.
fn conn_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(H<'s>, HttpConn<'s>)> {
    bound(cx, args)
}

// ---- the start ----------------------------------------------------------------------------------------------

/// `connectionListener(socket)`, with the server as `this`.
pub(super) fn listener_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    listen_to(cx, h, this, args.get(0))?;
    Ok(Local::undefined())
}

fn listen_to<'s>(cx: &mut Cx<'s>, h: H<'s>, server: Local<'s>, socket: Local<'s>) -> JsResult<()> {
    put(cx, h, socket, Nm::Server, server)?;
    let timeout = at(cx, h, server, Nm::Timeout)?;
    if cx.to_boolean(timeout) {
        let f = at(cx, h, socket, Nm::SetTimeout)?;
        if f.is_callable() {
            cx.call(f, socket, &[timeout])?;
        }
    }
    let f = own(cx, h, It::OnSocketTimeout)?;
    on_listener(cx, h, socket, "timeout", f)?;

    let pool = h.item(cx, It::Parsers);
    let alloc = read(cx, pool, "alloc")?;
    let p = cx.call(alloc, pool, &[])?;
    let Some(id) = parser::id_of(cx, h, p)? else {
        return Err(cx.throw_type_error("the pool of parsers gave no parser"));
    };
    let validation = at(cx, h, server, Nm::HttpValidation)?;
    let insecure = at(cx, h, server, Nm::InsecureHttpParser)?;
    let flags = common::lenient_flags(cx, validation, insecure)?;
    let size = at(cx, h, server, Nm::MaxHeaderSize)?;
    let size = size.as_number().unwrap_or(0.0) as u64;
    let list = at(cx, h, server, It::KConnections)?;
    let mut resource = Local::undefined();
    if shared(cx)?.hooks.is_on() {
        resource = new_resource(cx, h, socket)?;
    }
    parser::start(cx, h, (p, id), Kind::Request, resource, (size, flags), list)?;
    put(cx, h, p, Nm::Socket, socket)?;
    put(cx, h, socket, Nm::Parser, p)?;
    if let Some(n) = at(cx, h, server, Nm::MaxHeadersCount)?.as_number() {
        let pairs = cx.to_int32(Local::number(n))?.wrapping_shl(1);
        put(cx, h, p, Nm::MaxHeaderPairs, Local::int32(pairs))?;
    }

    let mut items = [Local::undefined(); ITEMS];
    for (to, v) in items.iter_mut().zip([h.value(), server, socket, p]) {
        *to = v;
    }
    let Some(c) = HttpConn::from(cx.new_record(&items).into()) else {
        return Err(cx.throw_type_error("ep9_rt: no record for a connection"));
    };
    c.put(cx, OUT_BYTES, Local::int32(0))?;
    c.put(cx, COUNT, Local::int32(0))?;
    c.put(cx, KEEPS_TIME, Local::boolean(false))?;
    let make = |cx: &mut Cx<'s>, f: HostFn, name: &'static str, length: u32| -> Local<'s> {
        cx.new_builtin_closure(f, name, length, c.value()).into()
    };
    for (item, event, name, length, f) in [
        (ON_DATA, "data", "bound socketOnData", 1, on_data as HostFn),
        (0, "error", "", 0, on_data),
        (ON_END, "end", "bound socketOnEnd", 0, on_end),
        (ON_CLOSE, "close", "bound socketOnClose", 0, on_close),
        (ON_DRAIN, "drain", "bound socketOnDrain", 0, on_drain),
    ] {
        let f = if item == 0 {
            own(cx, h, It::OnSocketError)?
        } else {
            let f = make(cx, f, name, length);
            c.put(cx, item, f)?;
            f
        };
        on_listener(cx, h, socket, event, f)?;
    }
    let f = make(cx, on_incoming, "bound parserOnIncoming", 2);
    put(cx, h, p, Nm::OnIncoming, f)?;

    // The parser takes the bytes off the handle: these two hold the handle to the state of the stream.
    for (event, f) in [("resume", It::OnSocketResume), ("pause", It::OnSocketPause)] {
        let f = own(cx, h, f)?;
        on_listener(cx, h, socket, event, f)?;
    }
    for (name, f) in [
        (Nm::On, It::SocketOn),
        (Nm::AddListener, It::SocketAddListener),
        (Nm::PrependListener, It::SocketPrependListener),
        (Nm::SetEncoding, It::SocketSetEncoding),
    ] {
        let f = own(cx, h, f)?;
        put(cx, h, socket, name, f)?;
    }

    let handle = at(cx, h, socket, Nm::Handle_)?;
    if cx.to_boolean(handle) && parser::take_over(cx, h, p, handle)? {
        put(cx, h, p, Nm::Consumed_, Local::boolean(true))?;
    }
    let f = make(cx, on_execute, "bound onParserExecute", 1);
    if let Some(p) = p.as_object() {
        cx.set_index(p, parser::ON_EXECUTE, f, true)?;
        let f = own(cx, h, It::OnParserTimeout)?;
        cx.set_index(p, parser::ON_TIMEOUT, f, true)?;
    }
    put(cx, h, socket, Nm::Paused_, Local::boolean(false))
}

/// `new HTTPServerAsyncResource('HTTPINCOMINGMESSAGE', socket)`.
fn new_resource<'s>(cx: &mut Cx<'s>, h: H<'s>, socket: Local<'s>) -> JsResult<Local<'s>> {
    let mut proto = h.item(cx, It::AsyncResourceProto);
    if proto.is_undefined() {
        let made = cx.new_object();
        let class = cx.new_builtin_closure(no_class, "HTTPServerAsyncResource", 2, h.value());
        let hidden = PropertyDescriptor {
            value: Some(class.into()),
            get: None,
            set: None,
            writable: Some(true),
            enumerable: Some(false),
            configurable: Some(true),
        };
        cx.define_property_or_throw(made, "constructor", hidden)?;
        proto = made.into();
        h.put(cx, It::AsyncResourceProto, proto)?;
    }
    let o = cx.new_object_with_proto(proto);
    let kind = text(cx, "HTTPINCOMINGMESSAGE")?;
    super::super::define(cx, o, "type", kind)?;
    super::super::define(cx, o, "socket", socket)?;
    Ok(o.into())
}

fn no_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(cx.throw_type_error("Illegal constructor"))
}

/// A function that all connections share, made at its first use.
fn own<'s>(cx: &mut Cx<'s>, h: H<'s>, i: It) -> JsResult<Local<'s>> {
    let (name, length, f): (&'static str, u32, HostFn) = match i {
        It::OnSocketTimeout => ("socketOnTimeout", 0, on_timeout),
        It::OnSocketError => ("socketOnError", 1, on_error),
        It::OnSocketResume => ("onSocketResume", 0, on_resume),
        It::OnSocketPause => ("onSocketPause", 0, on_pause),
        It::SocketOn => ("socketListenerWrap", 2, listen::<{ Nm::On as u16 }>),
        It::SocketAddListener => (
            "socketListenerWrap",
            2,
            listen::<{ Nm::AddListener as u16 }>,
        ),
        It::SocketPrependListener => (
            "socketListenerWrap",
            2,
            listen::<{ Nm::PrependListener as u16 }>,
        ),
        It::SocketSetEncoding => ("socketSetEncoding", 0, set_encoding),
        It::ClearIncoming => ("clearIncoming", 1, clear_incoming_fn),
        It::OnParserTimeout => ("bound onParserTimeout", 0, on_parser_timeout),
        _ => ("noop", 0, noop),
    };
    function(cx, h, i, (name, length), f)
}

fn noop<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

// ---- a program listens to the socket ------------------------------------------------------------------------

/// `socket.setEncoding()`.
fn set_encoding<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(errors::throw_with(cx, Code::HttpSocketEncoding, &[]))
}

/// `socket.on(event, f)` and its two brothers: who hears 'data' or 'readable' needs Buffers again.
fn listen<'s, const NAME: u16>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let all = [Nm::On, Nm::AddListener, Nm::PrependListener];
    let k = keep_of(cx, h)?;
    let proto = net::socket_proto(cx, k)?;
    let name = all
        .into_iter()
        .find(|n| *n as u16 == NAME)
        .unwrap_or(Nm::On);
    let f = at(cx, h, proto, name)?;
    let (event, listener) = (args.get(0), args.get(1));
    let ret = send_to(cx, f, this, name, &[event, listener])?;
    let p = at(cx, h, this, Nm::Parser)?;
    if !cx.to_boolean(p) {
        // The connection is http no more.
        for name in all {
            let f = at(cx, h, proto, name)?;
            put(cx, h, this, name, f)?;
        }
        return Ok(ret);
    }
    let is_read = match event.as_string() {
        Some(s) => with_text(cx, s, |t| matches!(t, JsStr::Latin1(b"data" | b"readable")))?,
        None => false,
    };
    if is_read {
        unconsume(cx, h, p, this)?;
    }
    Ok(ret)
}

/// `unconsume(parser, socket)`: from now on the bytes go through the stream of the socket.
fn unconsume<'s>(cx: &mut Cx<'s>, h: H<'s>, p: Local<'s>, socket: Local<'s>) -> JsResult<()> {
    if !is_on(cx, h, socket, Nm::Handle_)? {
        return Ok(());
    }
    if is_on(cx, h, p, Nm::Consumed_)? {
        let f = read(cx, p, "unconsume")?;
        cx.call(f, p, &[])?;
    }
    put(cx, h, p, Nm::Consumed_, Local::boolean(false))?;
    for (event, f) in [("pause", It::OnSocketPause), ("resume", It::OnSocketResume)] {
        let f = own(cx, h, f)?;
        off(cx, h, socket, event, f)?;
    }
    Ok(())
}

/// `v.removeListener(event, f)`.
fn off<'s>(cx: &mut Cx<'s>, h: H<'s>, v: Local<'s>, event: &str, f: Local<'s>) -> JsResult<()> {
    let event = cx.key(event).value();
    send(cx, h, v, Nm::RemoveListener, &[event, f])?;
    Ok(())
}

/// The listener of 'resume': the stream flows, so the handle reads.
fn on_resume<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    // ('resume' comes a tick late: the server can have stopped the socket since)
    if is_on(cx, h, this, Nm::Paused_)? {
        send(cx, h, this, Nm::Pause, &[])?;
        return Ok(Local::undefined());
    }
    let handle = at(cx, h, this, Nm::Handle_)?;
    if cx.to_boolean(handle) && !is_on(cx, h, handle, Nm::Reading)? {
        put(cx, h, handle, Nm::Reading, Local::boolean(true))?;
        let f = read(cx, handle, "readStart")?;
        cx.call(f, handle, &[])?;
    }
    Ok(Local::undefined())
}

fn on_pause<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let handle = at(cx, h, this, Nm::Handle_)?;
    if cx.to_boolean(handle) && is_on(cx, h, handle, Nm::Reading)? {
        put(cx, h, handle, Nm::Reading, Local::boolean(false))?;
        let f = read(cx, handle, "readStop")?;
        cx.call(f, handle, &[])?;
    }
    Ok(Local::undefined())
}

// ---- the bytes ----------------------------------------------------------------------------------------------

/// `socketOnData(server, socket, parser, state, d)`.
fn on_data<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, c) = conn_of(cx, &args)?;
    let (socket, p) = (c.item(cx, SOCKET), c.item(cx, PARSER));
    if is_on(cx, h, socket, Nm::Paused_)? {
        return Err(outgoing::assertion(cx));
    }
    let f = read(cx, p, "execute")?;
    let ret = cx.call(f, p, &[args.get(0)])?;
    after_execute(cx, h, c, ret, args.get(0))?;
    Ok(Local::undefined())
}

/// `onParserExecute(server, socket, parser, state, ret)`: the parser took bytes off the handle.
pub(in crate::node::http) fn on_execute<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, c) = conn_of(cx, &args)?;
    // (no 'data' event tells the timer of the socket)
    let socket = c.item(cx, SOCKET);
    send(cx, h, socket, Nm::UnrefTimer_, &[])?;
    after_execute(cx, h, c, args.get(0), Local::undefined())?;
    Ok(Local::undefined())
}

/// `onParserExecuteCommon(server, socket, parser, state, ret, d)`.
fn after_execute<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    c: HttpConn<'s>,
    ret: Local<'s>,
    d: Local<'s>,
) -> JsResult<()> {
    let (socket, p) = (c.item(cx, SOCKET), c.item(cx, PARSER));
    let error = cx.intrinsic(IntrinsicId::Error);
    if ret.is_object() && cx.instance_of(ret, error)? {
        common::prepare_error_of(cx, ret, p, d)?;
        fail(cx, h, socket, ret)?;
    } else {
        let req = at(cx, h, p, Nm::Incoming)?;
        if cx.to_boolean(req) {
            if is_on(cx, h, req, Nm::Upgrade)? {
                upgrade(cx, h, c, req, ret, d)?;
            } else {
                let method = at(cx, h, req, Nm::Method)?;
                if is_text(cx, method, b"PRI")? {
                    send(cx, h, socket, Nm::Destroy, &[])?;
                }
            }
        }
    }
    if is_on(cx, h, socket, Nm::Paused_)? {
        let p = at(cx, h, socket, Nm::Parser)?;
        if cx.to_boolean(p) {
            // (`on_incoming` stopped the socket; the bytes of the same read were still to parse)
            send(cx, h, p, Nm::Pause, &[])?;
        }
    }
    Ok(())
}

/// `v === text`.
fn is_text<'s>(cx: &mut Cx<'s>, v: Local<'s>, text: &[u8]) -> JsResult<bool> {
    match v.as_string() {
        Some(s) => with_text(cx, s, |t| matches!(t, JsStr::Latin1(t) if t == text)),
        None => Ok(false),
    }
}

/// An upgrade, or the method CONNECT: the socket goes to the program, with the bytes behind the head.
fn upgrade<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    c: HttpConn<'s>,
    req: Local<'s>,
    ret: Local<'s>,
    mut d: Local<'s>,
) -> JsResult<()> {
    let (server, socket, p) = (c.item(cx, SERVER), c.item(cx, SOCKET), c.item(cx, PARSER));
    if !cx.to_boolean(d) {
        let f = read(cx, p, "getCurrentBuffer")?;
        d = cx.call(f, p, &[])?;
    }
    for (event, item) in [
        ("data", ON_DATA),
        ("end", ON_END),
        ("close", ON_CLOSE),
        ("drain", ON_DRAIN),
    ] {
        let f = c.item(cx, item);
        off(cx, h, socket, event, f)?;
    }
    for (event, f) in [
        ("error", It::OnSocketError),
        ("timeout", It::OnSocketTimeout),
    ] {
        let f = own(cx, h, f)?;
        off(cx, h, socket, event, f)?;
    }
    unconsume(cx, h, p, socket)?;
    let f = read(cx, p, "finish")?;
    cx.call(f, p, &[])?;
    common::free_parser(cx, h, p, req, socket)?;

    let method = at(cx, h, req, Nm::Method)?;
    let event = if is_text(cx, method, b"CONNECT")? {
        "connect"
    } else {
        "upgrade"
    };
    if !has_listener(cx, h, server, event)? {
        send(cx, h, socket, Nm::Destroy, &[])?;
        return Ok(());
    }
    let f = read(cx, d, "slice")?;
    let length = read(cx, d, "length")?;
    let head = cx.call(f, d, &[ret, length])?;
    cx.put(socket, "readableFlowing", Local::null())?;
    emit(cx, h, server, event, &[req, socket, head])?;
    Ok(())
}

/// `socketOnEnd(server, socket, parser, state)`.
fn on_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, c) = conn_of(cx, &args)?;
    let (server, socket, p) = (c.item(cx, SERVER), c.item(cx, SOCKET), c.item(cx, PARSER));
    let f = read(cx, p, "finish")?;
    let ret = cx.call(f, p, &[])?;
    let error = cx.intrinsic(IntrinsicId::Error);
    if ret.is_object() && cx.instance_of(ret, error)? {
        fail(cx, h, socket, ret)?;
        return Ok(Local::undefined());
    }
    let mut last = Local::undefined();
    if is_on(cx, h, server, Nm::HttpAllowHalfOpen)? {
        last = ANSWERS.last(cx, c);
        if last.is_undefined() {
            last = at(cx, h, socket, Nm::HttpMessage_)?;
        }
    }
    if cx.to_boolean(last) {
        put(cx, h, last, Nm::Last_, Local::boolean(true))?;
    } else {
        send(cx, h, socket, Nm::End, &[])?;
    }
    Ok(Local::undefined())
}

/// `socketOnClose(socket, state)`.
fn on_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, c) = conn_of(cx, &args)?;
    let socket = c.item(cx, SOCKET);
    let p = at(cx, h, socket, Nm::Parser)?;
    common::free_parser(cx, h, p, Local::null(), socket)?;
    for queue in [REQUESTS, ANSWERS] {
        while !queue.is_empty(cx, c) {
            let one = queue.shift(cx, c)?;
            let e = reset_error(cx)?;
            send(cx, h, one, Nm::Destroy, &[e])?;
        }
    }
    Ok(Local::undefined())
}

/// `new ConnResetException('aborted')`.
fn reset_error<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let t = cx.throw_error(ep9_vm::ErrorKind::Error, "aborted");
    let e = cx.catch_exception(t)?;
    let code = cx.key("ECONNRESET").value();
    cx.put(e, "code", code)?;
    Ok(e)
}

// ---- errors and times ---------------------------------------------------------------------------------------

/// `socketOnTimeout()`.
fn on_timeout<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let mut is_heard = false;
    let p = at(cx, h, this, Nm::Parser)?;
    let req = at_if(cx, h, p, Nm::Incoming)?;
    if cx.to_boolean(req) && !is_on(cx, h, req, Nm::Complete)? {
        let v = emit(cx, h, req, "timeout", &[this])?;
        is_heard |= cx.to_boolean(v);
    }
    let res = at(cx, h, this, Nm::HttpMessage_)?;
    if cx.to_boolean(res) {
        let v = emit(cx, h, res, "timeout", &[this])?;
        is_heard |= cx.to_boolean(v);
    }
    let server = at(cx, h, this, Nm::Server)?;
    let v = emit(cx, h, server, "timeout", &[this])?;
    is_heard |= cx.to_boolean(v);
    if !is_heard {
        send(cx, h, this, Nm::Destroy, &[])?;
    }
    Ok(Local::undefined())
}

/// `onParserTimeout(server, socket)`, with the parser as `this`. The parser calls it never, as that of node.
fn on_parser_timeout<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let socket = at(cx, h, this, Nm::Socket)?;
    let server = at(cx, h, socket, Nm::Server)?;
    let is_heard = emit(cx, h, server, "timeout", &[socket])?;
    if !cx.to_boolean(is_heard) {
        send(cx, h, socket, Nm::Destroy, &[])?;
    }
    Ok(Local::undefined())
}

/// `onRequestTimeout(socket)`: the head or the whole message took too long.
pub(super) fn timed_out<'s>(cx: &mut Cx<'s>, h: H<'s>, socket: Local<'s>) -> JsResult<()> {
    let e = host::error_of(cx, Code::HttpRequestTimeout, &[])?;
    fail(cx, h, socket, e)
}

fn on_error<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    fail(cx, h, this, args.get(0))?;
    Ok(Local::undefined())
}

/// `socketOnError.call(socket, e)`: 'clientError', or a short answer and the end.
fn fail<'s>(cx: &mut Cx<'s>, h: H<'s>, socket: Local<'s>, e: Local<'s>) -> JsResult<()> {
    let f = own(cx, h, It::OnSocketError)?;
    off(cx, h, socket, "error", f)?;
    let quiet = own(cx, h, It::Quiet)?;
    let event = cx.key("error").value();
    let n = send(cx, h, socket, Nm::ListenerCount, &[event, quiet])?;
    if n.as_number() == Some(0.0) {
        on_listener(cx, h, socket, "error", quiet)?;
    }
    let server = at(cx, h, socket, Nm::Server)?;
    let is_heard = emit(cx, h, server, "clientError", &[e, socket])?;
    if cx.to_boolean(is_heard) {
        return Ok(());
    }
    // An answer that is on its way must not get a second head in its middle.
    let res = at(cx, h, socket, Nm::HttpMessage_)?;
    let is_free = !cx.to_boolean(res) || !is_on(cx, h, res, Nm::HeaderSent_)?;
    if is_free && is_on(cx, h, socket, Nm::Writable)? {
        let code = read(cx, e, "code")?;
        let mut status = 400;
        if let Some(code) = code.as_string() {
            status = with_text(cx, code, |t| match t {
                JsStr::Latin1(b"HPE_HEADER_OVERFLOW") => 431,
                JsStr::Latin1(b"HPE_CHUNK_EXTENSIONS_OVERFLOW") => 413,
                JsStr::Latin1(b"ERR_HTTP_REQUEST_TIMEOUT") => 408,
                _ => 400,
            })?;
        }
        let words = status_name(status);
        let answer = format!("HTTP/1.1 {status} {words}\r\nConnection: close\r\n\r\n");
        let k = keep_of(cx, h)?;
        let answer = buffer::new_buffer(cx, k, answer.as_bytes())?;
        send(cx, h, socket, Nm::Write, &[answer])?;
    }
    send(cx, h, socket, Nm::Destroy, &[e])?;
    Ok(())
}

// ---- the answers --------------------------------------------------------------------------------------------

fn on_drain<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, c) = conn_of(cx, &args)?;
    drained(cx, h, c)?;
    Ok(Local::undefined())
}

/// `updateOutgoingData(socket, state, delta)`.
fn on_pending<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, c) = conn_of(cx, &args)?;
    let have = c.item(cx, OUT_BYTES).as_number().unwrap_or(0.0);
    let more = cx.to_number(args.get(0))?;
    c.put(cx, OUT_BYTES, Local::number(have + more))?;
    drained(cx, h, c)?;
    Ok(Local::undefined())
}

/// `socketOnDrain(socket, state)`: a socket that was stopped for too many answers goes on.
fn drained<'s>(cx: &mut Cx<'s>, h: H<'s>, c: HttpConn<'s>) -> JsResult<()> {
    let socket = c.item(cx, SOCKET);
    if is_on(cx, h, socket, Nm::Paused_)? {
        let bytes = c.item(cx, OUT_BYTES).as_number().unwrap_or(0.0);
        let mark = number_at(cx, h, socket, Nm::WritableHighWaterMark)?;
        // (`!(bytes > mark)`, as node has it)
        if bytes.partial_cmp(&mark) != Some(std::cmp::Ordering::Greater) {
            put(cx, h, socket, Nm::Paused_, Local::boolean(false))?;
            let p = at(cx, h, socket, Nm::Parser)?;
            if cx.to_boolean(p) {
                send(cx, h, p, Nm::Resume, &[])?;
            }
            send(cx, h, socket, Nm::Resume, &[])?;
        }
    }
    let res = at(cx, h, socket, Nm::HttpMessage_)?;
    if cx.to_boolean(res)
        && !is_on(cx, h, res, Nm::Finished)?
        && is_on(cx, h, res, It::KNeedDrain)?
        // (the bytes are at the socket and not out yet: its own 'drain' comes)
        && at(cx, h, res, Nm::WritableLength)?.as_number() == Some(0.0)
    {
        put(cx, h, res, It::KNeedDrain, Local::boolean(false))?;
        emit(cx, h, res, "drain", &[])?;
    }
    Ok(())
}

/// `parserOnIncoming(server, socket, state, req, keepAlive)`: the head of a request is there.
fn on_incoming<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, c) = conn_of(cx, &args)?;
    let n = start_request(cx, h, c, args.get(0), args.get(1))?;
    Ok(Local::int32(n))
}

fn start_request<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    c: HttpConn<'s>,
    req: Local<'s>,
    stays: Local<'s>,
) -> JsResult<i32> {
    let (server, socket) = (c.item(cx, SERVER), c.item(cx, SOCKET));
    if c.item(cx, KEEPS_TIME).as_bool() == Some(true) {
        let mut ms = at(cx, h, server, Nm::Timeout)?;
        if !cx.to_boolean(ms) {
            ms = Local::int32(0);
        }
        send(cx, h, socket, Nm::SetTimeout, &[ms])?;
        c.put(cx, KEEPS_TIME, Local::boolean(false))?;
    }
    if is_on(cx, h, req, Nm::Upgrade)? {
        let method = at(cx, h, req, Nm::Method)?;
        let goes = is_text(cx, method, b"CONNECT")? || {
            let v = send(cx, h, server, Nm::ShouldUpgradeCallback, &[req])?;
            cx.to_boolean(v)
        };
        put(cx, h, req, Nm::Upgrade, Local::boolean(goes))?;
        if goes {
            return Ok(2);
        }
    }
    REQUESTS.push(cx, c, req)?;

    // A client that sends requests and reads no answers has to wait.
    let mark = at(cx, h, socket, Nm::WritableHighWaterMark)?;
    if !is_on(cx, h, socket, Nm::Paused_)? {
        let state = at(cx, h, socket, Nm::WritableState_)?;
        let waits = c.item(cx, OUT_BYTES).as_number().unwrap_or(0.0);
        if is_on(cx, h, state, Nm::NeedDrain)? || mark.as_number().is_some_and(|mark| waits >= mark)
        {
            // (the parser stops behind the bytes that it has: `after_execute`)
            put(cx, h, socket, Nm::Paused_, Local::boolean(true))?;
            send(cx, h, socket, Nm::Pause, &[])?;
        }
    }

    let res = new_response(cx, h, c, (req, stays), mark)?;
    let is_heard = is_heard(cx)?;
    if is_heard {
        let fields = [
            ("request", req),
            ("response", res),
            ("socket", socket),
            ("server", server),
        ];
        let name = "http.server.request.start";
        channels::tell(cx, name, |cx| message_of(cx, &fields))?;
    }
    if at(cx, h, server, It::KOptimizeEmpty)?.as_bool() == Some(true) && !has_body(cx, h, req)? {
        // No 'data', 'end' and 'close' for a request that has no body.
        let f = read(cx, req, "_dumpAndCloseReadable")?;
        cx.call(f, req, &[])?;
        let f = read(cx, req, "_read")?;
        cx.call(f, req, &[])?;
    }

    if is_on(cx, h, socket, Nm::HttpMessage_)? {
        ANSWERS.push(cx, c, res)?;
    } else {
        send(cx, h, res, Nm::AssignSocket, &[socket])?;
    }
    let done = closure(
        cx,
        h,
        on_finish,
        ("bound resOnFinish", 0),
        &[c.value(), req, res],
    );
    on_listener(cx, h, res, "finish", done)?;

    let is_11 = at(cx, h, req, Nm::VersionMajor)?.as_number() == Some(1.0)
        && at(cx, h, req, Nm::VersionMinor)?.as_number() == Some(1.0);
    if is_11 && refuse_or_expect(cx, h, c, req, res)? {
        return Ok(0);
    }
    emit(cx, h, server, "request", &[req, res])?;
    Ok(0)
}

/// The answer to `req`, with what the server says about it.
fn new_response<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    c: HttpConn<'s>,
    (req, stays): (Local<'s>, Local<'s>),
    mark: Local<'s>,
) -> JsResult<Local<'s>> {
    let server = c.item(cx, SERVER);
    let options = cx.new_object();
    super::super::define(cx, options, "highWaterMark", mark)?;
    let rejects = at(cx, h, server, Nm::RejectNonStandardBodyWrites)?;
    super::super::define(cx, options, "rejectNonStandardBodyWrites", rejects)?;
    let class = at(cx, h, server, It::KServerResponse)?;
    let res: Local<'s> = cx.construct(class, &[req, options.into()], class)?.into();
    let time = at(cx, h, server, Nm::KeepAliveTimeout)?;
    put(cx, h, res, Nm::KeepAliveTimeout_, time)?;
    let most = at(cx, h, server, Nm::MaxRequestsPerSocket)?;
    put(cx, h, res, Nm::MaxRequestsPerSocket_, most)?;
    let mut pending = c.item(cx, ON_PENDING);
    if pending.is_undefined() {
        let name = "bound updateOutgoingData";
        pending = cx
            .new_builtin_closure(on_pending, name, 1, c.value())
            .into();
        c.put(cx, ON_PENDING, pending)?;
    }
    put(cx, h, res, Nm::OnPendingData_, pending)?;
    put(cx, h, res, Nm::ShouldKeepAlive, stays)?;
    let unique = at(cx, h, server, It::KUniqueHeaders)?;
    put(cx, h, res, It::KUniqueHeaders, unique)?;
    Ok(res)
}

/// `hasBodyHeaders(req.headers)`.
fn has_body<'s>(cx: &mut Cx<'s>, h: H<'s>, req: Local<'s>) -> JsResult<bool> {
    let headers = at(cx, h, req, Nm::Headers)?;
    let Some(headers) = headers.as_object() else {
        return Err(cx.throw_type_error("Cannot use 'in' operator to search for 'content-length'"));
    };
    Ok(cx.has_property(headers, "content-length")?
        || cx.has_property(headers, "transfer-encoding")?)
}

/// The rules of HTTP/1.1 for a request: a Host, the most requests of a connection, `Expect`. True: it has its answer
/// or its event already.
fn refuse_or_expect<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    c: HttpConn<'s>,
    req: Local<'s>,
    res: Local<'s>,
) -> JsResult<bool> {
    let (server, socket) = (c.item(cx, SERVER), c.item(cx, SOCKET));
    let status = |n: i32| Local::int32(n);
    if is_on(cx, h, server, Nm::RequireHostHeader)? {
        let headers = at(cx, h, req, Nm::Headers)?;
        if at(cx, h, headers, Nm::Host)?.is_undefined() {
            let pair = [text(cx, "Connection")?, text(cx, "close")?];
            let headers = cx.create_array_from_list(&pair)?;
            send(cx, h, res, Nm::WriteHead, &[status(400), headers.into()])?;
            send(cx, h, res, Nm::End, &[])?;
            return Ok(true);
        }
    }
    let most = at(cx, h, server, Nm::MaxRequestsPerSocket)?.as_number();
    if let Some(most) = most.filter(|n| *n > 0.0) {
        let n = c.item(cx, COUNT).as_number().unwrap_or(0.0) + 1.0;
        c.put(cx, COUNT, Local::number(n))?;
        let is_last = Local::boolean(most <= n);
        put(cx, h, res, Nm::MaxRequestsReached, is_last)?;
        if most < n {
            emit(cx, h, server, "dropRequest", &[req, socket])?;
            send(cx, h, res, Nm::WriteHead, &[status(503)])?;
            send(cx, h, res, Nm::End, &[])?;
            return Ok(true);
        }
    }
    let headers = at(cx, h, req, Nm::Headers)?;
    let expect = at(cx, h, headers, Nm::Expect)?;
    if expect.is_undefined() {
        return Ok(false);
    }
    if has_word(cx, expect, b"100-continue")? {
        put(cx, h, res, Nm::ExpectContinue_, Local::boolean(true))?;
        if has_listener(cx, h, server, "checkContinue")? {
            emit(cx, h, server, "checkContinue", &[req, res])?;
        } else {
            let f = read(cx, res, "writeContinue")?;
            cx.call(f, res, &[])?;
            emit(cx, h, server, "request", &[req, res])?;
        }
    } else if has_listener(cx, h, server, "checkExpectation")? {
        emit(cx, h, server, "checkExpectation", &[req, res])?;
    } else {
        send(cx, h, res, Nm::WriteHead, &[status(417)])?;
        send(cx, h, res, Nm::End, &[])?;
    }
    Ok(true)
}

/// `resOnFinish(req, res, socket, state, server)`: the last byte of the answer is at the system.
fn on_finish<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let (req, res) = (state.item(cx, 2u64), state.item(cx, 3u64));
    let first = state.item(cx, 1u64);
    let Some(c) = HttpConn::from(first) else {
        return Ok(Local::undefined());
    };
    let (server, socket) = (c.item(cx, SERVER), c.item(cx, SOCKET));
    if is_heard(cx)? {
        let fields = [
            ("request", req),
            ("response", res),
            ("socket", socket),
            ("server", server),
        ];
        let name = "http.server.response.finish";
        channels::tell(cx, name, |cx| message_of(cx, &fields))?;
    }
    if !REQUESTS.is_empty(cx, c) && !REQUESTS.first(cx, c).is_same_bits(&req) {
        return Err(outgoing::assertion(cx));
    }
    let f = at(cx, h, req, It::KDetachAbort)?;
    cx.call(f, req, &[])?;
    REQUESTS.shift(cx, c)?;

    // Nobody read the body: it goes away, or it would stand in front of the next request.
    if !is_on(cx, h, req, Nm::Consuming_)? {
        let state = at(cx, h, req, Nm::ReadableState_)?;
        if !is_on(cx, h, state, Nm::ResumeScheduled)? {
            send(cx, h, req, Nm::Dump_, &[])?;
        }
    }
    send(cx, h, res, Nm::DetachSocket, &[socket])?;
    clear_incoming(cx, h, req)?;
    response::close_later(cx, h, res)?;

    if is_on(cx, h, res, Nm::Last_)? {
        let f = at(cx, h, socket, Nm::DestroySoon)?;
        if f.is_callable() {
            cx.call(f, socket, &[])?;
        } else {
            send(cx, h, socket, Nm::End, &[])?;
        }
    } else if ANSWERS.is_empty(cx, c) {
        let time = time_at(cx, h, server, Nm::KeepAliveTimeout, 0.0)?;
        if time != 0.0 {
            // A little longer than the client hears: it must not send into a connection that closes.
            let more = time_at(cx, h, server, Nm::KeepAliveTimeoutBuffer, 1000.0)?;
            let f = at(cx, h, socket, Nm::SetTimeout)?;
            if f.is_callable() {
                cx.call(f, socket, &[Local::number(time + more)])?;
                c.put(cx, KEEPS_TIME, Local::boolean(true))?;
            }
        }
    } else {
        let next = ANSWERS.shift(cx, c)?;
        send(cx, h, next, Nm::AssignSocket, &[socket])?;
    }
    Ok(Local::undefined())
}

/// `clearIncoming(req)`: the parser lets go of a request that is read.
fn clear_incoming<'s>(cx: &mut Cx<'s>, h: H<'s>, req: Local<'s>) -> JsResult<()> {
    let socket = at(cx, h, req, Nm::Socket)?;
    let p = at_if(cx, h, socket, Nm::Parser)?;
    if cx.to_boolean(p) && at(cx, h, p, Nm::Incoming)?.is_same_bits(&req) {
        if is_on(cx, h, req, Nm::ReadableEnded)? {
            put(cx, h, p, Nm::Incoming, Local::null())?;
        } else {
            let f = own(cx, h, It::ClearIncoming)?;
            on_listener(cx, h, req, "end", f)?;
        }
    }
    Ok(())
}

fn clear_incoming_fn<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let given = args.get(0);
    let req = if cx.to_boolean(given) { given } else { this };
    clear_incoming(cx, h, req)?;
    Ok(Local::undefined())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::{Runtime, RuntimeOptions, Stdio};

    /// `f` with the record of a connection, on a thread with a large stack.
    fn with_record(
        f: impl for<'s> FnOnce(&mut Cx<'s>, HttpConn<'s>) -> JsResult<()> + Send + 'static,
    ) {
        let run = move || {
            let opts = RuntimeOptions {
                stdio: Stdio::Capture(Arc::new(Mutex::new(Vec::new()))),
                ..RuntimeOptions::default()
            };
            let mut rt = Runtime::new(opts).expect("a runtime");
            let done = rt.isolate().with_cx(|cx| {
                let record = cx.new_record(&[Local::undefined(); ITEMS]);
                f(cx, HttpConn::from(record.into()).expect("a record"))
            });
            done.unwrap_or_else(|e| panic!("uncaught: {}", e.message));
        };
        let thread = std::thread::Builder::new().stack_size(64 << 20);
        thread.spawn(run).unwrap().join().expect("no panic");
    }

    #[test]
    fn a_queue_that_is_never_empty_stays_short() {
        for waiting in [1, 2, 3, 31, 32, 33, 100] {
            with_record(move |cx, c| {
                for n in 0..waiting {
                    REQUESTS.push(cx, c, Local::int32(n))?;
                }
                for n in 0..5000 {
                    let last = REQUESTS.last(cx, c);
                    assert_eq!(last.as_int32(), Some(n + waiting - 1));
                    let one = REQUESTS.shift(cx, c)?;
                    assert_eq!(one.as_int32(), Some(n), "{waiting} waiting");
                    REQUESTS.push(cx, c, Local::int32(n + waiting))?;
                    let list = c.item(cx, REQUESTS.0 + 1);
                    let length = cx.array_length(list).unwrap_or(0);
                    let most = 2 * MOST_EMPTY.max(waiting as u64) + 1;
                    assert!(length <= most, "{length} places for {waiting}");
                }
                for n in 5000..5000 + waiting {
                    assert_eq!(REQUESTS.shift(cx, c)?.as_int32(), Some(n));
                }
                assert!(REQUESTS.is_empty(cx, c) && REQUESTS.shift(cx, c)?.is_undefined());
                assert!(ANSWERS.is_empty(cx, c));
                Ok(())
            });
        }
    }
}

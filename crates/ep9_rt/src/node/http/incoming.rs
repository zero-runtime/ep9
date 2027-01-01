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
// Ported for ep9 from Node.js lib/_http_incoming.js (v24.22.1).

//! `http.IncomingMessage`: a request on a server, a response on a client. A Readable that a parser fills.
//!
//! ```text
//!  parser ─► _addHeaderLines(list, n)   rawHeaders, and nothing more: `headers` is made at its first read
//!         ─► push(buffer) .. push(null)
//!  _read ─► socket.resume()
//!  _destroy before the end ─► aborted, 'aborted', the signal, socket.destroy()
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, HostTable, JsResult, JsStr, Local, PropAttrs};

use super::super::{abort, get};
use super::common::{self, Field};
use super::{
    H, It, Nm, at, bound, call, closure, emit, fill, function, is_on, keep_fields, keep_of,
    make_class, methods, number_at, put, read, send, send_to, this_of, tick,
};

methods! {
    get_connection => get_connection_steps;
    set_connection => set_connection_steps;
    get_headers => get_headers_steps;
    set_headers => set_headers_steps;
    get_headers_distinct => get_headers_distinct_steps;
    set_headers_distinct => set_headers_distinct_steps;
    get_trailers => get_trailers_steps;
    set_trailers => set_trailers_steps;
    get_trailers_distinct => get_trailers_distinct_steps;
    set_trailers_distinct => set_trailers_distinct_steps;
    get_signal => get_signal_steps;
    attach_abort => attach_abort_steps;
    detach_abort => detach_abort_steps;
    set_timeout => set_timeout_steps;
    read_ => read_steps;
    destroy => destroy_steps;
    add_header_lines => add_header_lines_steps;
    add_header_line => add_header_line_steps;
    add_header_line_distinct => add_header_line_distinct_steps;
    dump_and_close => dump_and_close_steps;
    dump => dump_steps;
    read_start => read_start_steps;
    read_stop => read_stop_steps;
}

fn table(t: &mut HostTable) {
    t.file("node:_http_incoming");
    t.function_class("IncomingMessage", 1, construct);
    let pairs: [(&'static str, HostFn, HostFn); 5] = [
        ("connection", get_connection, set_connection),
        ("headers", get_headers, set_headers),
        (
            "headersDistinct",
            get_headers_distinct,
            set_headers_distinct,
        ),
        ("trailers", get_trailers, set_trailers),
        (
            "trailersDistinct",
            get_trailers_distinct,
            set_trailers_distinct,
        ),
    ];
    for (name, get, set) in pairs {
        t.accessor(name, get, set)
            .named("get")
            .attrs(PropAttrs::NONE)
            .constructs();
    }
    t.getter("signal", get_signal).named("get").constructs();
    let rows: [(&'static str, u32, HostFn); 8] = [
        ("setTimeout", 2, set_timeout),
        ("_read", 0, read_),
        ("_destroy", 2, destroy),
        ("_addHeaderLines", 2, add_header_lines),
        ("_addHeaderLine", 3, add_header_line),
        ("_addHeaderLineDistinct", 3, add_header_line_distinct),
        ("_dumpAndCloseReadable", 0, dump_and_close),
        ("_dump", 0, dump),
    ];
    for (name, length, f) in rows {
        t.method(name, length, f).attrs(PropAttrs::ALL).constructs();
    }
    let hidden: [(It, HostFn); 2] = [
        (It::KAttachAbort, attach_abort),
        (It::KDetachAbort, detach_abort),
    ];
    for (key, f) in hidden {
        t.method(ep9_vm::HostKey::Item(key as u32), 0, f)
            .named("")
            .attrs(PropAttrs::ALL)
            .constructs();
    }
}

/// The names of `node:_http_incoming`, in the order of node.
pub(super) const NAMES: &[&str] = &[
    "IncomingMessage",
    "kDetachAbortSignal",
    "readStart",
    "readStop",
];

pub(super) fn exports(t: &mut HostTable) {
    t.file("node:_http_incoming");
    let all = PropAttrs::ALL;
    t.item("IncomingMessage", It::Incoming as u32).attrs(all);
    t.item("kDetachAbortSignal", It::KDetachAbort as u32)
        .attrs(all);
    t.method("readStart", 1, read_start).attrs(all).constructs();
    t.method("readStop", 1, read_stop).attrs(all).constructs();
}

/// Makes the class, and the list of the own fields of a message behind those of a Readable, in the order of node.
pub(super) fn make<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    let at = (It::Incoming, Some(It::IncomingProto));
    make_class(cx, h, table, Some(It::Readable), at)?;
    let fields: [u64; 25] = [
        Nm::Socket.into(),
        Nm::VersionMajor.into(),
        Nm::VersionMinor.into(),
        Nm::Version.into(),
        Nm::Complete.into(),
        It::KHeaders.into(),
        It::KHeadersCount.into(),
        Nm::RawHeaders.into(),
        It::KTrailers.into(),
        It::KTrailersCount.into(),
        Nm::RawTrailers.into(),
        Nm::JoinDuplicateHeaders.into(),
        Nm::Aborted.into(),
        Nm::Upgrade.into(),
        Nm::Url.into(),
        Nm::Method.into(),
        Nm::StatusCode.into(),
        Nm::StatusMessage.into(),
        Nm::Client.into(),
        Nm::Consuming_.into(),
        Nm::Dumped_.into(),
        It::KAbortController.into(),
        It::KAbortSocket.into(),
        It::KAbortListener.into(),
        It::KAbortDetached.into(),
    ];
    keep_fields(cx, h, It::IncomingFields, &fields)
}

/// `new IncomingMessage(socket)`, or `IncomingMessage.call(this, socket)` of a child class.
fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let this = this_of(cx, this, nt)?;
    let socket = args.get(0);
    let mut options = Local::undefined();
    if cx.to_boolean(socket) {
        let mark = at(cx, h, socket, Nm::ReadableHighWaterMark)?;
        let o = cx.new_object();
        super::define(cx, o, "highWaterMark", mark)?;
        options = o.into();
    }
    let above = h.item(cx, It::Readable);
    cx.call(above, this, &[options])?;
    let state = at(cx, h, this, Nm::ReadableState_)?;
    put(cx, h, state, Nm::ReadingMore, Local::boolean(true))?;

    let (null, no) = (Local::null(), Local::boolean(false));
    let zero = Local::int32(0);
    let (headers, trailers) = (cx.new_array(), cx.new_array());
    let empty = h.key(cx, Nm::Empty)?.value();
    let values = [
        socket,
        null,
        null,
        null,
        no,
        null,
        zero,
        headers.into(),
        null,
        zero,
        trailers.into(),
        no,
        no,
        null,
        empty,
        null,
        null,
        null,
        socket,
        no,
        no,
        null,
        null,
        null,
        no,
    ];
    fill(cx, h, It::IncomingFields, this, &values)?;
    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        this
    })
}

// ---- the socket ---------------------------------------------------------------------------------------------

/// `readStart(socket)`.
pub(super) fn start<'s>(cx: &mut Cx<'s>, h: H<'s>, socket: Local<'s>) -> JsResult<()> {
    if cx.to_boolean(socket)
        && !is_on(cx, h, socket, Nm::Paused_)?
        && is_on(cx, h, socket, Nm::Readable)?
    {
        send(cx, h, socket, Nm::Resume, &[])?;
    }
    Ok(())
}

/// `readStop(socket)`.
pub(super) fn stop<'s>(cx: &mut Cx<'s>, h: H<'s>, socket: Local<'s>) -> JsResult<()> {
    if cx.to_boolean(socket) {
        send(cx, h, socket, Nm::Pause, &[])?;
    }
    Ok(())
}

fn read_start_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    start(cx, h, args.get(0))?;
    Ok(Local::undefined())
}

fn read_stop_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    stop(cx, h, args.get(0))?;
    Ok(Local::undefined())
}

fn get_connection_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    at(cx, h, this, Nm::Socket)
}

fn set_connection_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    put(cx, h, this, Nm::Socket, args.get(0))?;
    Ok(Local::undefined())
}

fn set_timeout_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let callback = args.get(1);
    if cx.to_boolean(callback) {
        let event = cx.key("timeout").value();
        send(cx, h, this, Nm::On, &[event, callback])?;
    }
    let socket = at(cx, h, this, Nm::Socket)?;
    send(cx, h, socket, Nm::SetTimeout, &[args.get(0)])?;
    Ok(this)
}

/// `_read()`: the parser fills the buffer. The socket must flow, and no more.
fn read_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if !is_on(cx, h, this, Nm::Consuming_)? {
        let state = at(cx, h, this, Nm::ReadableState_)?;
        put(cx, h, state, Nm::ReadingMore, Local::boolean(false))?;
        put(cx, h, this, Nm::Consuming_, Local::boolean(true))?;
    }
    let socket = at(cx, h, this, Nm::Socket)?;
    if is_on(cx, h, socket, Nm::Readable)? {
        start(cx, h, socket)?;
    }
    Ok(Local::undefined())
}

// ---- the headers --------------------------------------------------------------------------------------------

/// The four views on the header lists: the cache, the list, its count; whether each value is a list.
#[derive(Clone, Copy)]
struct View {
    cache: It,
    raw: Nm,
    count: It,
    is_distinct: bool,
}

const HEADERS: View = View {
    cache: It::KHeaders,
    raw: Nm::RawHeaders,
    count: It::KHeadersCount,
    is_distinct: false,
};
const HEADERS_DISTINCT: View = View {
    cache: It::KHeadersDistinct,
    is_distinct: true,
    ..HEADERS
};
const TRAILERS: View = View {
    cache: It::KTrailers,
    raw: Nm::RawTrailers,
    count: It::KTrailersCount,
    is_distinct: false,
};
const TRAILERS_DISTINCT: View = View {
    cache: It::KTrailersDistinct,
    is_distinct: true,
    ..TRAILERS
};

/// The object of a view, made at its first read.
fn view_of<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, view: View) -> JsResult<Local<'s>> {
    let made = at(cx, h, this, view.cache)?;
    if cx.to_boolean(made) {
        return Ok(made);
    }
    let to: Local<'s> = if view.is_distinct {
        cx.new_object_with_proto(Local::null()).into()
    } else {
        cx.new_object().into()
    };
    put(cx, h, this, view.cache, to)?;
    let from = at(cx, h, this, view.raw)?;
    let n = number_at(cx, h, this, view.count)?;
    add_all(cx, h, this, (from, n), to, view.is_distinct)?;
    // (a method of the program can have put another one there)
    at(cx, h, this, view.cache)
}

/// `this._addHeaderLine(name, value, to)` for the first `n` items of the list `from`.
fn add_all<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    (from, n): (Local<'s>, f64),
    to: Local<'s>,
    is_distinct: bool,
) -> JsResult<()> {
    let name = match is_distinct {
        true => Nm::AddHeaderLineDistinct_,
        false => Nm::AddHeaderLine_,
    };
    let mut i = 0u64;
    while (i as f64) < n {
        let (field, value) = (nth(cx, from, i)?, nth(cx, from, i + 1)?);
        let f = at(cx, h, this, name)?;
        if !is_distinct && cx.runs_host(f, add_header_line) {
            add_line(cx, h, this, (field, value), to)?;
        } else if is_distinct && cx.runs_host(f, add_header_line_distinct) {
            add_line_distinct(cx, h, (field, value), to)?;
        } else {
            send_to(cx, f, this, name, &[field, value, to])?;
        }
        i += 2;
    }
    Ok(())
}

/// `v[i]`.
pub(super) fn nth<'s>(cx: &mut Cx<'s>, v: Local<'s>, i: u64) -> JsResult<Local<'s>> {
    if let Some(o) = v.as_object() {
        return match cx.dense_element(o, i) {
            Some(v) => Ok(v),
            None => cx.get_index(o, i),
        };
    }
    let key = cx.to_property_key(Local::number(i as f64))?;
    cx.get_v(v, key)
}

macro_rules! views {
    ($($get:ident $set:ident $view:ident;)*) => {$(
        fn $get<'s>(
            cx: &mut Cx<'s>,
            h: H<'s>,
            this: Local<'s>,
            _args: Args<'s>,
        ) -> JsResult<Local<'s>> {
            view_of(cx, h, this, $view)
        }

        fn $set<'s>(
            cx: &mut Cx<'s>,
            h: H<'s>,
            this: Local<'s>,
            args: Args<'s>,
        ) -> JsResult<Local<'s>> {
            put(cx, h, this, $view.cache, args.get(0))?;
            Ok(Local::undefined())
        }
    )*};
}

views! {
    get_headers_steps set_headers_steps HEADERS;
    get_headers_distinct_steps set_headers_distinct_steps HEADERS_DISTINCT;
    get_trailers_steps set_trailers_steps TRAILERS;
    get_trailers_distinct_steps set_trailers_distinct_steps TRAILERS_DISTINCT;
}

/// `_addHeaderLines(headers, n)`: the list of the head, or the one of the trailers behind it.
pub(super) fn add_lines<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    headers: Local<'s>,
    n: f64,
) -> JsResult<()> {
    let is_empty = match cx.array_length(headers) {
        Some(n) => n == 0,
        None if headers.is_undefined_or_null() => true,
        None => {
            let n = cx.get_v(headers, "length")?;
            !cx.to_boolean(n)
        }
    };
    if is_empty {
        return Ok(());
    }
    let view = if is_on(cx, h, this, Nm::Complete)? {
        TRAILERS
    } else {
        HEADERS
    };
    put(cx, h, this, view.raw, headers)?;
    put(cx, h, this, view.count, Local::number(n))?;
    let to = at(cx, h, this, view.cache)?;
    if cx.to_boolean(to) {
        add_all(cx, h, this, (headers, n), to, false)?;
    }
    Ok(())
}

fn add_header_lines_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = match args.get(1).as_number() {
        Some(n) => n,
        None => cx.to_number(args.get(1))?,
    };
    add_lines(cx, h, this, args.get(0), n)?;
    Ok(Local::undefined())
}

/// The name of a header of a list: a string, or node's TypeError.
fn field_name<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, ep9_vm::JsString>> {
    match v.as_string() {
        Some(s) => Ok(s),
        None => {
            cx.get_v(v, "length")?;
            Err(cx.throw_type_error("field.toLowerCase is not a function"))
        }
    }
}

/// `_addHeaderLine(field, value, dest)`: one more header. Its name says what a second one does.
fn add_line<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    (field, value): (Local<'s>, Local<'s>),
    to: Local<'s>,
) -> JsResult<()> {
    let name = field_name(cx, field)?;
    let (key, kind) = common::lower_key(cx, h, name)?;
    let have = cx.read_prop(to, key)?;
    match kind {
        Field::List => {
            if !have.is_undefined() {
                send(cx, h, have, Nm::Push, &[value])?;
                return Ok(());
            }
            let list = cx.create_array_from_list(&[value])?;
            cx.write_prop(to, key, list.into())
        }
        Field::Joined | Field::Cookie if have.is_string() => {
            let between = match kind {
                Field::Cookie => "; ",
                _ => ", ",
            };
            join(cx, to, key, have, between, value)
        }
        Field::Joined | Field::Cookie => cx.write_prop(to, key, value),
        Field::Once if have.is_undefined() => cx.write_prop(to, key, value),
        Field::Once if is_on(cx, h, this, Nm::JoinDuplicateHeaders)? => {
            join(cx, to, key, have, ", ", value)
        }
        Field::Once => Ok(()),
    }
}

/// `to[key] = have + between + value`.
fn join<'s>(
    cx: &mut Cx<'s>,
    to: Local<'s>,
    key: Local<'s, ep9_vm::JsKey>,
    have: Local<'s>,
    between: &str,
    value: Local<'s>,
) -> JsResult<()> {
    let (have, value) = (cx.to_string(have)?, cx.to_string(value)?);
    let between = cx.new_string(between)?;
    let all = cx.concat_all(&[have, between, value])?;
    cx.write_prop(to, key, all.into())
}

fn add_header_line_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    add_line(cx, h, this, (args.get(0), args.get(1)), args.get(2))?;
    Ok(Local::undefined())
}

/// `_addHeaderLineDistinct(field, value, dest)`.
fn add_line_distinct<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    (field, value): (Local<'s>, Local<'s>),
    to: Local<'s>,
) -> JsResult<()> {
    let name = field_name(cx, field)?;
    let (key, _) = common::lower_key(cx, h, name)?;
    let have = cx.read_prop(to, key)?;
    if cx.to_boolean(have) {
        send(cx, h, have, Nm::Push, &[value])?;
        return Ok(());
    }
    let list = cx.create_array_from_list(&[value])?;
    cx.write_prop(to, key, list.into())
}

fn add_header_line_distinct_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    add_line_distinct(cx, h, (args.get(0), args.get(1)), args.get(2))?;
    Ok(Local::undefined())
}

// ---- the signal ---------------------------------------------------------------------------------------------

/// `message.signal`: an AbortSignal, made at its first read, that aborts when the connection closes too early.
fn get_signal_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if at(cx, h, this, It::KAbortController)?.is_null() {
        let k = keep_of(cx, h)?;
        let record = get(cx, k, abort::RECORD)?;
        let class = read(cx, record, "AbortController")?;
        let made: Local<'s> = cx.construct(class, &[], class)?.into();
        put(cx, h, this, It::KAbortController, made)?;
        let is_early = is_on(cx, h, this, Nm::Destroyed)? && !is_whole(cx, h, this)?;
        if is_early {
            let f = read(cx, made, "abort")?;
            cx.call(f, made, &[])?;
        } else {
            let f = at(cx, h, this, It::KAttachAbort)?;
            cx.call(f, this, &[])?;
        }
    }
    let controller = at(cx, h, this, It::KAbortController)?;
    at(cx, h, controller, Nm::Signal)
}

/// `this.readableEnded && this.complete`.
fn is_whole<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>) -> JsResult<bool> {
    Ok(is_on(cx, h, this, Nm::ReadableEnded)? && is_on(cx, h, this, Nm::Complete)?)
}

fn attach_abort_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let controller = at(cx, h, this, It::KAbortController)?;
    let signal = at(cx, h, controller, Nm::Signal)?;
    if is_on(cx, h, signal, Nm::Aborted)?
        || is_on(cx, h, this, It::KAbortDetached)?
        || !at(cx, h, this, It::KAbortListener)?.is_null()
    {
        return Ok(Local::undefined());
    }
    let socket = at(cx, h, this, Nm::Socket)?;
    if !cx.to_boolean(socket) {
        return Ok(Local::undefined());
    }
    if is_on(cx, h, socket, Nm::Destroyed)? {
        abort_signal(cx, h, this)?;
        return Ok(Local::undefined());
    }
    put(cx, h, this, It::KAbortSocket, socket)?;
    let listener = closure(cx, h, on_socket_close, ("", 0), &[this]);
    put(cx, h, this, It::KAbortListener, listener)?;
    let event = cx.key("close").value();
    send(cx, h, socket, Nm::Once, &[event, listener])?;
    Ok(Local::undefined())
}

fn on_socket_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let message = state.item(cx, 1u64);
    abort_signal(cx, h, message)?;
    Ok(Local::undefined())
}

fn detach_abort_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let socket = at(cx, h, this, It::KAbortSocket)?;
    let listener = at(cx, h, this, It::KAbortListener)?;
    put(cx, h, this, It::KAbortDetached, Local::boolean(true))?;
    put(cx, h, this, It::KAbortSocket, Local::null())?;
    put(cx, h, this, It::KAbortListener, Local::null())?;
    if !socket.is_null() && !listener.is_null() {
        let event = cx.key("close").value();
        send(cx, h, socket, Nm::RemoveListener, &[event, listener])?;
    }
    Ok(Local::undefined())
}

/// `abortSignal(message)`.
fn abort_signal<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>) -> JsResult<()> {
    let f = at(cx, h, this, It::KDetachAbort)?;
    cx.call(f, this, &[])?;
    let controller = at(cx, h, this, It::KAbortController)?;
    if !controller.is_null() {
        let f = read(cx, controller, "abort")?;
        cx.call(f, controller, &[])?;
    }
    Ok(())
}

// ---- the end ------------------------------------------------------------------------------------------------

/// `_destroy(err, cb)`.
fn destroy_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (err, cb) = (args.get(0), args.get(1));
    if !is_whole(cx, h, this)? {
        put(cx, h, this, Nm::Aborted, Local::boolean(true))?;
        emit(cx, h, this, "aborted", &[])?;
        abort_signal(cx, h, this)?;
    }
    let socket = at(cx, h, this, Nm::Socket)?;
    let is_aborted = is_on(cx, h, this, Nm::Aborted)?;
    if cx.to_boolean(socket) && !is_on(cx, h, socket, Nm::Destroyed)? && is_aborted {
        send(cx, h, socket, Nm::Destroy, &[err])?;
        let socket = at(cx, h, this, Nm::Socket)?;
        let cell = cx.create_array_from_list(&[Local::undefined()])?;
        let done = closure(
            cx,
            h,
            on_socket_finished,
            ("", 1),
            &[this, err, cb, cell.into()],
        );
        let finished = h.item(cx, It::Finished);
        let clean = call(cx, finished, &[socket, done])?;
        cx.set_dense_item(cell, 0, clean);
    } else if err.is_undefined_or_null() && !is_aborted {
        // The message is whole: 'close' comes later all the same, from the stream.
        call(cx, cb, &[])?;
    } else {
        finish_later(cx, h, this, err, cb)?;
    }
    Ok(Local::undefined())
}

/// The socket that `_destroy` ended is at its end.
fn on_socket_finished<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let mut e = args.get(0);
    if !e.is_undefined_or_null() {
        let code = cx.get_v(e, "code")?;
        if let Some(code) = code.as_string()
            && common::with_text(cx, code, |t| {
                matches!(t, JsStr::Latin1(b"ERR_STREAM_PREMATURE_CLOSE"))
            })?
        {
            e = Local::null();
        }
    }
    let cell = state.item(cx, 4u64);
    let clean = nth(cx, cell, 0)?;
    if clean.is_callable() {
        call(cx, clean, &[])?;
    }
    let (message, err, cb) = (
        state.item(cx, 1u64),
        state.item(cx, 2u64),
        state.item(cx, 3u64),
    );
    let e = if cx.to_boolean(e) { e } else { err };
    finish_later(cx, h, message, e, cb)?;
    Ok(Local::undefined())
}

fn finish_later<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    message: Local<'s>,
    err: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let f = function(cx, h, It::OnErrorNt, ("onError", 3), on_error_nt)?;
    tick(cx, h, &[f, message, err, cb])
}

/// `onError(self, error, cb)`: an error goes to the stream only if somebody listens to it.
fn on_error_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let event = cx.key("error").value();
    let n = send(cx, h, args.get(0), Nm::ListenerCount, &[event])?;
    let cb = args.get(2);
    if n.as_number() == Some(0.0) {
        call(cx, cb, &[])?;
    } else {
        call(cx, cb, &[args.get(1)])?;
    }
    Ok(Local::undefined())
}

fn dump_and_close_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let yes = Local::boolean(true);
    put(cx, h, this, Nm::Dumped_, yes)?;
    for name in ["ended", "endEmitted", "destroyed", "closed", "closeEmitted"] {
        let state = at(cx, h, this, Nm::ReadableState_)?;
        cx.put(state, name, yes)?;
    }
    Ok(Local::undefined())
}

/// `_dump()`: nobody reads the rest.
fn dump_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if is_on(cx, h, this, Nm::Dumped_)? {
        return Ok(Local::undefined());
    }
    put(cx, h, this, Nm::Dumped_, Local::boolean(true))?;
    let f = read(cx, this, "removeAllListeners")?;
    let event = cx.key("data").value();
    cx.call(f, this, &[event])?;
    let is_read = is_on(cx, h, this, Nm::Complete)?
        && !is_on(cx, h, this, Nm::Destroyed)?
        && read(cx, this, "readableLength")?.as_number() == Some(0.0);
    if is_read {
        send(cx, h, this, Nm::Read, &[Local::int32(0)])?;
    } else {
        send(cx, h, this, Nm::Resume, &[])?;
    }
    Ok(Local::undefined())
}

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
// Ported for ep9 from Node.js lib/_http_outgoing.js (v24.22.1).

//! `http.OutgoingMessage`: what a server answers and a client asks. The text of the head, the chunks, the queue in
//! front of the socket.
//!
//! ```text
//!  setHeader(name, value)      this[kOutHeaders][name in lower case] = [name, value]
//!  _implicitHeader()           ServerResponse or ClientRequest: _storeHeader(first line, headers)
//!  _storeHeader                this._header: the head as text, with Date, Connection, Content-Length or
//!                              Transfer-Encoding: chunked
//!  write, end ─► _send ─► _writeRaw ─► socket.write        the socket is ours: `socket._httpMessage === this`
//!                              └─────► this.outputData      it is not yet: _flush() writes it later
//! ```
//!
//! | For a child class | |
//! |---|---|
//! | `this[kSocket]` | set through `this.socket = ..` |
//! | `_implicitHeader()` | must make `_header`; the one here throws |
//! | `_finish()` | runs when all is written; emits 'prefinish' |
//! | `_onPendingData(n)` | hears how much waits in `outputData` |
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, HostFn, HostKey, HostTable, JsObject, JsResult, JsStr, JsString, Local, PropAttrs,
    ToPrimitiveHint,
};

use super::super::buffer::check::unknown_encoding;
use super::super::buffer::codec::byte_len;
use super::super::buffer::{self, Enc, ViewBytes};
use super::super::errors::{self, Code, Text, host, validate};
use super::super::{inspect, stream};
use super::common::{self, has_word, is_bad_value, is_token_text, lower_key};
use super::incoming::nth;
use super::server;
use super::{
    H, It, Nm, at, at_if, bound, call, closure, emit, fill, function, is_on, keep_fields, keep_of,
    make_class, methods, number_at, put, read, send, send_to, this_of, tick, utc_date,
};

// ---- the class ----------------------------------------------------------------------------------------------

methods! {
    is_lenient => is_lenient_steps;
    get_connection => get_socket_steps;
    set_connection => set_connection_steps;
    get_socket => get_socket_steps;
    set_socket => set_socket_steps;
    render_headers => render_headers_steps;
    cork => cork_steps;
    uncork => uncork_steps;
    set_timeout => set_timeout_steps;
    destroy => destroy_steps;
    send_ => send_steps;
    write_raw => write_raw_steps;
    store_header => store_header_steps;
    set_header => set_header_steps;
    set_headers => set_headers_steps;
    append_header => append_header_steps;
    get_header => get_header_steps;
    get_header_names => get_header_names_steps;
    get_raw_header_names => get_raw_header_names_steps;
    get_headers => get_headers_steps;
    has_header => has_header_steps;
    remove_header => remove_header_steps;
    implicit_header => implicit_header_steps;
    headers_sent => headers_sent_steps;
    writable_ended => writable_ended_steps;
    writable_need_drain => writable_need_drain_steps;
    write => write_steps;
    add_trailers => add_trailers_steps;
    end => end_steps;
    finish => finish_steps;
    flush => flush_steps;
    flush_output => flush_output_steps;
    flush_headers => flush_headers_steps;
    pipe => pipe_steps;
    rejected => rejected_steps;
    get_errored => get_errored_steps;
    get_closed => get_closed_steps;
    writable_finished => writable_finished_steps;
    writable_object_mode => writable_object_mode_steps;
    writable_length => writable_length_steps;
    writable_high_water_mark => writable_high_water_mark_steps;
    writable_corked => writable_corked_steps;
    parse_unique_headers => parse_unique_headers_steps;
    validate_header_name => validate_header_name_steps;
    validate_header_value => validate_header_value_steps;
}

fn table(t: &mut HostTable) {
    t.file("node:_http_outgoing");
    t.function_class("OutgoingMessage", 1, construct);
    t.method("_isLenientHeaderValidation", 0, is_lenient)
        .named("")
        .attrs(PropAttrs::ALL)
        .constructs();
    let short: [(&'static str, HostFn); 7] = [
        ("errored", get_errored),
        ("closed", get_closed),
        ("writableFinished", writable_finished),
        ("writableObjectMode", writable_object_mode),
        ("writableLength", writable_length),
        ("writableHighWaterMark", writable_high_water_mark),
        ("writableCorked", writable_corked),
    ];
    for (name, f) in short {
        t.getter(name, f).named("get").attrs(PropAttrs::NONE);
    }
    let pairs: [(&'static str, HostFn, HostFn); 2] = [
        ("connection", get_connection, set_connection),
        ("socket", get_socket, set_socket),
    ];
    for (name, get, set) in pairs {
        t.accessor(name, get, set)
            .named("get")
            .attrs(PropAttrs::NONE)
            .constructs();
    }
    let old = |t: &mut HostTable, rows: &[(&'static str, u32, HostFn)]| {
        for &(name, length, f) in rows {
            t.method(name, length, f).attrs(PropAttrs::ALL).constructs();
        }
    };
    old(
        t,
        &[
            ("_renderHeaders", 0, render_headers),
            ("cork", 0, cork),
            ("uncork", 0, uncork),
            ("setTimeout", 2, set_timeout),
            ("destroy", 1, destroy),
            ("_send", 4, send_),
            ("_writeRaw", 4, write_raw),
            ("_storeHeader", 2, store_header),
            ("setHeader", 2, set_header),
            ("setHeaders", 1, set_headers),
            ("appendHeader", 2, append_header),
            ("getHeader", 1, get_header),
            ("getHeaderNames", 0, get_header_names),
            ("getRawHeaderNames", 0, get_raw_header_names),
            ("getHeaders", 0, get_headers),
            ("hasHeader", 1, has_header),
            ("removeHeader", 1, remove_header),
            ("_implicitHeader", 0, implicit_header),
        ],
    );
    let shown = PropAttrs {
        writable: false,
        enumerable: true,
        configurable: true,
    };
    t.getter("headersSent", headers_sent)
        .named("get")
        .attrs(shown)
        .constructs();
    for (name, f) in [
        ("writableEnded", writable_ended as HostFn),
        ("writableNeedDrain", writable_need_drain),
    ] {
        t.getter(name, f)
            .named("get")
            .attrs(PropAttrs::NONE)
            .constructs();
    }
    old(
        t,
        &[
            ("write", 3, write),
            ("addTrailers", 1, add_trailers),
            ("end", 3, end),
            ("_finish", 0, finish),
            ("_flush", 0, flush),
            ("_flushOutput", 1, flush_output),
            ("flushHeaders", 0, flush_headers),
            ("pipe", 0, pipe),
        ],
    );
    t.method(HostKey::For("nodejs.rejection"), 2, rejected)
        .named("")
        .attrs(PropAttrs::ALL)
        .constructs();
}

/// The names of `node:_http_outgoing`, in the order of node.
pub(super) const NAMES: &[&str] = &[
    "kHighWaterMark",
    "kUniqueHeaders",
    "parseUniqueHeadersOption",
    "validateHeaderName",
    "validateHeaderValue",
    "OutgoingMessage",
];

pub(super) fn exports(t: &mut HostTable) {
    t.file("node:_http_outgoing");
    let all = PropAttrs::ALL;
    t.item("kHighWaterMark", It::KHighWaterMark as u32)
        .attrs(all);
    t.item("kUniqueHeaders", It::KUniqueHeaders as u32)
        .attrs(all);
    t.method("parseUniqueHeadersOption", 1, parse_unique_headers)
        .attrs(all)
        .constructs();
    t.item("validateHeaderName", It::ValidateName as u32)
        .attrs(all);
    t.item("validateHeaderValue", It::ValidateValue as u32)
        .attrs(all);
    t.item("OutgoingMessage", It::Outgoing as u32).attrs(all);
}

/// The two checks: one function each, for the two modules that have them.
fn checks_table(t: &mut HostTable) {
    t.file("node:_http_outgoing");
    t.method("validateHeaderName", 0, validate_header_name)
        .constructs();
    t.method("validateHeaderValue", 0, validate_header_value)
        .constructs();
}

/// Makes the class, the two checks, and the list of the own fields of a message in the order of node.
pub(super) fn make<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    let at = (It::Outgoing, Some(It::OutgoingProto));
    make_class(cx, h, table, Some(It::Stream), at)?;
    let checks = cx.new_object();
    cx.define_host_members(checks, checks_table, h.value())?;
    for (at, name) in [
        (It::ValidateName, "validateHeaderName"),
        (It::ValidateValue, "validateHeaderValue"),
    ] {
        let f = cx.get(checks, name)?;
        h.put(cx, at, f)?;
    }
    let nop = cx.new_builtin_closure(nop, "nop", 0, h.value());
    h.put(cx, It::Nop, nop)?;
    let fields: [u64; 37] = [
        Nm::OutputData.into(),
        Nm::OutputSize.into(),
        Nm::Writable.into(),
        Nm::Destroyed.into(),
        Nm::Last_.into(),
        Nm::ChunkedEncoding.into(),
        Nm::ShouldKeepAlive.into(),
        Nm::MaxRequestsReached.into(),
        Nm::DefaultKeepAlive_.into(),
        Nm::ChunkedByDefault.into(),
        Nm::SendDate.into(),
        Nm::RemovedConnection_.into(),
        Nm::RemovedContLen_.into(),
        Nm::RemovedTe_.into(),
        Nm::StrictContentLength.into(),
        It::KBytesWritten.into(),
        Nm::ContentLength_.into(),
        Nm::HasBody_.into(),
        Nm::Trailer_.into(),
        It::KNeedDrain.into(),
        Nm::Finished.into(),
        Nm::HeaderSent_.into(),
        It::KCorked.into(),
        It::KChunkedBuffer.into(),
        It::KChunkedLength.into(),
        Nm::Closed_.into(),
        It::KSocket.into(),
        Nm::Header_.into(),
        It::KOutHeaders.into(),
        Nm::KeepAliveTimeout_.into(),
        Nm::OnPendingData_.into(),
        It::KErrored.into(),
        It::KWritableFinished.into(),
        It::KEndCallbacks.into(),
        It::KFlushError.into(),
        It::KHighWaterMark.into(),
        It::KRejectBody.into(),
    ];
    keep_fields(cx, h, It::OutgoingFields, &fields)
}

fn nop<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// `new OutgoingMessage(options)`, or `OutgoingMessage.call(this, options)` of a child class.
fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let this = this_of(cx, this, nt)?;
    init(cx, h, this, args.get(0))?;
    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        this
    })
}

/// The steps of the constructor: a child class calls it first.
pub(super) fn init<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    options: Local<'s>,
) -> JsResult<()> {
    let above = h.item(cx, It::Stream);
    cx.call(above, this, &[])?;
    let mut mark = Local::undefined();
    let mut rejects = Local::undefined();
    if !options.is_undefined_or_null() {
        mark = read(cx, options, "highWaterMark")?;
        rejects = read(cx, options, "rejectNonStandardBodyWrites")?;
    }
    if mark.is_undefined_or_null() {
        let f = h.item(cx, It::GetHighWaterMark);
        mark = call(cx, f, &[])?;
    }
    let (null, no, yes) = (Local::null(), Local::boolean(false), Local::boolean(true));
    if rejects.is_undefined_or_null() {
        rejects = no;
    }
    let zero = Local::int32(0);
    let (output, chunks) = (cx.new_array(), cx.new_array());
    let empty = h.key(cx, Nm::Empty)?.value();
    let nop = h.item(cx, It::Nop);
    let values = [
        output.into(),
        zero,
        yes,
        no,
        no,
        no,
        yes,
        no,
        yes,
        yes,
        no,
        no,
        no,
        no,
        no,
        zero,
        null,
        yes,
        empty,
        no,
        no,
        no,
        zero,
        chunks.into(),
        zero,
        no,
        null,
        null,
        null,
        zero,
        nop,
        null,
        no,
        null,
        null,
        mark,
        rejects,
    ];
    fill(cx, h, It::OutgoingFields, this, &values)
}

// ---- the checks ---------------------------------------------------------------------------------------------

/// `%s` of `util.format` for a value in an error text.
pub(super) fn shown<'s>(cx: &mut Cx<'s>, out: &mut Text, v: Local<'s>) -> JsResult<()> {
    if v.is_object() {
        let text = inspect::inspect(cx, v, 0)?;
        out.push(&text);
        return Ok(());
    }
    match cx.as_key(v).filter(|_| !v.is_string()) {
        Some(_) => {
            let text = inspect::inspect(cx, v, 0)?;
            out.push(&text);
            Ok(())
        }
        None => out.push_value(cx, v),
    }
}

/// `validateHeaderName(name, label)`: the string.
pub(super) fn check_name<'s>(
    cx: &mut Cx<'s>,
    name: Local<'s>,
    label: &str,
) -> JsResult<Local<'s, JsString>> {
    if let Some(s) = name.as_string()
        && is_token_text(cx, s)?
    {
        return Ok(s);
    }
    let mut out = Text::new();
    out.push_all([label, " must be a valid HTTP token [\""]);
    shown(cx, &mut out, name)?;
    out.push("\"]");
    Err(errors::throw(cx, Code::InvalidHttpToken, out))
}

/// `validateHeaderValue(name, value, lenient)`.
pub(super) fn check_value<'s>(
    cx: &mut Cx<'s>,
    name: Local<'s>,
    value: Local<'s>,
    is_loose: bool,
) -> JsResult<()> {
    if value.is_undefined() {
        let mut out = Text::new();
        out.push("Invalid value \"undefined\" for header \"");
        shown(cx, &mut out, name)?;
        out.push("\"");
        return Err(errors::throw(cx, Code::HttpInvalidHeaderValue, out));
    }
    if is_bad_value(cx, value, is_loose)? {
        return Err(bad_char(cx, "header content", name));
    }
    Ok(())
}

/// `new ERR_INVALID_CHAR(what, field)`, thrown.
pub(super) fn bad_char<'s>(cx: &mut Cx<'s>, what: &str, field: Local<'s>) -> ep9_vm::Throw {
    let mut out = Text::new();
    out.push_all(["Invalid character in ", what]);
    if !field.is_undefined() {
        out.push(" [\"");
        if let Err(t) = out.push_value(cx, field) {
            return t;
        }
        out.push("\"]");
    }
    errors::throw(cx, Code::InvalidChar, out)
}

fn validate_header_name_steps<'s>(
    cx: &mut Cx<'s>,
    _h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let label = args.get(1);
    let label = if cx.to_boolean(label) {
        cx.to_rust_string(label)?
    } else {
        "Header name".into()
    };
    check_name(cx, args.get(0), &label)?;
    Ok(Local::undefined())
}

fn validate_header_value_steps<'s>(
    cx: &mut Cx<'s>,
    _h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let is_loose = cx.to_boolean(args.get(2));
    check_value(cx, args.get(0), args.get(1), is_loose)?;
    Ok(Local::undefined())
}

fn parse_unique_headers_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    unique_headers(cx, h, args.get(0))
}

/// `parseUniqueHeadersOption(headers)`: a Set of names in lower case, or null.
pub(super) fn unique_headers<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    list: Local<'s>,
) -> JsResult<Local<'s>> {
    if !cx.is_array(list) {
        return Ok(Local::null());
    }
    let class = cx.intrinsic(ep9_vm::IntrinsicId::Set);
    let set: Local<'s> = cx.construct(class, &[], class)?.into();
    let n = cx.array_length(list).unwrap_or(0);
    for i in 0..n {
        let v = nth(cx, list, i)?;
        let Some(name) = v.as_string() else {
            read(cx, v, "toLowerCase")?;
            return Err(cx.throw_type_error("headers[i].toLowerCase is not a function"));
        };
        let (key, _) = lower_key(cx, h, name)?;
        let add = read(cx, set, "add")?;
        cx.call(add, set, &[key.value()])?;
    }
    Ok(set)
}

/// `this[kUniqueHeaders]?.has(name in lower case)`.
fn is_unique<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    name: Local<'s, JsString>,
) -> JsResult<bool> {
    let set = at(cx, h, this, It::KUniqueHeaders)?;
    if !cx.to_boolean(set) {
        return Ok(false);
    }
    let (key, _) = lower_key(cx, h, name)?;
    let has = send(cx, h, set, Nm::Has, &[key.value()])?;
    Ok(cx.to_boolean(has))
}

fn is_lenient_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let is_not_strict = |cx: &mut Cx<'s>, v: Local<'s>| match v.as_string() {
        Some(s) => common::with_text(cx, s, |t| !matches!(t, JsStr::Latin1(b"strict"))),
        None => Ok(true),
    };
    let own = at(cx, h, this, Nm::HttpValidation)?;
    if !own.is_undefined() {
        return Ok(Local::boolean(is_not_strict(cx, own)?));
    }
    let req = at(cx, h, this, Nm::Req)?;
    let socket = at_if(cx, h, req, Nm::Socket)?;
    let server = at_if(cx, h, socket, Nm::Server)?;
    let of_server = at_if(cx, h, server, Nm::HttpValidation)?;
    if !of_server.is_undefined() {
        return Ok(Local::boolean(is_not_strict(cx, of_server)?));
    }
    let own = at(cx, h, this, Nm::InsecureHttpParser)?;
    if own.as_bool().is_some() {
        return Ok(own);
    }
    let of_server = at_if(cx, h, server, Nm::InsecureHttpParser)?;
    if of_server.as_bool().is_some() {
        return Ok(of_server);
    }
    Ok(Local::boolean(common::is_lenient_now()))
}

/// `this._isLenientHeaderValidation()`.
pub(super) fn is_loose<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>) -> JsResult<bool> {
    let v = send(cx, h, this, Nm::IsLenient_, &[])?;
    Ok(cx.to_boolean(v))
}

// ---- the getters --------------------------------------------------------------------------------------------

macro_rules! fields {
    ($($name:ident $key:expr;)*) => {$(
        fn $name<'s>(
            cx: &mut Cx<'s>,
            h: H<'s>,
            this: Local<'s>,
            _args: Args<'s>,
        ) -> JsResult<Local<'s>> {
            at(cx, h, this, $key)
        }
    )*};
}

fields! {
    get_errored_steps It::KErrored;
    get_closed_steps Nm::Closed_;
    writable_finished_steps It::KWritableFinished;
    writable_corked_steps It::KCorked;
    get_socket_steps It::KSocket;
    writable_ended_steps Nm::Finished;
}

fn writable_object_mode_steps<'s>(
    _cx: &mut Cx<'s>,
    _h: H<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(false))
}

fn headers_sent_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(is_on(cx, h, this, Nm::Header_)?))
}

fn writable_need_drain_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if is_on(cx, h, this, Nm::Destroyed)? || is_on(cx, h, this, Nm::Finished)? {
        return Ok(Local::boolean(false));
    }
    at(cx, h, this, It::KNeedDrain)
}

/// The count of the characters of `n.toString(16)`.
fn hex_len(n: f64) -> f64 {
    f64::from((64 - (n as u64).leading_zeros()).div_ceil(4).max(1))
}

fn writable_length_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let mut waits = number_at(cx, h, this, It::KChunkedLength)?;
    if waits != 0.0 {
        waits += hex_len(waits) + 4.0;
        if !is_on(cx, h, this, Nm::HeaderSent_)?
            && let Some(head) = at(cx, h, this, Nm::Header_)?.as_string()
        {
            waits += cx.string_len(head) as f64;
        }
    }
    let queued = number_at(cx, h, this, Nm::OutputSize)?;
    let socket = at(cx, h, this, It::KSocket)?;
    let of_socket = if cx.to_boolean(socket) {
        number_at(cx, h, socket, Nm::WritableLength)?
    } else {
        0.0
    };
    Ok(Local::number(queued + waits + of_socket))
}

fn writable_high_water_mark_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let socket = at(cx, h, this, It::KSocket)?;
    if cx.to_boolean(socket) {
        return at(cx, h, socket, Nm::WritableHighWaterMark);
    }
    at(cx, h, this, It::KHighWaterMark)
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

fn set_socket_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let new = args.get(0);
    let mut i = 0.0;
    while i < number_at(cx, h, this, It::KCorked)? {
        if !new.is_undefined_or_null() {
            send(cx, h, new, Nm::Cork, &[])?;
        }
        let old = at(cx, h, this, It::KSocket)?;
        if !old.is_undefined_or_null() {
            send(cx, h, old, Nm::Uncork, &[])?;
        }
        i += 1.0;
    }
    put(cx, h, this, It::KSocket, new)?;
    Ok(Local::undefined())
}

// ---- the headers --------------------------------------------------------------------------------------------

/// Throws `ERR_HTTP_HEADERS_SENT` if the head is made.
fn check_not_sent<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, what: &str) -> JsResult<()> {
    if is_on(cx, h, this, Nm::Header_)? {
        return Err(errors::throw_with(cx, Code::HttpHeadersSent, &[what]));
    }
    Ok(())
}

/// The keys of `o` that `Object.keys` gives.
pub(super) fn keys_of<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
) -> JsResult<Local<'s, ep9_vm::JsArray>> {
    let all = cx.own_property_keys(o)?;
    let out = cx.new_array();
    let mut n = 0;
    for i in 0..cx.array_length(all).unwrap_or(0) {
        let Some(key) = cx.dense_element(all, i).filter(|k| k.is_string()) else {
            continue;
        };
        let name = cx.to_property_key(key)?;
        let own = cx.get_own_property(o, name)?;
        if own.is_some_and(|d| d.enumerable == Some(true)) {
            cx.create_data_property_index_or_throw(out, n, key)?;
            n += 1;
        }
    }
    Ok(out)
}

/// `f` for each entry `[name, value]` of `this[kOutHeaders]`.
fn each_header<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    mut f: impl FnMut(&mut Cx<'s>, u64, Local<'s>, Local<'s>) -> JsResult<()>,
) -> JsResult<()> {
    let headers = at(cx, h, this, It::KOutHeaders)?;
    let Some(headers) = headers.as_object() else {
        return Ok(());
    };
    let keys = keys_of(cx, headers)?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        let key = cx.dense_element(keys, i).unwrap_or(Local::undefined());
        let name = cx.to_property_key(key)?;
        let entry = cx.get(headers, name)?;
        f(cx, i, key, entry)?;
    }
    Ok(())
}

fn render_headers_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    check_not_sent(cx, h, this, "render")?;
    let out = cx.new_object();
    each_header(cx, h, this, |cx, _, _, entry| {
        let (name, value) = (nth(cx, entry, 0)?, nth(cx, entry, 1)?);
        let key = cx.to_property_key(name)?;
        cx.put(out, key, value)
    })?;
    Ok(out.into())
}

fn set_header_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    set_one(cx, h, this, args.get(0), args.get(1))?;
    Ok(this)
}

/// `setHeader(name, value)`.
pub(super) fn set_one<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    name: Local<'s>,
    value: Local<'s>,
) -> JsResult<()> {
    check_not_sent(cx, h, this, "set")?;
    let text = check_new(cx, h, this, name, value)?;
    let mut headers = at(cx, h, this, It::KOutHeaders)?;
    if headers.is_null() {
        headers = cx.new_object_with_proto(Local::null()).into();
        put(cx, h, this, It::KOutHeaders, headers)?;
    }
    let (key, _) = lower_key(cx, h, text)?;
    let entry = cx.create_array_from_list(&[name, value])?;
    cx.write_prop(headers, key, entry.into())
}

/// The checks of `setHeader` and `appendHeader`: the name as a string.
fn check_new<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    name: Local<'s>,
    value: Local<'s>,
) -> JsResult<Local<'s, JsString>> {
    let text = check_name(cx, name, "Header name")?;
    let is_loose = !value.is_undefined() && is_loose(cx, h, this)?;
    check_value(cx, name, value, is_loose)?;
    Ok(text)
}

fn set_headers_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    check_not_sent(cx, h, this, "set")?;
    let given = args.get(0);
    let is_good = cx.to_boolean(given)
        && !cx.is_array(given)
        && read(cx, given, "keys")?.is_callable()
        && read(cx, given, "get")?.is_callable();
    if !is_good {
        let expected = ["Headers".into(), "Map".into()];
        let name = "headers".into();
        return Err(errors::invalid_arg_type(cx, &name, &expected, given));
    }
    let mut cookies: Option<Local<'s, ep9_vm::JsArray>> = None;
    let mut all = cx.get_iterator(given)?;
    while let Some(entry) = cx.iterator_step_value(&mut all)? {
        let done = one_of_headers(cx, h, this, entry, &mut cookies);
        if done.is_err() {
            return cx.iterator_close(&all, done).map(|()| this);
        }
    }
    if let Some(cookies) = cookies {
        let name = cx.key("set-cookie").value();
        send(cx, h, this, Nm::SetHeader, &[name, cookies.into()])?;
    }
    Ok(this)
}

/// One entry of the argument of `setHeaders`. All cookies go in together at the end.
fn one_of_headers<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    entry: Local<'s>,
    cookies: &mut Option<Local<'s, ep9_vm::JsArray>>,
) -> JsResult<()> {
    let (key, value) = (nth(cx, entry, 0)?, nth(cx, entry, 1)?);
    let is_cookie = match key.as_string() {
        Some(s) => common::with_text(cx, s, |t| matches!(t, JsStr::Latin1(b"set-cookie")))?,
        None => false,
    };
    if !is_cookie {
        send(cx, h, this, Nm::SetHeader, &[key, value])?;
        return Ok(());
    }
    let list = *cookies.get_or_insert_with(|| cx.new_array());
    if cx.is_array(value) {
        let mut each = cx.get_iterator(value)?;
        while let Some(v) = cx.iterator_step_value(&mut each)? {
            append(cx, list, v)?;
        }
        return Ok(());
    }
    append(cx, list, value)
}

fn append<'s>(cx: &mut Cx<'s>, list: Local<'s, ep9_vm::JsArray>, v: Local<'s>) -> JsResult<()> {
    let n = cx.array_length(list).unwrap_or(0);
    cx.create_data_property_index_or_throw(list, n, v)
}

fn append_header_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (name, value) = (args.get(0), args.get(1));
    check_not_sent(cx, h, this, "append")?;
    let text = check_new(cx, h, this, name, value)?;
    let headers = at(cx, h, this, It::KOutHeaders)?;
    let (key, _) = lower_key(cx, h, text)?;
    let mut entry = Local::undefined();
    if !headers.is_null() {
        entry = cx.read_prop(headers, key)?;
    }
    let Some(entry) = entry.as_object() else {
        return send(cx, h, this, Nm::SetHeader, &[name, value]);
    };
    let mut have = cx.get_index(entry, 1)?;
    if !cx.is_array(have) {
        have = cx.create_array_from_list(&[have])?.into();
        cx.set_index(entry, 1, have, true)?;
    }
    if cx.is_array(value) {
        let mut i = 0;
        while i < cx.array_length(value).unwrap_or(0) {
            let v = nth(cx, value, i)?;
            send(cx, h, have, Nm::Push, &[v])?;
            i += 1;
        }
    } else {
        send(cx, h, have, Nm::Push, &[value])?;
    }
    Ok(this)
}

/// The entry of the header `name` in `this[kOutHeaders]`, or undefined.
fn entry_of<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    name: Local<'s>,
) -> JsResult<Local<'s>> {
    validate::string(cx, name, "name".into())?;
    let headers = at(cx, h, this, It::KOutHeaders)?;
    match name.as_string() {
        Some(name) if !headers.is_null() => {
            let (key, _) = lower_key(cx, h, name)?;
            cx.read_prop(headers, key)
        }
        _ => Ok(Local::undefined()),
    }
}

fn get_header_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let entry = entry_of(cx, h, this, args.get(0))?;
    if entry.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    nth(cx, entry, 1)
}

fn has_header_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let entry = entry_of(cx, h, this, args.get(0))?;
    Ok(Local::boolean(cx.to_boolean(entry)))
}

fn get_header_names_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    match at(cx, h, this, It::KOutHeaders)?.as_object() {
        Some(headers) => Ok(keys_of(cx, headers)?.into()),
        None => Ok(cx.new_array().into()),
    }
}

fn get_raw_header_names_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let out = cx.new_array();
    each_header(cx, h, this, |cx, i, _, entry| {
        let name = nth(cx, entry, 0)?;
        cx.create_data_property_index_or_throw(out, i, name)
    })?;
    Ok(out.into())
}

fn get_headers_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let out = cx.new_object_with_proto(Local::null());
    each_header(cx, h, this, |cx, _, key, entry| {
        let value = nth(cx, entry, 1)?;
        let key = cx.to_property_key(key)?;
        cx.put(out, key, value)
    })?;
    Ok(out.into())
}

fn remove_header_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let name = args.get(0);
    validate::string(cx, name, "name".into())?;
    check_not_sent(cx, h, this, "remove")?;
    let Some(name) = name.as_string() else {
        return Ok(Local::undefined());
    };
    let (key, _) = lower_key(cx, h, name)?;
    let special = match header_of(cx, key.value())? {
        Special::Connection => Some((Nm::RemovedConnection_, true)),
        Special::Length => Some((Nm::RemovedContLen_, true)),
        Special::Encoding => Some((Nm::RemovedTe_, true)),
        Special::Date => Some((Nm::SendDate, false)),
        _ => None,
    };
    if let Some((flag, v)) = special {
        put(cx, h, this, flag, Local::boolean(v))?;
    }
    if let Some(headers) = at(cx, h, this, It::KOutHeaders)?.as_object() {
        cx.delete_property_or_throw(headers, key)?;
    }
    Ok(Local::undefined())
}

// ---- the text of the head -----------------------------------------------------------------------------------

/// A text that grows: bytes of Latin-1, or units from the first character above U+00FF on.
pub(super) enum HeadText {
    Bytes(Vec<u8>),
    Units(Vec<u16>),
}

impl HeadText {
    pub(super) fn new() -> HeadText {
        HeadText::Bytes(Vec::with_capacity(256))
    }

    pub(super) fn push(&mut self, more: &str) {
        self.push_text(JsStr::Latin1(more.as_bytes()));
    }

    fn push_text(&mut self, more: JsStr<'_>) {
        match (&mut *self, more) {
            (HeadText::Bytes(b), JsStr::Latin1(more)) => b.extend_from_slice(more),
            (HeadText::Units(u), JsStr::Latin1(more)) => {
                u.extend(more.iter().map(|&b| u16::from(b)))
            }
            (HeadText::Units(u), JsStr::Utf16(more)) => u.extend_from_slice(more),
            (HeadText::Bytes(b), JsStr::Utf16(more)) => {
                let mut units: Vec<u16> = b.iter().map(|&b| u16::from(b)).collect();
                units.extend_from_slice(more);
                *self = HeadText::Units(units);
            }
        }
    }

    pub(super) fn push_js<'s>(&mut self, cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<()> {
        common::with_text(cx, s, |t| self.push_text(t))
    }

    pub(super) fn finish<'s>(self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        Ok(match self {
            HeadText::Bytes(b) => cx.new_string_latin1(&b)?.into(),
            HeadText::Units(u) => cx.new_string_utf16(&u)?.into(),
        })
    }
}

/// The headers that say something about the connection or the body.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Special {
    None,
    Connection,
    Encoding,
    Length,
    Date,
    Expect,
    Trailer,
    KeepAlive,
    Disposition,
    Cookie,
}

/// What the header `name` is, in any case.
fn header_of<'s>(cx: &mut Cx<'s>, name: Local<'s>) -> JsResult<Special> {
    let Some(name) = name.as_string() else {
        return Ok(Special::None);
    };
    common::with_text(cx, name, |t| {
        let JsStr::Latin1(t) = t else {
            return Special::None;
        };
        let rows: &[(&[u8], Special)] = match t.len() {
            4 => &[(b"date", Special::Date)],
            6 => &[(b"expect", Special::Expect), (b"cookie", Special::Cookie)],
            7 => &[(b"trailer", Special::Trailer)],
            10 => &[
                (b"connection", Special::Connection),
                (b"keep-alive", Special::KeepAlive),
            ],
            14 => &[(b"content-length", Special::Length)],
            17 => &[(b"transfer-encoding", Special::Encoding)],
            19 => &[(b"content-disposition", Special::Disposition)],
            _ => &[],
        };
        rows.iter()
            .find(|(name, _)| t.eq_ignore_ascii_case(name))
            .map_or(Special::None, |row| row.1)
    })
}

/// `state` of `_storeHeader`.
struct Head {
    text: HeadText,
    has_connection: bool,
    has_length: bool,
    has_encoding: bool,
    has_date: bool,
    has_expect: bool,
    has_trailer: bool,
    /// The names and values of a call are checked; those of `setHeader` were.
    is_checked: bool,
    is_loose: bool,
}

/// `'' + v`.
fn as_text<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    if let Some(s) = v.as_string() {
        return Ok(s);
    }
    let v = if v.is_object() {
        cx.to_primitive(v, ToPrimitiveHint::Default)?
    } else {
        v
    };
    cx.to_string(v)
}

fn store_header_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    store_head(cx, h, this, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

/// `_storeHeader(firstLine, headers)`: makes `this._header`. `headers` is `this[kOutHeaders]`, an object, a list of
/// pairs, or a flat list.
pub(super) fn store_head<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    first_line: Local<'s>,
    headers: Local<'s>,
) -> JsResult<()> {
    let is_loose = is_loose(cx, h, this)?;
    let mut text = HeadText::new();
    let first_line = as_text(cx, first_line)?;
    text.push_js(cx, first_line)?;
    store_rest(cx, h, this, (text, is_loose), headers)
}

/// `this._storeHeader('HTTP/1.1 code message\r\n', headers)`: the first line is no string for the method of here.
pub(super) fn store_status_head<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    (code, message): (i32, Local<'s>),
    headers: Local<'s>,
) -> JsResult<()> {
    let mut text = HeadText::new();
    text.push("HTTP/1.1 ");
    // (a status has 3 digits)
    let digits = [code / 100, code / 10 % 10, code % 10].map(|d| b'0' + d as u8);
    text.push_text(JsStr::Latin1(&digits));
    text.push(" ");
    let message = as_text(cx, message)?;
    text.push_js(cx, message)?;
    text.push("\r\n");
    let f = at(cx, h, this, Nm::StoreHeader_)?;
    if cx.runs_host(f, store_header) {
        let is_loose = is_loose(cx, h, this)?;
        return store_rest(cx, h, this, (text, is_loose), headers);
    }
    let line = text.finish(cx)?;
    send_to(cx, f, this, Nm::StoreHeader_, &[line, headers])?;
    Ok(())
}

/// `_storeHeader` behind the first line.
fn store_rest<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    (text, is_loose): (HeadText, bool),
    headers: Local<'s>,
) -> JsResult<()> {
    let mut head = Head {
        text,
        has_connection: false,
        has_length: false,
        has_encoding: false,
        has_date: false,
        has_expect: false,
        has_trailer: false,
        is_checked: true,
        is_loose,
    };
    if cx.to_boolean(headers) {
        store_all(cx, h, this, &mut head, headers)?;
    }

    if is_on(cx, h, this, Nm::SendDate)? && !head.has_date {
        let date = utc_date(cx, h)?;
        head.text.push("Date: ");
        let date = cx.to_string(date)?;
        head.text.push_js(cx, date)?;
        head.text.push("\r\n");
    }

    // A 204 and a 304 have no body: no zero chunk, and the connection closes.
    let is_chunked = is_on(cx, h, this, Nm::ChunkedEncoding)?;
    if is_chunked {
        let status = at(cx, h, this, Nm::StatusCode)?.as_number();
        if status == Some(204.0) || status == Some(304.0) {
            put(cx, h, this, Nm::ChunkedEncoding, Local::boolean(false))?;
            put(cx, h, this, Nm::ShouldKeepAlive, Local::boolean(false))?;
        }
    }

    store_connection(cx, h, this, &mut head)?;
    if !head.has_length && !head.has_encoding {
        store_length(cx, h, this, &mut head)?;
    }

    let is_chunked = at(cx, h, this, Nm::ChunkedEncoding)?;
    if is_chunked.as_bool() != Some(true) && head.has_trailer {
        return Err(errors::throw_with(cx, Code::HttpTrailerInvalid, &[]));
    }
    head.text.push("\r\n");
    let text = head.text.finish(cx)?;
    put(cx, h, this, Nm::Header_, text)?;
    put(cx, h, this, Nm::HeaderSent_, Local::boolean(false))?;
    if head.has_expect {
        let empty = h.key(cx, Nm::Empty)?.value();
        send_data(cx, h, this, [empty, Local::undefined(), Local::undefined()])?;
    }
    Ok(())
}

/// The lines of the argument `headers`.
fn store_all<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    head: &mut Head,
    headers: Local<'s>,
) -> JsResult<()> {
    let own = at(cx, h, this, It::KOutHeaders)?;
    if own.is_object() && own.is_same_bits(&headers) {
        head.is_checked = false;
        return each_header(cx, h, this, |cx, _, _, entry| {
            let pair = (nth(cx, entry, 0)?, nth(cx, entry, 1)?);
            store_line(cx, h, this, head, pair)
        });
    }
    if cx.is_array(headers) {
        let length = |cx: &mut Cx<'s>| cx.array_length(headers).unwrap_or(0);
        let first = nth(cx, headers, 0)?;
        if cx.is_array(first) {
            let mut i = 0;
            while i < length(cx) {
                let entry = nth(cx, headers, i)?;
                let pair = (nth(cx, entry, 0)?, nth(cx, entry, 1)?);
                store_line(cx, h, this, head, pair)?;
                i += 1;
            }
            return Ok(());
        }
        if length(cx) % 2 != 0 {
            let name = "headers".into();
            let why = "is invalid".into();
            return Err(errors::invalid_arg_value(cx, &name, headers, &why));
        }
        let mut i = 0;
        while i < length(cx) {
            let pair = (nth(cx, headers, i)?, nth(cx, headers, i + 1)?);
            store_line(cx, h, this, head, pair)?;
            i += 2;
        }
        return Ok(());
    }
    let Some(o) = headers.as_object() else {
        return Ok(());
    };
    let keys = keys_of(cx, o)?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        let key = cx.dense_element(keys, i).unwrap_or(Local::undefined());
        let name = cx.to_property_key(key)?;
        // (a getter before it can have taken it away)
        if cx.has_own_property(o, name)? {
            let value = cx.get(o, name)?;
            store_line(cx, h, this, head, (key, value))?;
        }
    }
    Ok(())
}

/// `processHeader(..)`: one name with its value, or with a list of them.
fn store_line<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    head: &mut Head,
    (key, mut value): (Local<'s>, Local<'s>),
) -> JsResult<()> {
    if head.is_checked {
        check_name(cx, key, "Header name")?;
    }
    let kind = header_of(cx, key)?;
    // With a length, the value of this header is Latin-1: its bytes go in as UTF-8 text (RFC 6266, 4.3).
    if kind == Special::Disposition && is_on(cx, h, this, Nm::ContentLength_)? {
        if cx.is_array(value) {
            let mut i = 0;
            while i < cx.array_length(value).unwrap_or(0) {
                let one = nth(cx, value, i)?;
                let one = latin1_buffer(cx, h, one)?;
                if let Some(list) = value.as_object() {
                    cx.set_index(list, i, one, true)?;
                }
                i += 1;
            }
        } else {
            value = latin1_buffer(cx, h, value)?;
        }
    }
    if cx.is_array(value) {
        let n = cx.array_length(value).unwrap_or(0);
        let name = as_text(cx, key)?;
        if (n < 2 || kind != Special::Cookie) && !is_unique(cx, h, this, name)? {
            let mut i = 0;
            while i < cx.array_length(value).unwrap_or(0) {
                let one = nth(cx, value, i)?;
                store_value(cx, h, this, head, (key, one), kind)?;
                i += 1;
            }
            return Ok(());
        }
        value = joined(cx, value)?;
    }
    store_value(cx, h, this, head, (key, value), kind)
}

/// `value.join('; ')`.
fn joined<'s>(cx: &mut Cx<'s>, value: Local<'s>) -> JsResult<Local<'s>> {
    let f = read(cx, value, "join")?;
    let between = cx.key("; ").value();
    cx.call(f, value, &[between])
}

/// `Buffer.from(v, 'latin1')`.
fn latin1_buffer<'s>(cx: &mut Cx<'s>, h: H<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    let k = keep_of(cx, h)?;
    if let Some(s) = v.as_string() {
        let bytes = buffer::text_bytes(cx, s, Enc::Latin1)?;
        return buffer::new_buffer(cx, k, &bytes);
    }
    let module = super::get(cx, k, "node:buffer")?;
    let class = read(cx, module, "Buffer")?;
    let from = read(cx, class, "from")?;
    let encoding = cx.key("latin1").value();
    cx.call(from, class, &[v, encoding])
}

/// `storeHeader(..)` and `matchHeader(..)`: one line, and what it says.
fn store_value<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    head: &mut Head,
    (key, value): (Local<'s>, Local<'s>),
    kind: Special,
) -> JsResult<()> {
    if head.is_checked {
        check_value(cx, key, value, head.is_loose)?;
    }
    let (name, text) = (as_text(cx, key)?, as_text(cx, value)?);
    head.text.push_js(cx, name)?;
    head.text.push(": ");
    head.text.push_js(cx, text)?;
    head.text.push("\r\n");
    let (no, yes) = (Local::boolean(false), Local::boolean(true));
    match kind {
        Special::Connection => {
            head.has_connection = true;
            put(cx, h, this, Nm::RemovedConnection_, no)?;
            let flag = match has_word(cx, value, b"close")? {
                true => Nm::Last_,
                false => Nm::ShouldKeepAlive,
            };
            put(cx, h, this, flag, yes)?;
        }
        Special::Encoding => {
            head.has_encoding = true;
            put(cx, h, this, Nm::RemovedTe_, no)?;
            if has_word(cx, value, b"chunked")? {
                put(cx, h, this, Nm::ChunkedEncoding, yes)?;
            }
        }
        Special::Length => {
            head.has_length = true;
            let n = cx.to_number(value)?;
            put(cx, h, this, Nm::ContentLength_, Local::number(n))?;
            put(cx, h, this, Nm::RemovedContLen_, no)?;
        }
        Special::Date => head.has_date = true,
        Special::Expect => head.has_expect = true,
        Special::Trailer => head.has_trailer = true,
        Special::KeepAlive => put(cx, h, this, Nm::DefaultKeepAlive_, no)?,
        Special::None | Special::Disposition | Special::Cookie => {}
    }
    Ok(())
}

/// The `Connection` line, and `Keep-Alive`.
fn store_connection<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    head: &mut Head,
) -> JsResult<()> {
    let stays = is_on(cx, h, this, Nm::ShouldKeepAlive)?;
    if is_on(cx, h, this, Nm::RemovedConnection_)? {
        return put(cx, h, this, Nm::Last_, Local::boolean(!stays));
    }
    if head.has_connection {
        return Ok(());
    }
    let sends = stays
        && (head.has_length
            || is_on(cx, h, this, Nm::ChunkedByDefault)?
            || is_on(cx, h, this, Nm::Agent)?);
    if !sends {
        put(cx, h, this, Nm::Last_, Local::boolean(true))?;
        head.text.push("Connection: close\r\n");
        return Ok(());
    }
    if is_on(cx, h, this, Nm::MaxRequestsReached)? {
        head.text.push("Connection: close\r\n");
        return Ok(());
    }
    head.text.push("Connection: keep-alive\r\n");
    let timeout = at(cx, h, this, Nm::KeepAliveTimeout_)?;
    if cx.to_boolean(timeout) && is_on(cx, h, this, Nm::DefaultKeepAlive_)? {
        let seconds = (cx.to_number(timeout)? / 1000.0).floor();
        let seconds = cx.to_rust_string(Local::number(seconds))?;
        head.text.push("Keep-Alive: timeout=");
        head.text.push(&seconds);
        let most = at(cx, h, this, Nm::MaxRequestsPerSocket_)?;
        if cx.to_int32(most)? > 0 {
            head.text.push(", max=");
            let most = cx.to_string(most)?;
            head.text.push_js(cx, most)?;
        }
        head.text.push("\r\n");
    }
    Ok(())
}

/// How the other side finds the end of the body: a length, chunks, or the end of the connection.
fn store_length<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, head: &mut Head) -> JsResult<()> {
    let (no, yes) = (Local::boolean(false), Local::boolean(true));
    if !is_on(cx, h, this, Nm::HasBody_)? {
        return put(cx, h, this, Nm::ChunkedEncoding, no);
    }
    if !is_on(cx, h, this, Nm::ChunkedByDefault)? {
        return put(cx, h, this, Nm::Last_, yes);
    }
    if !head.has_trailer && !is_on(cx, h, this, Nm::RemovedContLen_)? {
        let n = at(cx, h, this, Nm::ContentLength_)?;
        if n.is_number() {
            let n = cx.to_rust_string(n)?;
            head.text.push("Content-Length: ");
            head.text.push(&n);
            head.text.push("\r\n");
            return Ok(());
        }
    }
    if !is_on(cx, h, this, Nm::RemovedTe_)? {
        head.text.push("Transfer-Encoding: chunked\r\n");
        return put(cx, h, this, Nm::ChunkedEncoding, yes);
    }
    // The program took both headers away: the body ends with the connection.
    put(cx, h, this, Nm::Last_, yes)
}

fn implicit_header_steps<'s>(
    cx: &mut Cx<'s>,
    _h: H<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let words = ["_implicitHeader()"];
    Err(errors::throw_with(cx, Code::MethodNotImplemented, &words))
}

// ---- to the socket ------------------------------------------------------------------------------------------

/// `this._send(data, encoding, callback)`.
fn send_data<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: [Local<'s>; 3],
) -> JsResult<Local<'s>> {
    let f = at(cx, h, this, Nm::Send_)?;
    if cx.runs_host(f, send_) {
        return send_now(cx, h, this, args);
    }
    send_to(cx, f, this, Nm::Send_, &args)
}

/// `send_data` of a part of the body: a method of the program gets its length in bytes as well.
fn send_part<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: [Local<'s>; 3],
    len: Option<f64>,
) -> JsResult<Local<'s>> {
    let f = at(cx, h, this, Nm::Send_)?;
    if cx.runs_host(f, send_) {
        return send_now(cx, h, this, args);
    }
    let [data, encoding, callback] = args;
    let len = len.map_or(Local::undefined(), Local::number);
    send_to(cx, f, this, Nm::Send_, &[data, encoding, callback, len])
}

fn send_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    send_now(cx, h, this, [args.get(0), args.get(1), args.get(2)])
}

/// `_send(..)`: the head goes out with the first part of the body.
fn send_now<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    [mut data, encoding, callback]: [Local<'s>; 3],
) -> JsResult<Local<'s>> {
    if !is_on(cx, h, this, Nm::HeaderSent_)? {
        let head = at(cx, h, this, Nm::Header_)?;
        if !head.is_null() {
            let text = data.as_string();
            let is_plain = match (text, encoding.as_string()) {
                (None, _) => false,
                (_, Some(e)) => common::with_text(cx, e, |t| {
                    matches!(t, JsStr::Latin1(b"utf8" | b"latin1" | b""))
                })?,
                (_, None) => !cx.to_boolean(encoding),
            };
            match text {
                Some(text) if is_plain => {
                    let head = as_text(cx, head)?;
                    data = if cx.string_len(text) == 0 {
                        head.into()
                    } else {
                        cx.string_concat(head, text)?.into()
                    };
                }
                _ => {
                    let latin1 = cx.key("latin1").value();
                    let entry = new_entry(cx, h, [head, latin1, Local::null()])?;
                    let list = at(cx, h, this, Nm::OutputData)?;
                    let f = read(cx, list, "unshift")?;
                    cx.call(f, list, &[entry])?;
                    let n = length_of(cx, head)?;
                    add_pending(cx, h, this, n)?;
                }
            }
            put(cx, h, this, Nm::HeaderSent_, Local::boolean(true))?;
        }
    }
    let f = at(cx, h, this, Nm::WriteRaw_)?;
    if cx.runs_host(f, write_raw) {
        return write_raw_now(cx, h, this, [data, encoding, callback]);
    }
    send_to(cx, f, this, Nm::WriteRaw_, &[data, encoding, callback])
}

/// `{ data, encoding, callback }`.
fn new_entry<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    [data, encoding, callback]: [Local<'s>; 3],
) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    for (name, v) in [
        (Nm::Data, data),
        (Nm::Encoding, encoding),
        (Nm::Callback, callback),
    ] {
        let key = h.key(cx, name)?;
        cx.create_data_property_or_throw(o, key, v)?;
    }
    Ok(o.into())
}

/// `v.length` as a number.
fn length_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    if let Some(s) = v.as_string() {
        return Ok(cx.string_len(s) as f64);
    }
    let n = cx.get_v(v, "length")?;
    cx.to_number(n)
}

/// `this.outputSize += n; this._onPendingData(n)`.
fn add_pending<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, n: f64) -> JsResult<()> {
    let have = number_at(cx, h, this, Nm::OutputSize)?;
    put(cx, h, this, Nm::OutputSize, Local::number(have + n))?;
    let f = at(cx, h, this, Nm::OnPendingData_)?;
    if !cx.runs_host(f, nop) {
        send_to(cx, f, this, Nm::OnPendingData_, &[Local::number(n)])?;
    }
    Ok(())
}

fn write_raw_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    write_raw_now(cx, h, this, [args.get(0), args.get(1), args.get(2)])
}

/// `_writeRaw(data, encoding, callback)`: to the socket if this message has its turn, else into the queue.
fn write_raw_now<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    [data, mut encoding, mut callback]: [Local<'s>; 3],
) -> JsResult<Local<'s>> {
    let socket = at(cx, h, this, It::KSocket)?;
    if !socket.is_undefined_or_null() && is_on(cx, h, socket, Nm::Destroyed)? {
        return Ok(Local::boolean(false));
    }
    if encoding.is_callable() {
        (callback, encoding) = (encoding, Local::null());
    }
    if cx.to_boolean(socket)
        && at(cx, h, socket, Nm::HttpMessage_)?.is_same_bits(&this)
        && is_on(cx, h, socket, Nm::Writable)?
    {
        let queue = at(cx, h, this, Nm::OutputData)?;
        if length_of(cx, queue)? != 0.0 {
            send(cx, h, this, Nm::FlushOutput_, &[socket])?;
        }
        return send(cx, h, socket, Nm::Write, &[data, encoding, callback]);
    }
    let entry = new_entry(cx, h, [data, encoding, callback])?;
    let queue = at(cx, h, this, Nm::OutputData)?;
    send(cx, h, queue, Nm::Push, &[entry])?;
    let n = length_of(cx, data)?;
    add_pending(cx, h, this, n)?;
    let size = number_at(cx, h, this, Nm::OutputSize)?;
    let mark = number_at(cx, h, this, It::KHighWaterMark)?;
    Ok(Local::boolean(size < mark))
}

fn flush_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let socket = at(cx, h, this, It::KSocket)?;
    if socket.is_undefined_or_null() || !is_on(cx, h, socket, Nm::Writable)? {
        return Ok(Local::undefined());
    }
    let ret = send(cx, h, this, Nm::FlushOutput_, &[socket])?;
    if is_on(cx, h, this, Nm::Finished)? {
        send(cx, h, this, Nm::Finish_, &[])?;
    } else if is_on(cx, h, this, It::KNeedDrain)? && ret.as_bool() != Some(false) {
        put(cx, h, this, It::KNeedDrain, Local::boolean(false))?;
        emit(cx, h, this, "drain", &[])?;
    }
    Ok(Local::undefined())
}

fn flush_output_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let socket = args.get(0);
    let queue = at(cx, h, this, Nm::OutputData)?;
    let n = length_of(cx, queue)?;
    if n <= 0.0 {
        return Ok(Local::undefined());
    }
    send(cx, h, socket, Nm::Cork, &[])?;
    let mut ret = Local::undefined();
    for i in 0..n as u64 {
        let entry = nth(cx, queue, i)?;
        let data = at(cx, h, entry, Nm::Data)?;
        let encoding = at(cx, h, entry, Nm::Encoding)?;
        let callback = at(cx, h, entry, Nm::Callback)?;
        put(cx, h, entry, Nm::Data, Local::null())?;
        ret = send(cx, h, socket, Nm::Write, &[data, encoding, callback])?;
    }
    send(cx, h, socket, Nm::Uncork, &[])?;
    let list = cx.new_array();
    put(cx, h, this, Nm::OutputData, list)?;
    let size = number_at(cx, h, this, Nm::OutputSize)?;
    send(cx, h, this, Nm::OnPendingData_, &[Local::number(-size)])?;
    put(cx, h, this, Nm::OutputSize, Local::int32(0))?;
    Ok(ret)
}

fn flush_headers_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if !is_on(cx, h, this, Nm::Header_)? {
        send(cx, h, this, Nm::ImplicitHeader_, &[])?;
    }
    let empty = h.key(cx, Nm::Empty)?.value();
    send_data(cx, h, this, [empty, Local::undefined(), Local::undefined()])?;
    Ok(Local::undefined())
}

fn cork_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    cork_now(cx, h, this)?;
    Ok(Local::undefined())
}

fn cork_now<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>) -> JsResult<()> {
    let n = number_at(cx, h, this, It::KCorked)?;
    put(cx, h, this, It::KCorked, Local::number(n + 1.0))?;
    cork_socket(cx, h, this)
}

/// `this[kSocket]?.cork()`.
fn cork_socket<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>) -> JsResult<()> {
    let socket = at(cx, h, this, It::KSocket)?;
    if cx.to_boolean(socket) {
        send(cx, h, socket, Nm::Cork, &[])?;
    }
    Ok(())
}

fn uncork_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = number_at(cx, h, this, It::KCorked)?;
    put(cx, h, this, It::KCorked, Local::number(n - 1.0))?;
    let socket = at(cx, h, this, It::KSocket)?;
    // (`finally { socket?.uncork() }`)
    let done = write_chunks(cx, h, this, socket);
    let (kept, wrote) = match done {
        Ok(wrote) => (None, wrote),
        Err(t) => (Some(cx.catch_exception(t)?), false),
    };
    if !socket.is_undefined_or_null() {
        send(cx, h, socket, Nm::Uncork, &[])?;
    }
    if let Some(e) = kept {
        return Err(cx.throw(e));
    }
    if wrote
        && is_on(cx, h, this, It::KNeedDrain)?
        && number_at(cx, h, this, Nm::WritableLength)? == 0.0
    {
        put(cx, h, this, It::KNeedDrain, Local::boolean(false))?;
        emit(cx, h, this, "drain", &[])?;
    }
    Ok(Local::undefined())
}

/// The part of `uncork()` before the socket: all chunks that wait go out as one. True if there were some.
fn write_chunks<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    socket: Local<'s>,
) -> JsResult<bool> {
    let chunks = at(cx, h, this, It::KChunkedBuffer)?;
    if number_at(cx, h, this, It::KCorked)? != 0.0 || length_of(cx, chunks)? == 0.0 {
        return Ok(false);
    }
    let size = number_at(cx, h, this, It::KChunkedLength)?;
    let nop = h.item(cx, It::Nop);
    let is_gone = is_on(cx, h, this, Nm::Destroyed)?
        || (!socket.is_undefined_or_null() && is_on(cx, h, socket, Nm::Destroyed)?);
    if is_gone {
        let e = write_error(cx, h, this, socket)?;
        let mut i = 2;
        while (i as f64) < length_of(cx, chunks)? {
            let callback = nth(cx, chunks, i)?;
            if !callback.is_same_bits(&nop) {
                tick(cx, h, &[callback, e])?;
            }
            i += 3;
        }
        cx.put(chunks, "length", Local::int32(0))?;
        put(cx, h, this, It::KChunkedLength, Local::int32(0))?;
        return Ok(false);
    }
    if !is_on(cx, h, this, Nm::ChunkedEncoding)? {
        return Err(assertion(cx));
    }
    let callbacks = cx.new_array();
    let crlf = h.item(cx, It::Crlf);
    let null = Local::null();
    chunk_head(cx, h, this, size)?;
    let mut i = 0;
    while (i as f64) < length_of(cx, chunks)? {
        let (chunk, encoding) = (nth(cx, chunks, i)?, nth(cx, chunks, i + 1)?);
        send_data(cx, h, this, [chunk, encoding, null])?;
        let callback = nth(cx, chunks, i + 2)?;
        append(cx, callbacks, callback)?;
        i += 3;
    }
    let all = closure(cx, h, call_all, ("", 1), &[callbacks.into()]);
    send_data(cx, h, this, [crlf, null, all])?;
    let chunks = at(cx, h, this, It::KChunkedBuffer)?;
    cx.put(chunks, "length", Local::int32(0))?;
    put(cx, h, this, It::KChunkedLength, Local::int32(0))?;
    Ok(true)
}

/// The line in front of a chunk with `size` bytes.
fn chunk_head<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, size: f64) -> JsResult<()> {
    let text = super::text(cx, &format!("{:x}", size as u64))?;
    let latin1 = cx.key("latin1").value();
    send_data(cx, h, this, [text, latin1, Local::null()])?;
    let crlf = h.item(cx, It::Crlf);
    send_data(cx, h, this, [crlf, Local::null(), Local::null()])?;
    Ok(())
}

/// `(err) => { for (const callback of callbacks) callback(err); }`.
fn call_all<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = bound(cx, &args)?;
    let all = state.item(cx, 1u64);
    let mut i = 0;
    while i < cx.array_length(all).unwrap_or(0) {
        let f = nth(cx, all, i)?;
        call(cx, f, &[args.get(0)])?;
        i += 1;
    }
    Ok(Local::undefined())
}

/// The error of the callbacks whose data never went out.
fn write_error<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    socket: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = at(cx, h, this, It::KErrored)?;
    if cx.to_boolean(own) {
        return Ok(own);
    }
    let state = at_if(cx, h, socket, Nm::WritableState_)?;
    let of_socket = at_if(cx, h, state, Nm::Errored)?;
    if cx.to_boolean(of_socket) {
        return Ok(of_socket);
    }
    host::error_of(cx, Code::StreamDestroyed, &["write"])
}

/// `assert(false)` of `internal/assert`.
#[cold]
pub(super) fn assertion(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    let mut text = Text::new();
    text.push(
        "This is caused by either a bug in Node.js or incorrect usage of Node.js internals.\n\
         Please open an issue with this stack trace at https://github.com/nodejs/node/issues\n",
    );
    errors::throw(cx, Code::InternalAssertion, text)
}

fn set_timeout_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (ms, callback) = (args.get(0), args.get(1));
    if cx.to_boolean(callback) {
        let event = cx.key("timeout").value();
        send(cx, h, this, Nm::On, &[event, callback])?;
    }
    let socket = at(cx, h, this, It::KSocket)?;
    if cx.to_boolean(socket) {
        send(cx, h, socket, Nm::SetTimeout, &[ms])?;
    } else {
        let event = cx.key("socket").value();
        let later = closure(cx, h, on_socket, ("socketSetTimeoutOnConnect", 1), &[ms]);
        send(cx, h, this, Nm::Once, &[event, later])?;
    }
    Ok(this)
}

fn on_socket<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let ms = state.item(cx, 1u64);
    send(cx, h, args.get(0), Nm::SetTimeout, &[ms])?;
    Ok(Local::undefined())
}

fn destroy_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    if is_on(cx, h, this, Nm::Destroyed)? {
        return Ok(this);
    }
    let err = args.get(0);
    put(cx, h, this, Nm::Destroyed, Local::boolean(true))?;
    put(cx, h, this, It::KErrored, err)?;
    let chunks = at(cx, h, this, It::KChunkedBuffer)?;
    if length_of(cx, chunks)? != 0.0 {
        put(cx, h, this, It::KCorked, Local::int32(1))?;
        send(cx, h, this, Nm::Uncork, &[])?;
    }
    let socket = at(cx, h, this, It::KSocket)?;
    if cx.to_boolean(socket) {
        send(cx, h, socket, Nm::Destroy, &[err])?;
    } else {
        let at = It::EmitDestroyNt;
        let f = function(cx, h, at, ("emitDestroyNT", 1), emit_destroy_nt)?;
        tick(cx, h, &[f, this])?;
    }
    Ok(this)
}

fn emit_destroy_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let message = args.get(0);
    if !is_on(cx, h, message, Nm::Closed_)? {
        put(cx, h, message, Nm::Closed_, Local::boolean(true))?;
        emit(cx, h, message, "close", &[])?;
    }
    Ok(Local::undefined())
}

// ---- write --------------------------------------------------------------------------------------------------

fn write_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (mut encoding, mut callback) = (args.get(1), args.get(2));
    if encoding.is_callable() {
        (callback, encoding) = (encoding, Local::null());
    }
    let ret = write_part(cx, h, this, [args.get(0), encoding, callback], false)?;
    if !cx.to_boolean(ret) {
        put(cx, h, this, It::KNeedDrain, Local::boolean(true))?;
    }
    Ok(ret)
}

/// The count of the bytes of a chunk: a string or a Uint8Array.
fn bytes_of<'s>(cx: &mut Cx<'s>, chunk: Local<'s>, encoding: Local<'s>) -> JsResult<f64> {
    if let Some(s) = chunk.as_string() {
        let enc = buffer::name_enc(cx, encoding)?.unwrap_or(Enc::Utf8);
        // (each form of the string gives the same count, so a long body needs no look for wide characters)
        let flat = cx.flatten(s)?;
        return Ok(byte_len(cx.string_units(flat), enc) as f64);
    }
    let view = ViewBytes::of_uint8(cx, chunk)?;
    Ok(view.map_or(0.0, |v| v.room() as f64))
}

fn is_uint8<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    Ok(ViewBytes::of_uint8(cx, v)?.is_some())
}

/// `onError(msg, err, callback)`.
fn on_error<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    message: Local<'s>,
    err: Local<'s>,
    callback: Local<'s>,
) -> JsResult<()> {
    if is_on(cx, h, message, Nm::Destroyed)? {
        return Ok(());
    }
    let f = function(cx, h, It::EmitErrorNt, ("emitErrorNt", 3), emit_error_nt)?;
    tick(cx, h, &[f, message, err, callback])
}

fn emit_error_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let (message, err) = (args.get(0), args.get(1));
    call(cx, args.get(2), &[err])?;
    if at(cx, h, message, Nm::Emit)?.is_callable() && !is_on(cx, h, message, Nm::Destroyed)? {
        emit(cx, h, message, "error", &[err])?;
    }
    Ok(Local::undefined())
}

/// `strictContentLength(msg)`: the length of the head must be that of the body.
fn has_strict_length<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>) -> JsResult<bool> {
    if !is_on(cx, h, this, Nm::StrictContentLength)?
        || at(cx, h, this, Nm::ContentLength_)?.is_undefined_or_null()
        || !is_on(cx, h, this, Nm::HasBody_)?
        || is_on(cx, h, this, Nm::RemovedContLen_)?
        || is_on(cx, h, this, Nm::ChunkedEncoding)?
    {
        return Ok(false);
    }
    let has = read(cx, this, "hasHeader")?;
    let name = cx.key("transfer-encoding").value();
    let has = cx.call(has, this, &[name])?;
    Ok(!cx.to_boolean(has))
}

fn length_mismatch<'s>(cx: &mut Cx<'s>, body: f64, head: Local<'s>) -> ep9_vm::Throw {
    let words = (
        cx.to_rust_string(Local::number(body)),
        cx.to_rust_string(head),
    );
    match words {
        (Ok(body), Ok(head)) => {
            errors::throw_with(cx, Code::HttpContentLengthMismatch, &[&body, &head])
        }
        (Err(t), _) | (_, Err(t)) => t,
    }
}

/// `write_(msg, chunk, encoding, callback, fromEnd)`.
fn write_part<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    [mut chunk, encoding, mut callback]: [Local<'s>; 3],
    is_last: bool,
) -> JsResult<Local<'s>> {
    if !callback.is_callable() {
        callback = h.item(cx, It::Nop);
    }
    if chunk.is_null() {
        return Err(errors::throw_with(cx, Code::StreamNullValues, &[]));
    }
    if !chunk.is_string() && !is_uint8(cx, chunk)? {
        let expected = ["string".into(), "Buffer".into(), "Uint8Array".into()];
        let name = "chunk".into();
        return Err(errors::invalid_arg_type(cx, &name, &expected, chunk));
    }
    if is_on(cx, h, this, Nm::Finished)? {
        let e = host::error_of(cx, Code::StreamWriteAfterEnd, &[])?;
        if is_on(cx, h, this, Nm::Destroyed)? {
            tick(cx, h, &[callback, e])?;
        } else {
            on_error(cx, h, this, e, callback)?;
        }
        return Ok(Local::boolean(false));
    }
    if is_on(cx, h, this, Nm::Destroyed)? {
        let e = host::error_of(cx, Code::StreamDestroyed, &["write"])?;
        tick(cx, h, &[callback, e])?;
        return Ok(Local::boolean(false));
    }

    let mut size: Option<f64> = None;
    if is_on(cx, h, this, Nm::StrictContentLength)? {
        let n = bytes_of(cx, chunk, encoding)?;
        size = Some(n);
        let all = number_at(cx, h, this, It::KBytesWritten)? + n;
        if has_strict_length(cx, h, this)? {
            let head = at(cx, h, this, Nm::ContentLength_)?;
            let most = cx.to_number(head)?;
            let is_wrong = match is_last {
                true => all != most,
                false => all > most,
            };
            if is_wrong {
                return Err(length_mismatch(cx, all, head));
            }
        }
        put(cx, h, this, It::KBytesWritten, Local::number(all))?;
    }
    if !is_on(cx, h, this, Nm::Header_)? {
        if is_last {
            let n = match size {
                Some(n) => n,
                None => bytes_of(cx, chunk, encoding)?,
            };
            size = Some(n);
            put(cx, h, this, Nm::ContentLength_, Local::number(n))?;
        }
        send(cx, h, this, Nm::ImplicitHeader_, &[])?;
    }
    if !is_on(cx, h, this, Nm::HasBody_)? {
        if is_on(cx, h, this, It::KRejectBody)? {
            return Err(errors::throw_with(cx, Code::HttpBodyNotAllowed, &[]));
        }
        tick(cx, h, &[callback])?;
        return Ok(Local::boolean(true));
    }
    let is_chunked = is_on(cx, h, this, Nm::ChunkedEncoding)?;
    if is_chunked
        && chunk.is_string()
        && cx.to_boolean(encoding)
        && buffer::name_enc(cx, encoding)?.is_none()
    {
        return Err(unknown_encoding(cx, encoding));
    }
    if !is_last {
        let socket = at(cx, h, this, Nm::Socket)?;
        if cx.to_boolean(socket) && !is_on(cx, h, socket, Nm::WritableCorked)? {
            send(cx, h, this, Nm::Cork, &[])?;
            let at = It::ConnectionCorkNt;
            let f = function(cx, h, at, ("connectionCorkNT", 1), connection_cork_nt)?;
            tick(cx, h, &[f, this])?;
        }
    }
    if !is_chunked {
        return send_part(cx, h, this, [chunk, encoding, callback], size);
    }
    let is_corked = is_on(cx, h, this, It::KCorked)?;
    if length_of(cx, chunk)? != 0.0 {
        let n = match size {
            Some(n) => n,
            None => bytes_of(cx, chunk, encoding)?,
        };
        if is_corked {
            if !chunk.is_string() {
                chunk = as_buffer(cx, h, chunk)?;
            }
            wait_chunk(cx, h, this, [chunk, encoding, callback])?;
            let all = number_at(cx, h, this, It::KChunkedLength)? + n;
            put(cx, h, this, It::KChunkedLength, Local::number(all))?;
            return has_room(cx, h, this);
        }
        chunk_head(cx, h, this, n)?;
        let part = [chunk, encoding, Local::null()];
        send_part(cx, h, this, part, Some(n))?;
        let crlf = h.item(cx, It::Crlf);
        return send_data(cx, h, this, [crlf, Local::null(), callback]);
    }
    let chunks = at(cx, h, this, It::KChunkedBuffer)?;
    if is_corked && length_of(cx, chunks)? != 0.0 {
        wait_chunk(cx, h, this, [chunk, encoding, callback])?;
        return has_room(cx, h, this);
    }
    send_part(cx, h, this, [chunk, encoding, callback], size)
}

/// `this[kChunkedBuffer].push(chunk, encoding, callback)`.
fn wait_chunk<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: [Local<'s>; 3],
) -> JsResult<()> {
    let chunks = at(cx, h, this, It::KChunkedBuffer)?;
    send(cx, h, chunks, Nm::Push, &args)?;
    Ok(())
}

/// `msg.writableLength < msg.writableHighWaterMark`.
fn has_room<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let size = number_at(cx, h, this, Nm::WritableLength)?;
    let mark = number_at(cx, h, this, Nm::WritableHighWaterMark)?;
    Ok(Local::boolean(size < mark))
}

/// `chunk` as a Buffer: the socket gets it later.
fn as_buffer<'s>(cx: &mut Cx<'s>, h: H<'s>, chunk: Local<'s>) -> JsResult<Local<'s>> {
    let k = keep_of(cx, h)?;
    let module = super::get(cx, k, "node:buffer")?;
    let class = read(cx, module, "Buffer")?;
    if class.is_callable() && cx.instance_of(chunk, class)? {
        return Ok(chunk);
    }
    let f = h.item(cx, It::ToBuffer);
    call(cx, f, &[chunk])
}

fn connection_cork_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    if is_on(cx, h, args.get(0), It::KCorked)? {
        send(cx, h, args.get(0), Nm::Uncork, &[])?;
    }
    Ok(Local::undefined())
}

fn add_trailers_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let empty = h.key(cx, Nm::Empty)?.value();
    put(cx, h, this, Nm::Trailer_, empty)?;
    let given = args.get(0);
    if given.is_undefined_or_null() {
        return Err(cx.throw_type_error("Cannot convert undefined or null to object"));
    }
    let headers = cx.to_object(given)?;
    let is_list = cx.is_array(headers);
    let keys = keys_of(cx, headers)?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        let key = cx.dense_element(keys, i).unwrap_or(Local::undefined());
        let name = cx.to_property_key(key)?;
        let v = cx.get(headers, name)?;
        let (field, value) = if is_list {
            (nth(cx, v, 0)?, nth(cx, v, 1)?)
        } else {
            (key, v)
        };
        add_trailer(cx, h, this, field, value)?;
    }
    Ok(Local::undefined())
}

fn add_trailer<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    field: Local<'s>,
    mut value: Local<'s>,
) -> JsResult<()> {
    let name = check_name(cx, field, "Trailer name")?;
    let is_loose = is_loose(cx, h, this)?;
    if cx.is_array(value) {
        let n = cx.array_length(value).unwrap_or(0);
        if n > 1 && !is_unique(cx, h, this, name)? {
            for i in 0..n {
                let one = nth(cx, value, i)?;
                trailer_line(cx, h, this, field, one, is_loose)?;
            }
            return Ok(());
        }
        value = joined(cx, value)?;
    }
    trailer_line(cx, h, this, field, value, is_loose)
}

fn trailer_line<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    field: Local<'s>,
    value: Local<'s>,
    is_loose: bool,
) -> JsResult<()> {
    if is_bad_value(cx, value, is_loose)? {
        return Err(bad_char(cx, "trailer content", field));
    }
    let have = at(cx, h, this, Nm::Trailer_)?;
    let parts = [
        as_text(cx, have)?,
        as_text(cx, field)?,
        cx.new_string(": ")?,
        as_text(cx, value)?,
        cx.new_string("\r\n")?,
    ];
    let all = cx.concat_all(&parts)?;
    put(cx, h, this, Nm::Trailer_, all)
}

// ---- end ----------------------------------------------------------------------------------------------------

/// `flushEndCallbacks(msg, err)`.
fn run_end_callbacks<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    err: Local<'s>,
) -> JsResult<()> {
    let all = at(cx, h, this, It::KEndCallbacks)?;
    if all.is_null() {
        return Ok(());
    }
    put(cx, h, this, It::KEndCallbacks, Local::null())?;
    let mut i = 0;
    while i < cx.array_length(all).unwrap_or(0) {
        let f = nth(cx, all, i)?;
        cx.call(f, all, &[err])?;
        i += 1;
    }
    Ok(())
}

/// `queueEndCallback(msg, callback)`.
fn add_end_callback<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    callback: Local<'s>,
) -> JsResult<()> {
    if is_on(cx, h, this, It::KWritableFinished)? {
        let e = host::error_of(cx, Code::StreamAlreadyFinished, &["end"])?;
        call(cx, callback, &[e])?;
        return Ok(());
    }
    let err = at(cx, h, this, It::KFlushError)?;
    if !err.is_null() {
        return tick(cx, h, &[callback, err]);
    }
    let all = at(cx, h, this, It::KEndCallbacks)?;
    if all.is_undefined_or_null() {
        let list = cx.create_array_from_list(&[callback])?;
        return put(cx, h, this, It::KEndCallbacks, list);
    }
    send(cx, h, all, Nm::Push, &[callback])?;
    Ok(())
}

/// `onFinish.bind(undefined, msg)`: the socket took the last part, or gave it up.
fn on_finish<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, state) = bound(cx, &args)?;
    let this = state.item(cx, 1u64);
    let err = args.get(0);
    let socket = at(cx, h, this, It::KSocket)?;
    let own = at(cx, h, this, It::KErrored)?;
    let of_socket = at_if(cx, h, socket, Nm::Errored)?;
    let had_error = at_if(cx, h, socket, Nm::HadError_)?;
    if [err, own, of_socket, had_error]
        .iter()
        .any(|v| cx.to_boolean(*v))
    {
        let first = [err, own, of_socket]
            .into_iter()
            .find(|v| !v.is_undefined_or_null());
        let e = match first {
            Some(e) => e,
            None => host::error_of(cx, Code::StreamDestroyed, &["end"])?,
        };
        put(cx, h, this, It::KFlushError, e)?;
        run_end_callbacks(cx, h, this, e)?;
        return Ok(Local::undefined());
    }
    put(cx, h, this, It::KWritableFinished, Local::boolean(true))?;
    run_end_callbacks(cx, h, this, Local::null())?;
    emit(cx, h, this, "finish", &[])?;
    Ok(Local::undefined())
}

/// `maybePrepareFinalChunk(..)`: the chunk is the whole rest of a body with a length.
fn is_final<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    chunk: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<bool> {
    if !chunk.is_string() && !is_uint8(cx, chunk)?
        || is_on(cx, h, this, Nm::Destroyed)?
        || is_on(cx, h, this, Nm::StrictContentLength)?
    {
        return Ok(false);
    }
    if !is_on(cx, h, this, Nm::Header_)? {
        let n = bytes_of(cx, chunk, encoding)?;
        put(cx, h, this, Nm::ContentLength_, Local::number(n))?;
        send(cx, h, this, Nm::ImplicitHeader_, &[])?;
    }
    Ok(is_on(cx, h, this, Nm::Header_)?
        && is_on(cx, h, this, Nm::HasBody_)?
        && !is_on(cx, h, this, Nm::ChunkedEncoding)?)
}

fn end_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (mut chunk, mut encoding, mut callback) = (args.get(0), args.get(1), args.get(2));
    let null = Local::null();
    if chunk.is_callable() {
        (callback, chunk, encoding) = (chunk, null, null);
    } else if encoding.is_callable() {
        (callback, encoding) = (encoding, null);
    }
    let done = |cx: &mut Cx<'s>| closure(cx, h, on_finish, ("bound onFinish", 1), &[this]);
    let mut on_done = null;
    let has_chunk = cx.to_boolean(chunk);
    let mut goes_alone = false;
    if has_chunk {
        if is_on(cx, h, this, Nm::Finished)? {
            let e = host::error_of(cx, Code::StreamWriteAfterEnd, &[])?;
            if !callback.is_callable() {
                callback = h.item(cx, It::Nop);
            }
            on_error(cx, h, this, e, callback)?;
            return Ok(this);
        }
        goes_alone = is_lone_text(cx, h, this, chunk, encoding)?;
        if !goes_alone {
            cork_socket(cx, h, this)?;
        }
        let is_final = match is_final(cx, h, this, chunk, encoding) {
            Err(t) if goes_alone => {
                // (The socket stays held back after a head that failed.)
                let e = cx.catch_exception(t)?;
                cork_socket(cx, h, this)?;
                return Err(cx.throw(e));
            }
            done => done?,
        };
        if goes_alone && !is_final {
            goes_alone = false;
            cork_socket(cx, h, this)?;
        }
        if is_final {
            // One write and nothing behind it: 'finish' comes with that write.
            if callback.is_callable() {
                add_end_callback(cx, h, this, callback)?;
                callback = Local::undefined();
            }
            on_done = done(cx);
        }
        write_part(cx, h, this, [chunk, encoding, on_done], true)?;
    } else if is_on(cx, h, this, Nm::Finished)? {
        if callback.is_callable() {
            add_end_callback(cx, h, this, callback)?;
        }
        return Ok(this);
    } else if !is_on(cx, h, this, Nm::Header_)? {
        cork_socket(cx, h, this)?;
        put(cx, h, this, Nm::ContentLength_, Local::int32(0))?;
        send(cx, h, this, Nm::ImplicitHeader_, &[])?;
    }
    if callback.is_callable() {
        add_end_callback(cx, h, this, callback)?;
    }
    if has_strict_length(cx, h, this)? {
        let wrote = number_at(cx, h, this, It::KBytesWritten)?;
        let head = at(cx, h, this, Nm::ContentLength_)?;
        if head.as_number() != Some(wrote) {
            return Err(length_mismatch(cx, wrote, head));
        }
    }
    let chunks = at(cx, h, this, It::KChunkedBuffer)?;
    if length_of(cx, chunks)? != 0.0 {
        let socket = at(cx, h, this, It::KSocket)?;
        if !socket.is_undefined_or_null() {
            send(cx, h, socket, Nm::Cork, &[])?;
        }
        put(cx, h, this, It::KCorked, Local::int32(1))?;
        send(cx, h, this, Nm::Uncork, &[])?;
    }
    if on_done.is_null() {
        on_done = done(cx);
        end_without_chunk(cx, h, this, has_chunk, on_done)?;
    }
    if !goes_alone {
        let socket = at(cx, h, this, It::KSocket)?;
        if cx.to_boolean(socket) {
            let state = at(cx, h, socket, Nm::WritableState_)?;
            put(cx, h, state, Nm::Corked, Local::int32(1))?;
            send(cx, h, socket, Nm::Uncork, &[])?;
        }
        put(cx, h, this, It::KCorked, Local::int32(1))?;
        send(cx, h, this, Nm::Uncork, &[])?;
    }
    put(cx, h, this, Nm::Finished, Local::boolean(true))?;

    let queue = at(cx, h, this, Nm::OutputData)?;
    if length_of(cx, queue)? == 0.0 {
        let socket = at(cx, h, this, It::KSocket)?;
        if cx.to_boolean(socket) && at(cx, h, socket, Nm::HttpMessage_)?.is_same_bits(&this) {
            send(cx, h, this, Nm::Finish_, &[])?;
        }
    }
    Ok(this)
}

/// True if `chunk`, the first and last one, can go to the socket with the head as one text: then `end()` has nothing to
/// hold back, and no `cork()` and `uncork()` around that write. Each function of the way is ours, so a program has no
/// place to look from. (With a chunked body it is more than one write, and the head can fail: the caller holds the socket
/// back then.)
fn is_lone_text<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    chunk: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<bool> {
    let is_plain = match encoding.as_string() {
        Some(e) => common::with_text(cx, e, |t| matches!(t, JsStr::Latin1(b"utf8" | b"latin1")))?,
        None => !cx.to_boolean(encoding),
    };
    let socket = at(cx, h, this, It::KSocket)?;
    if !chunk.is_string() || !is_plain || !socket.is_object() {
        return Ok(false);
    }
    let [a, b, c] = [Nm::Send_, Nm::WriteRaw_, Nm::Uncork].map(|name| at(cx, h, this, name));
    let is_ours =
        cx.runs_host(a?, send_) && cx.runs_host(b?, write_raw) && cx.runs_host(c?, uncork);
    let [a, b, c] = [Nm::Write, Nm::Cork, Nm::Uncork].map(|name| at(cx, h, socket, name));
    if !is_ours
        || !stream::are_write_methods(cx, [a?, b?, c?])
        || !is_on(cx, h, this, Nm::Header_)? && !server::makes_plain_head(cx, h, this)?
    {
        return Ok(false);
    }
    let state = at(cx, h, socket, Nm::WritableState_)?;
    let queue = at(cx, h, this, Nm::OutputData)?;
    Ok(at_if(cx, h, state, Nm::Corked)?.as_int32() == Some(0)
        && at(cx, h, this, It::KCorked)?.as_int32() == Some(0)
        && length_of(cx, queue)? == 0.0)
}

/// The last part of `end()` if the last chunk did not carry `on_done`.
fn end_without_chunk<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    has_chunk: bool,
    on_done: Local<'s>,
) -> JsResult<()> {
    let latin1 = cx.key("latin1").value();
    if is_on(cx, h, this, Nm::HasBody_)? && is_on(cx, h, this, Nm::ChunkedEncoding)? {
        let trailer = at(cx, h, this, Nm::Trailer_)?;
        let parts = [
            cx.new_string("0\r\n")?,
            as_text(cx, trailer)?,
            cx.new_string("\r\n")?,
        ];
        let text = cx.concat_all(&parts)?;
        send_data(cx, h, this, [text.into(), latin1, on_done])?;
    } else if !is_on(cx, h, this, Nm::HeaderSent_)?
        || number_at(cx, h, this, Nm::WritableLength)? != 0.0
        || has_chunk
    {
        let empty = h.key(cx, Nm::Empty)?.value();
        send_data(cx, h, this, [empty, latin1, on_done])?;
    } else {
        tick(cx, h, &[on_done])?;
    }
    Ok(())
}

pub(super) fn finish_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if !is_on(cx, h, this, It::KSocket)? {
        return Err(assertion(cx));
    }
    emit(cx, h, this, "prefinish", &[])?;
    Ok(Local::undefined())
}

fn pipe_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let e = host::error_of(cx, Code::StreamCannotPipe, &[])?;
    emit(cx, h, this, "error", &[e])?;
    Ok(Local::undefined())
}

/// `[EE.captureRejectionSymbol](err, event)`.
fn rejected_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    send(cx, h, this, Nm::Destroy, &[args.get(0)])?;
    Ok(Local::undefined())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_length_of_a_hex_number() {
        for n in [1u64, 9, 15, 16, 255, 256, 65535, 65536, 1 << 40] {
            assert_eq!(hex_len(n as f64), format!("{n:x}").len() as f64, "{n}");
        }
    }

    #[test]
    fn a_head_text_goes_to_units_once() {
        let mut t = HeadText::Bytes(Vec::new());
        t.push("a: ");
        t.push_text(JsStr::Latin1(&[0xe9]));
        assert!(matches!(&t, HeadText::Bytes(b) if b == b"a: \xe9"));
        t.push_text(JsStr::Utf16(&[0x20ac]));
        t.push("b");
        assert!(matches!(&t, HeadText::Units(u) if *u == [97, 58, 32, 0xe9, 0x20ac, 98]));
    }
}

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

//! `http.ServerResponse`: the answer to one request.
//!
//! ```text
//!  end('text') ─► _implicitHeader ─► writeHead(statusCode) ─► outgoing::store_head: the head as text
//!              └► the head and the body as one text ─► socket.write
//!  writeContinue, writeProcessing, writeEarlyHints ─► writeInformation ─► _writeRaw: a head of its own
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, HostTable, JsArray, JsResult, JsStr, JsString, Local, PropAttrs};

use super::super::super::errors::{self, Code, Text, validate};
use super::super::common::{has_word, is_bad_value, with_text};
use super::super::incoming::nth;
use super::super::{
    H, It, Nm, at, emit, function, is_on, make_class, methods, outgoing, perf_answer, perf_part,
    put, read, send, tick,
};
use super::on_listener;
use crate::node::diagnostics_channel as channels;
use crate::node::perf_hooks::{self, Type};

methods! {
    finish => finish_steps;
    assign_socket => assign_socket_steps;
    detach_socket => detach_socket_steps;
    write_information => write_information_steps;
    write_continue => write_continue_steps;
    write_processing => write_processing_steps;
    write_early_hints => write_early_hints_steps;
    implicit_header => implicit_header_steps;
    write_head => write_head_steps;
}

fn table(t: &mut HostTable) {
    t.file("node:_http_server");
    t.function_class("ServerResponse", 2, construct);
    let all = PropAttrs::ALL;
    let mut old = |name: &'static str, length: u32, f: HostFn| {
        t.method(name, length, f).attrs(all).constructs();
    };
    old("_finish", 0, finish);
    t.number("statusCode", 200.0).attrs(all);
    t.item("statusMessage", It::None as u32).attrs(all);
    let mut old = |name: &'static str, length: u32, f: HostFn| {
        t.method(name, length, f).attrs(all).constructs();
    };
    old("assignSocket", 1, assign_socket);
    old("detachSocket", 1, detach_socket);
    old("writeInformation", 3, write_information);
    old("writeContinue", 1, write_continue);
    old("writeProcessing", 1, write_processing);
    old("writeEarlyHints", 2, write_early_hints);
    old("_implicitHeader", 0, implicit_header);
    old("writeHead", 3, write_head);
    t.same("writeHeader", "writeHead").attrs(all);
}

pub(super) fn make<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    let at = (It::ServerResponse, None);
    make_class(cx, h, table, Some(It::Outgoing), at)?;
    Ok(())
}

/// `STATUS_CODES[code] || 'unknown'`: a program can add a code to `http.STATUS_CODES`.
pub(super) fn status_text<'s>(cx: &mut Cx<'s>, h: H<'s>, code: i32) -> JsResult<Local<'s>> {
    let codes = h.object(cx, It::StatusCodes)?;
    let text = cx.get_index(codes, u64::from(code.unsigned_abs()))?;
    Ok(match cx.to_boolean(text) {
        true => text,
        false => cx.key("unknown").value(),
    })
}

/// `new ServerResponse(req, options)`, or `ServerResponse.call(this, req, options)` of a child class.
pub(super) fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let this = super::super::this_of(cx, this, nt)?;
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
    req: Local<'s>,
    options: Local<'s>,
) -> JsResult<()> {
    outgoing::init(cx, h, this, options)?;
    let (no, yes) = (Local::boolean(false), Local::boolean(true));
    let method = at(cx, h, req, Nm::Method)?;
    if let Some(method) = method.as_string()
        && with_text(cx, method, |t| matches!(t, JsStr::Latin1(b"HEAD")))?
    {
        put(cx, h, this, Nm::HasBody_, no)?;
    }
    put(cx, h, this, Nm::Req, req)?;
    put(cx, h, this, Nm::SendDate, yes)?;
    put(cx, h, this, Nm::Sent100_, no)?;
    put(cx, h, this, Nm::ExpectContinue_, no)?;
    let is_old = |v: Local<'s>| v.as_number().is_some_and(|n| n < 1.0);
    if is_old(at(cx, h, req, Nm::VersionMajor)?) || is_old(at(cx, h, req, Nm::VersionMinor)?) {
        let headers = at(cx, h, req, Nm::Headers)?;
        let te = at(cx, h, headers, Nm::Te)?;
        let takes_chunks = has_word(cx, te, b"chunked")?;
        put(
            cx,
            h,
            this,
            Nm::ChunkedByDefault,
            Local::boolean(takes_chunks),
        )?;
        put(cx, h, this, Nm::ShouldKeepAlive, no)?;
    }
    perf_hooks::start(cx, this, ("HttpRequest", Type::Http), |cx| {
        let url = at(cx, h, req, Nm::Url)?;
        let headers = at(cx, h, req, Nm::Headers)?;
        perf_part(
            cx,
            "req",
            [("method", method), ("url", url), ("headers", headers)],
        )
    })?;
    if super::is_heard(cx)? {
        channels::tell(cx, "http.server.response.created", |cx| {
            super::message_of(cx, &[("request", req), ("response", this)])
        })?;
    }
    Ok(())
}

fn finish_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    perf_hooks::stop(cx, this, Type::Http, |cx, o| {
        let status = at(cx, h, this, Nm::StatusCode)?;
        let message = at(cx, h, this, Nm::StatusMessage)?;
        let f = read(cx, this, "getHeaders")?;
        let headers = cx.call(f, this, &[])?;
        perf_answer(cx, o, [status, message, headers])
    })?;
    let proto = h.item(cx, It::OutgoingProto);
    let f = at(cx, h, proto, Nm::Finish_)?;
    cx.call(f, this, &[])?;
    Ok(Local::undefined())
}

// ---- the socket ---------------------------------------------------------------------------------------------

/// The listener of 'close' of a socket with an answer: `onServerResponseClose`.
fn on_socket_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    // (a listener before this one can have taken the answer off the socket)
    let res = at(cx, h, this, Nm::HttpMessage_)?;
    if cx.to_boolean(res) {
        emit_close(cx, h, res)?;
    }
    Ok(Local::undefined())
}

/// `emitCloseNT(res)`.
pub(super) fn emit_close<'s>(cx: &mut Cx<'s>, h: H<'s>, res: Local<'s>) -> JsResult<()> {
    if !is_on(cx, h, res, Nm::Closed_)? {
        let yes = Local::boolean(true);
        put(cx, h, res, Nm::Destroyed, yes)?;
        put(cx, h, res, Nm::Closed_, yes)?;
        emit(cx, h, res, "close", &[])?;
    }
    Ok(())
}

fn emit_close_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    emit_close(cx, h, args.get(0))?;
    Ok(Local::undefined())
}

/// `process.nextTick(emitCloseNT, res)`.
pub(super) fn close_later<'s>(cx: &mut Cx<'s>, h: H<'s>, res: Local<'s>) -> JsResult<()> {
    let f = function(cx, h, It::EmitCloseNt, ("emitCloseNT", 1), emit_close_nt)?;
    tick(cx, h, &[f, res])
}

fn on_close<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<Local<'s>> {
    let name = ("onServerResponseClose", 0);
    function(cx, h, It::OnResponseClose, name, on_socket_close)
}

fn assign_socket_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let socket = args.get(0);
    if is_on(cx, h, socket, Nm::HttpMessage_)? {
        return Err(errors::throw_with(cx, Code::HttpSocketAssigned, &[]));
    }
    put(cx, h, socket, Nm::HttpMessage_, this)?;
    let f = on_close(cx, h)?;
    on_listener(cx, h, socket, "close", f)?;
    put(cx, h, this, Nm::Socket, socket)?;
    emit(cx, h, this, "socket", &[socket])?;
    send(cx, h, this, Nm::Flush_, &[])?;
    Ok(Local::undefined())
}

fn detach_socket_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let socket = args.get(0);
    if !at(cx, h, socket, Nm::HttpMessage_)?.is_same_bits(&this) {
        return Err(outgoing::assertion(cx));
    }
    let f = on_close(cx, h)?;
    let event = cx.key("close").value();
    send(cx, h, socket, Nm::RemoveListener, &[event, f])?;
    put(cx, h, socket, Nm::HttpMessage_, Local::null())?;
    put(cx, h, this, Nm::Socket, Local::null())?;
    Ok(Local::undefined())
}

// ---- 1xx ----------------------------------------------------------------------------------------------------

fn check_no_head<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>) -> JsResult<()> {
    if is_on(cx, h, this, Nm::Header_)? {
        return Err(errors::throw_with(cx, Code::HttpHeadersSent, &["write"]));
    }
    Ok(())
}

fn bad_status<'s>(cx: &mut Cx<'s>, status: Local<'s>) -> ep9_vm::Throw {
    let mut out = Text::new();
    out.push("Invalid status code: ");
    match outgoing::shown(cx, &mut out, status) {
        Ok(()) => errors::throw(cx, Code::HttpInvalidStatus, out),
        Err(t) => t,
    }
}

fn write_information_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    inform(cx, h, this, [args.get(0), args.get(1), args.get(2)])
}

/// `writeInformation(statusCode, headers, cb)`: a head of its own in front of the answer.
fn inform<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    [status, headers, cb]: [Local<'s>; 3],
) -> JsResult<Local<'s>> {
    check_no_head(cx, h, this)?;
    let code = validate::integer(cx, status, "statusCode".into(), (100.0, 199.0))? as i32;
    if code == 101 {
        return Err(bad_status(cx, status));
    }
    let text = status_text(cx, h, code)?;
    let text = text_of(cx, text)?;
    let mut head = outgoing::HeadText::new();
    head.push(&format!("HTTP/1.1 {code} "));
    head.push_js(cx, text)?;
    head.push("\r\n");
    let is_loose = outgoing::is_loose(cx, h, this)?;
    if !headers.is_undefined_or_null() {
        let mut line = |cx: &mut Cx<'s>, name: Local<'s>, value: Local<'s>| {
            outgoing::check_name(cx, name, "Header name")?;
            outgoing::check_value(cx, name, value, is_loose)?;
            for (v, behind) in [(name, ": "), (value, "\r\n")] {
                let v = text_of(cx, v)?;
                head.push_js(cx, v)?;
                head.push(behind);
            }
            Ok(())
        };
        if cx.is_array(headers) {
            let count = |cx: &mut Cx<'s>| cx.array_length(headers).unwrap_or(0);
            let first = nth(cx, headers, 0)?;
            if cx.is_array(first) {
                let mut i = 0;
                while i < count(cx) {
                    let entry = nth(cx, headers, i)?;
                    let (name, value) = (nth(cx, entry, 0)?, nth(cx, entry, 1)?);
                    line(cx, name, value)?;
                    i += 1;
                }
            } else {
                check_pairs(cx, headers)?;
                let mut i = 0;
                while i < count(cx) {
                    let (name, value) = (nth(cx, headers, i)?, nth(cx, headers, i + 1)?);
                    line(cx, name, value)?;
                    i += 2;
                }
            }
        } else {
            validate::object(cx, headers, "headers".into(), 0)?;
            each_own(cx, headers, |cx, key, value| line(cx, key, value))?;
        }
    }
    head.push("\r\n");
    let head = head.finish(cx)?;
    let ascii = cx.key("ascii").value();
    send(cx, h, this, Nm::WriteRaw_, &[head, ascii, cb])
}

/// `` `${v}` ``.
fn text_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    match v.as_string() {
        Some(s) => Ok(s),
        None => cx.to_string(v),
    }
}

/// `f(key, o[key])` for each key that `Object.keys(o)` gives.
fn each_own<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s>,
    mut f: impl FnMut(&mut Cx<'s>, Local<'s>, Local<'s>) -> JsResult<()>,
) -> JsResult<()> {
    let Some(o) = o.as_object() else {
        return Ok(());
    };
    let keys: Local<'s, JsArray> = outgoing::keys_of(cx, o)?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        let key = cx.dense_element(keys, i).unwrap_or(Local::undefined());
        let name = cx.to_property_key(key)?;
        let v = cx.get(o, name)?;
        f(cx, key, v)?;
    }
    Ok(())
}

/// A flat list of headers has a value for each name.
fn check_pairs<'s>(cx: &mut Cx<'s>, headers: Local<'s>) -> JsResult<()> {
    if cx.array_length(headers).unwrap_or(0) % 2 != 0 {
        let (name, why) = ("headers".into(), "is invalid".into());
        return Err(errors::invalid_arg_value(cx, &name, headers, &why));
    }
    Ok(())
}

fn write_continue_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let all = [Local::int32(100), Local::null(), args.get(0)];
    send(cx, h, this, Nm::WriteInformation, &all)?;
    put(cx, h, this, Nm::Sent100_, Local::boolean(true))?;
    Ok(Local::undefined())
}

fn write_processing_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let all = [Local::int32(102), Local::null(), args.get(0)];
    send(cx, h, this, Nm::WriteInformation, &all)?;
    Ok(Local::undefined())
}

const LINK_FORM: &str =
    "must be an array or string of format \"</styles.css>; rel=preload; as=style\"";

/// `/^(?:<[^>\r\n]*>)(?:\s*;\s*[^;"\s]+(?:=(")?[^;"\s]*\1?)?)*$/.test(link)`.
fn is_link<'s>(cx: &mut Cx<'s>, link: Local<'s>) -> JsResult<bool> {
    if link.is_undefined() {
        return Ok(false);
    }
    let class = cx.intrinsic(ep9_vm::IntrinsicId::RegExp);
    let form = "^(?:<[^>\\r\\n]*>)(?:\\s*;\\s*[^;\"\\s]+(?:=(\")?[^;\"\\s]*\\1)?)*$";
    let form = super::super::text(cx, form)?;
    let form = cx.construct(class, &[form], class)?;
    let test = cx.get(form, "test")?;
    let found = cx.call(test, form, &[link])?;
    Ok(cx.to_boolean(found))
}

/// `validateLinkHeaderValue(link)`.
fn link_text<'s>(cx: &mut Cx<'s>, link: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let bad = |cx: &mut Cx<'s>, v: Local<'s>| {
        errors::invalid_arg_value(cx, &"hints".into(), v, &LINK_FORM.into())
    };
    if let Some(s) = link.as_string() {
        return match is_link(cx, link)? {
            true => Ok(s),
            false => Err(bad(cx, link)),
        };
    }
    if !cx.is_array(link) {
        return Err(bad(cx, link));
    }
    let mut all = outgoing::HeadText::new();
    let n = cx.array_length(link).unwrap_or(0);
    for i in 0..n {
        let one = nth(cx, link, i)?;
        if !is_link(cx, one)? {
            return Err(bad(cx, one));
        }
        if i > 0 {
            all.push(", ");
        }
        let one = text_of(cx, one)?;
        all.push_js(cx, one)?;
    }
    let all = all.finish(cx)?;
    cx.to_string(all)
}

fn write_early_hints_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let hints = args.get(0);
    validate::object(cx, hints, "hints".into(), 0)?;
    let link = read(cx, hints, "link")?;
    if link.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    let link = link_text(cx, link)?;
    if cx.string_len(link) == 0 {
        return Ok(Local::undefined());
    }
    if is_bad_value(cx, link.into(), false)? {
        let name = super::super::text(cx, "Link")?;
        return Err(outgoing::bad_char(cx, "header content", name));
    }
    let headers = cx.new_object_with_proto(Local::null());
    cx.put(headers, "Link", link)?;
    each_own(cx, hints, |cx, key, value| {
        let is_link = match key.as_string() {
            Some(s) => with_text(cx, s, |t| matches!(t, JsStr::Latin1(b"link")))?,
            None => false,
        };
        if !is_link {
            let key = cx.to_property_key(key)?;
            cx.put(headers, key, value)?;
        }
        Ok(())
    })?;
    let all = [Local::int32(103), headers.into(), args.get(1)];
    send(cx, h, this, Nm::WriteInformation, &all)?;
    Ok(Local::undefined())
}

// ---- the head -----------------------------------------------------------------------------------------------

/// True if the head that `end()` of `this` makes by itself comes from our functions alone.
pub(in super::super) fn makes_plain_head<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
) -> JsResult<bool> {
    let f = at(cx, h, this, Nm::ImplicitHeader_)?;
    if !cx.runs_host(f, implicit_header) {
        return Ok(false);
    }
    let f = at(cx, h, this, Nm::WriteHead)?;
    Ok(cx.runs_host(f, write_head))
}

fn implicit_header_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let status = at(cx, h, this, Nm::StatusCode)?;
    let f = at(cx, h, this, Nm::WriteHead)?;
    if cx.runs_host(f, write_head) {
        let none = Local::undefined();
        head_now(cx, h, this, [status, none, none])?;
    } else {
        super::super::send_to(cx, f, this, Nm::WriteHead, &[status])?;
    }
    Ok(Local::undefined())
}

fn write_head_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    head_now(cx, h, this, [args.get(0), args.get(1), args.get(2)])?;
    Ok(this)
}

/// `writeHead(statusCode[, reason][, headers])`.
fn head_now<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    [status, reason, mut given]: [Local<'s>; 3],
) -> JsResult<()> {
    check_no_head(cx, h, this)?;
    let code = cx.to_int32(status)?;
    if !(100..=999).contains(&code) {
        return Err(bad_status(cx, status));
    }
    if reason.is_string() {
        put(cx, h, this, Nm::StatusMessage, reason)?;
    } else {
        if !is_on(cx, h, this, Nm::StatusMessage)? {
            let text = status_text(cx, h, code)?;
            put(cx, h, this, Nm::StatusMessage, text)?;
        }
        if given.is_undefined_or_null() {
            given = reason;
        }
    }
    put(cx, h, this, Nm::StatusCode, Local::int32(code))?;

    let mut headers = given;
    if is_on(cx, h, this, It::KOutHeaders)? {
        merge(cx, h, this, given)?;
        headers = at(cx, h, this, It::KOutHeaders)?;
    }
    let message = at(cx, h, this, Nm::StatusMessage)?;
    if is_bad_value(cx, message, false)? {
        return Err(outgoing::bad_char(cx, "statusMessage", Local::undefined()));
    }
    if code == 204 || code == 304 || code < 200 {
        put(cx, h, this, Nm::HasBody_, Local::boolean(false))?;
    }
    // The client waits for `100 Continue` and gets the end: it may still send its body.
    if is_on(cx, h, this, Nm::ExpectContinue_)? && !is_on(cx, h, this, Nm::Sent100_)? {
        put(cx, h, this, Nm::ShouldKeepAlive, Local::boolean(false))?;
    }
    outgoing::store_status_head(cx, h, this, (code, message), headers)
}

/// The headers of `writeHead` go over those of `setHeader`.
fn merge<'s>(cx: &mut Cx<'s>, h: H<'s>, this: Local<'s>, given: Local<'s>) -> JsResult<()> {
    if cx.is_array(given) {
        check_pairs(cx, given)?;
        for adds in [false, true] {
            let mut i = 0;
            while i < cx.array_length(given).unwrap_or(0) {
                let name = nth(cx, given, i)?;
                if !adds {
                    send(cx, h, this, Nm::RemoveHeader, &[name])?;
                } else if cx.to_boolean(name) {
                    let value = nth(cx, given, i + 1)?;
                    send(cx, h, this, Nm::AppendHeader, &[name, value])?;
                }
                i += 2;
            }
        }
        return Ok(());
    }
    if !cx.to_boolean(given) {
        return Ok(());
    }
    each_own(cx, given, |cx, key, value| {
        if cx.to_boolean(key) {
            send(cx, h, this, Nm::SetHeader, &[key, value])?;
        }
        Ok(())
    })
}

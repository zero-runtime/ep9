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
// Ported for ep9 from Node.js lib/internal/js_stream_socket.js (v24.22.1).

//! A stream of the program below a TLS connection: `tls.connect({ socket: duplex })`, `new TLSSocket(duplex)`, and
//! TLS inside of TLS.
//!
//! ```text
//!  duplex 'data' ─► sock_feed ─► TlsEngine ─► SockEvent::Read ─► tlsSocket 'data'
//!  tlsSocket.write ─► TlsEngine ─► SockEvent::Wire(records) ─► duplex.write(records, cb) ─► sock_moved
//!  tlsSocket.end ─► close_notify ─► SockEvent::Shut ─► duplex.end(cb) ─► stream_ended
//! ```
//!
//! Between the two stands a `net.Socket` with a handle that has no descriptor, as node's `JSStreamSocket`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, JsObject, JsResult, Local};

use super::super::errors::{Code, host};
use super::super::net::{self, call_m, emit, is_true, read, write};
use super::{Rec, bound, buffer, bytes_of, closure, define, listen, loaded, net_of, rt};

/// `new JSStreamSocket(stream)`.
pub(super) fn socket_of<'s>(cx: &mut Cx<'s>, t: Rec<'s>, stream: Local<'s>) -> JsResult<Local<'s>> {
    let n = net_of(cx, t)?;
    let handle = net::of_stream(cx, n)?;
    call_m(cx, stream, "pause", &[])?;
    let options = cx.new_object();
    define(cx, options, "handle", handle)?;
    define(cx, options, "manualStart", Local::boolean(true))?;
    let class = n.item(cx, net::It::Socket);
    let socket: Local<'s> = cx.construct(class, &[options.into()], class)?.into();
    write(cx, socket, "stream", stream)?;
    for name in ["readable", "writable"] {
        let v = read(cx, stream, name)?;
        write(cx, socket, name, v)?;
    }
    let state = [socket, handle, stream];
    let f = closure(cx, t, on_error, &state);
    listen(cx, stream, "on", "error", f)?;
    let f = closure(cx, t, on_data, &state);
    listen(cx, stream, "on", "data", f)?;
    let f = closure(cx, t, on_end, &state);
    listen(cx, stream, "once", "end", f)?;
    let f = closure(cx, t, on_close, &state);
    listen(cx, stream, "once", "close", f)?;
    // (from the next tick on: what it has read already comes as 'data' too)
    call_m(cx, stream, "resume", &[])?;
    Ok(socket)
}

fn on_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = bound(cx, &args)?;
    let socket = state.item(cx, 1u64);
    emit(cx, socket, "error", &[args.get(0)])
}

/// Bytes of the peer.
fn on_data<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (t, state) = bound(cx, &args)?;
    let (socket, handle, stream) = (
        state.item(cx, 1u64),
        state.item(cx, 2u64),
        state.item(cx, 3u64),
    );
    let chunk = args.get(0);
    let bytes = match chunk.is_string() || is_true(cx, stream, "readableObjectMode")? {
        true => None,
        false => bytes_of(cx, chunk)?,
    };
    let Some(bytes) = bytes else {
        call_m(cx, stream, "pause", &[])?;
        listen(cx, stream, "removeListener", "data", args.callee().into())?;
        let e = host::error_of(cx, Code::StreamWrap, &[])?;
        return emit(cx, socket, "error", &[e]);
    };
    let n = net_of(cx, t)?;
    if let Some(id) = net::id_of(cx, n, handle)? {
        rt(cx)?.lp.socks(|net| net.sock_feed(id, &bytes));
    }
    Ok(Local::undefined())
}

fn on_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (t, state) = bound(cx, &args)?;
    let handle = state.item(cx, 2u64);
    let n = net_of(cx, t)?;
    if let Some(id) = net::id_of(cx, n, handle)? {
        rt(cx)?.lp.socks(|net| net.sock_feed_end(id, Ok(())));
    }
    Ok(Local::undefined())
}

fn on_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = bound(cx, &args)?;
    let socket = state.item(cx, 1u64);
    call_m(cx, socket, "destroy", &[])
}

/// The stream below the handle of a connection.
fn stream_of<'s>(cx: &mut Cx<'s>, handle: Local<'s>) -> JsResult<Option<Local<'s>>> {
    let socket = read(cx, handle, "_parentWrap")?;
    if !socket.is_object() {
        return Ok(None);
    }
    let stream = read(cx, socket, "stream")?;
    Ok(Some(stream).filter(|s| s.is_object()))
}

/// The records `bytes` of the connection `handle`, whose socket is `id`, go to its stream.
pub(crate) fn move_records<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    (handle, id): (Local<'s>, u32),
    bytes: &[u8],
) -> JsResult<()> {
    let (Some(t), Some(stream)) = (loaded(cx, k)?, stream_of(cx, handle)?) else {
        return Ok(());
    };
    let records = buffer(cx, t, bytes)?;
    let done = closure(cx, t, on_written, &[Local::number(f64::from(id)), handle]);
    call_m(cx, stream, "write", &[records, done])?;
    Ok(())
}

/// The stream has the records. The write on the connection ends one turn later, as in node: what the stream gave on is
/// at its other end then.
fn on_written<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (t, state) = bound(cx, &args)?;
    let own = [state.item(cx, 1u64), state.item(cx, 2u64)];
    let moved = closure(cx, t, on_moved, &own);
    let n = net_of(cx, t)?;
    net::timer_call(cx, n, super::super::timers::set_immediate, &[moved])?;
    Ok(Local::undefined())
}

fn on_moved<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (t, state) = bound(cx, &args)?;
    let handle = state.item(cx, 2u64);
    let n = net_of(cx, t)?;
    // (an error comes as an event of the stream too)
    if let Some(id) = net::id_of(cx, n, handle)? {
        rt(cx)?.lp.socks(|net| net.sock_moved(id));
    }
    Ok(Local::undefined())
}

/// The write side of the connection is over: so is that of the stream.
pub(crate) fn end_stream<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
) -> JsResult<()> {
    let (Some(t), Some(stream)) = (loaded(cx, k)?, stream_of(cx, handle)?) else {
        return Ok(());
    };
    let done = closure(cx, t, on_ended, &[handle]);
    call_m(cx, stream, "end", &[done])?;
    Ok(())
}

fn on_ended<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (t, state) = bound(cx, &args)?;
    let handle = state.item(cx, 1u64);
    let n = net_of(cx, t)?;
    net::stream_ended(cx, n, handle, 0)?;
    Ok(Local::undefined())
}

/// The reads of the connection `handle` start or stop: so does its stream.
pub(crate) fn flow<'s>(cx: &mut Cx<'s>, handle: Local<'s>, on: bool) -> JsResult<()> {
    if let Some(stream) = stream_of(cx, handle)? {
        call_m(cx, stream, if on { "resume" } else { "pause" }, &[])?;
    }
    Ok(())
}

/// The handle of `socket` closes: so does its stream.
pub(crate) fn destroy_stream<'s>(cx: &mut Cx<'s>, socket: Local<'s>) -> JsResult<()> {
    if !socket.is_object() {
        return Ok(());
    }
    let stream = read(cx, socket, "stream")?;
    if stream.is_object() {
        call_m(cx, stream, "destroy", &[])?;
    }
    Ok(())
}

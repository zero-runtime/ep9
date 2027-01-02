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
// Ported for ep9 from Node.js lib/dgram.js (v24.22.1).

//! `socket.send` of `node:dgram`.
//!
//! ```text
//!  send(..) ─► the arguments ─► not bound yet: state.queue ─► `send` again at 'listening'
//!                 │
//!                 ▼
//!  the lookup of the address     a literal one: the next tick ([`send_nt`])
//!                 │
//!                 ▼
//!  do_send ─► the system ─► out: callback(null, size) in the next tick
//!                       └─► no room: a request waits at the handle, callback(..) when it is out
//! ```
//!
//! `do_send` goes straight to the socket table while `handle.send` is ours. Else it gets a request and a list of
//! buffers, as in node.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, JsArray, JsResult, Local};

use super::super::buffer::{self, ViewBytes};
use super::super::errors::{self, Code, host, validate};
use super::super::net::{
    call_m, errno, is_blocked, parse_ip, port_above_0, read, version_of, with_port, write,
};
use super::super::process::is_view;
use super::handle::{id_of, own_send, send_bytes, wait_send};
use super::socket::{enqueue, health_check, literal_of};
use super::{
    BOUND, CONNECTED, D, Data, It, St, UNBOUND, bound, closure, emit_later, field, function, is,
    keep_of, state_of, tick,
};

/// What a call sends: a string, a view, or a list of them (`Array`). `part`: only these bytes of the view.
#[derive(Clone, Copy)]
struct Payload<'s> {
    value: Local<'s>,
    part: Option<(u32, u32)>,
}

impl<'s> Payload<'s> {
    fn whole(value: Local<'s>) -> Payload<'s> {
        Payload { value, part: None }
    }

    /// As two values for the arguments of a tick: undefined for all bytes.
    fn part_values(self) -> [Local<'s>; 2] {
        match self.part {
            Some((from, len)) => [from, len].map(|n| Local::number(f64::from(n))),
            None => [Local::undefined(); 2],
        }
    }

    fn of_values(value: Local<'s>, from: Local<'s>, len: Local<'s>) -> Payload<'s> {
        let part = match (from.as_number(), len.as_number()) {
            (Some(from), Some(len)) => Some((from as u32, len as u32)),
            _ => None,
        };
        Payload { value, part }
    }

    /// Adds the bytes that it has now to `out`.
    fn read(self, cx: &mut Cx<'s>, out: &mut Vec<u8>) -> JsResult<()> {
        let Some(list) = self.value.as_array() else {
            return self.read_one(cx, self.value, out);
        };
        for i in 0..cx.array_length(list).unwrap_or(0) {
            let one = cx.dense_element(list, i).unwrap_or(Local::undefined());
            self.read_one(cx, one, out)?;
        }
        Ok(())
    }

    fn read_one(self, cx: &mut Cx<'s>, one: Local<'s>, out: &mut Vec<u8>) -> JsResult<()> {
        if let Some(text) = one.as_string() {
            out.append(&mut buffer::utf8_bytes(cx, text)?);
            return Ok(());
        }
        let view = ViewBytes::of(cx, one)?;
        match self.part {
            Some((from, len)) => {
                let from = u64::from(from);
                view.part(from, from + u64::from(len)).read_into(cx, out)
            }
            None => view.read_into(cx, out),
        }
    }

    /// The list of buffers that node has here.
    fn list(self, cx: &mut Cx<'s>, d: D<'s>) -> JsResult<Local<'s, JsArray>> {
        if let Some(list) = self.value.as_array() {
            return Ok(list);
        }
        let k = keep_of(cx, d)?;
        let one = if let Some(text) = self.value.as_string() {
            let bytes = buffer::utf8_bytes(cx, text)?;
            buffer::new_buffer(cx, k, &bytes)?
        } else if let Some((from, len)) = self.part {
            let from = u64::from(from);
            let part = ViewBytes::of(cx, self.value)?.part(from, from + u64::from(len));
            buffer::view_of(cx, k, part)?
        } else {
            self.value
        };
        cx.create_array_from_list(&[one])
    }
}

/// `Buffer.from(text)`.
fn encoded<'s>(cx: &mut Cx<'s>, d: D<'s>, text: Local<'s>) -> JsResult<Local<'s>> {
    let k = keep_of(cx, d)?;
    let bytes = match text.as_string() {
        Some(text) => buffer::utf8_bytes(cx, text)?,
        None => Vec::new(),
    };
    buffer::new_buffer(cx, k, &bytes)
}

fn not_bytes<'s>(cx: &mut Cx<'s>, name: &str, v: Local<'s>) -> ep9_vm::Throw {
    let want = [
        "Buffer".into(),
        "TypedArray".into(),
        "DataView".into(),
        "string".into(),
    ];
    errors::invalid_arg_type(cx, &name.into(), &want, v)
}

/// `sliceBuffer(buffer, offset, length)`.
fn slice<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    value: Local<'s>,
    offset: Local<'s>,
    length: Local<'s>,
) -> JsResult<Payload<'s>> {
    let value = if value.is_string() {
        encoded(cx, d, value)?
    } else if is_view(cx, value) {
        value
    } else {
        return Err(not_bytes(cx, "buffer", value));
    };
    let offset = cx.to_uint32(offset)?;
    let length = cx.to_uint32(length)?;
    let size = match crate::web::buffer_source(cx, value)? {
        Some((_, _, size)) => size,
        None => 0,
    };
    for (end, name) in [
        (u64::from(offset), "offset"),
        (u64::from(offset) + u64::from(length), "length"),
    ] {
        if end > size {
            return Err(buffer::check::out_of_bounds(cx, Some(name)));
        }
    }
    Ok(Payload {
        value,
        part: Some((offset, length)),
    })
}

/// `fixBufferList(list)`: a new list. `None`: an item is no bytes.
fn fix_list<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    list: Local<'s>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let count = read(cx, list, "length")?;
    let count = cx.to_length(count)?;
    let to = cx.new_array();
    let Some(list) = list.as_object() else {
        return Ok(None);
    };
    for i in 0..count {
        cx.poll_interrupt()?;
        let one = cx.get_index(list, i)?;
        let one = if one.is_string() {
            encoded(cx, d, one)?
        } else if is_view(cx, one) {
            one
        } else {
            return Ok(None);
        };
        cx.create_data_property_index_or_throw(to, i, one)?;
    }
    Ok(Some(to))
}

/// `socket.send(..)`, in each of its forms.
pub(super) fn send_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    let [value, offset, length, mut port, mut address, mut callback]: [Local<'s>; 6] =
        std::array::from_fn(|i| args.get(i));
    let mut payload = Payload::whole(value);
    let connected = is(cx, d, state, St::ConnectState, CONNECTED)?;
    if !connected {
        if cx.to_boolean(address) || (cx.to_boolean(port) && !port.is_callable()) {
            payload = slice(cx, d, value, offset, length)?;
        } else {
            (callback, port, address) = (port, offset, length);
        }
    } else {
        if length.is_number() {
            payload = slice(cx, d, value, offset, length)?;
            if port.is_callable() {
                (callback, port) = (port, Local::null());
            }
        } else {
            callback = offset;
        }
        if cx.to_boolean(port) || cx.to_boolean(address) {
            return Err(errors::throw_with(cx, Code::SocketDgramIsConnected, &[]));
        }
    }
    if payload.part.is_none() && !value.is_string() && !is_view(cx, value) {
        let list = match cx.is_array_or_throw(value)? {
            true => fix_list(cx, d, value)?,
            false => return Err(not_bytes(cx, "buffer", value)),
        };
        match list {
            Some(list) => payload = Payload::whole(list.into()),
            None => return Err(not_bytes(cx, "buffer list arguments", value)),
        }
    }
    if !connected {
        port = Local::int32(port_above_0(cx, port, "Port")?.into());
    }
    if !callback.is_callable() {
        callback = Local::undefined();
    }
    if address.is_callable() {
        callback = address;
        address = Local::undefined();
    } else if !address.is_undefined_or_null() {
        validate::string(cx, address, "address".into())?;
    }
    health_check(cx, d, state)?;
    if is(cx, d, state, St::BindState, UNBOUND)? {
        super::socket::bind_any(cx, this)?;
    }
    if !is(cx, d, state, St::BindState, BOUND)? {
        let list = payload.list(cx, d)?;
        if cx.array_length(list) == Some(0) {
            let k = keep_of(cx, d)?;
            let empty = buffer::new_buffer(cx, k, &[])?;
            cx.create_data_property_index_or_throw(list, 0, empty)?;
        }
        let f = read(cx, this, "send")?;
        let again = [f, this, list.into(), port, address, callback];
        let again = closure(cx, d, send_again, "bound ", 0, &again);
        enqueue(cx, d, this, state, again)?;
        return Ok(Local::undefined());
    }
    if connected {
        let none = Local::null();
        do_send(cx, d, this, none, payload, (address, port), callback)?;
        return Ok(Local::undefined());
    }
    let [from, len] = payload.part_values();
    let handle = field(cx, d, state, St::Handle)?;
    if let Some(ip) = literal_of(cx, d, handle, address)? {
        // (`handle.lookup` would only put its callback behind the ticks)
        let f = function(cx, d, It::SendNt, send_nt, "", 0)?;
        let entry = [
            f,
            this,
            ip,
            payload.value,
            from,
            len,
            address,
            port,
            callback,
        ];
        tick(cx, d, &entry)?;
        return Ok(Local::undefined());
    }
    let all = [this, payload.value, from, len, address, port, callback];
    let then = closure(cx, d, after_lookup, "afterDns", 2, &all);
    call_m(cx, handle, "lookup", &[address, then])?;
    Ok(Local::undefined())
}

/// `this.send(list, port, address, callback)` for an entry of the queue.
fn send_again<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, s) = bound(cx, &args)?;
    let all: [Local<'s>; 4] = std::array::from_fn(|i| s.item(cx, i as u64 + 3));
    let (f, this) = (s.item(cx, 1_u64), s.item(cx, 2_u64));
    if !f.is_callable() {
        return Err(cx.throw_type_error("this.send is not a function"));
    }
    cx.call(f, this, &all)
}

/// The tick behind a literal address: (socket, ip, payload, from, length, address, port, callback).
fn send_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let payload = Payload::of_values(args.get(2), args.get(3), args.get(4));
    let to = (args.get(5), args.get(6));
    do_send(cx, d, args.get(0), args.get(1), payload, to, args.get(7))?;
    Ok(Local::undefined())
}

/// `afterDns(error, ip)`.
fn after_lookup<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, s) = bound(cx, &args)?;
    let [socket, value, from, len, address, port, callback]: [Local<'s>; 7] =
        std::array::from_fn(|i| s.item(cx, i as u64 + 1));
    let error = args.get(0);
    if cx.to_boolean(error) {
        match callback.is_callable() {
            true => tick(cx, d, &[callback, error])?,
            false => emit_later(cx, d, socket, "error", Some(error), false)?,
        }
        return Ok(Local::undefined());
    }
    let payload = Payload::of_values(value, from, len);
    do_send(
        cx,
        d,
        socket,
        args.get(1),
        payload,
        (address, port),
        callback,
    )?;
    Ok(Local::undefined())
}

/// node's `doSend` behind the error of the lookup. `ip`: null for a connected socket.
fn do_send<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    socket: Local<'s>,
    ip: Local<'s>,
    payload: Payload<'s>,
    (address, port): (Local<'s>, Local<'s>),
    callback: Local<'s>,
) -> JsResult<()> {
    let state = state_of(cx, d, socket)?;
    let handle = field(cx, d, state, St::Handle)?;
    if !cx.to_boolean(handle) {
        return Ok(());
    }
    let list = field(cx, d, state, St::SendBlockList)?;
    if !list.is_undefined_or_null() && cx.to_boolean(ip) {
        let version = version_of(cx, ip)?;
        if is_blocked(cx, list, ip, version)? {
            if callback.is_callable() {
                let e = host::blocked_error(cx, ip)?;
                tick(cx, d, &[callback, e])?;
            }
            return Ok(());
        }
    }
    let f = read(cx, handle, "send")?;
    let (Some(v6), Some(id)) = (own_send(cx, f), id_of(cx, d, handle)?) else {
        return send_by(cx, d, handle, ip, payload, (address, port), callback);
    };
    // (a connected socket takes 0 and the like for no port: then there is no address either)
    let to = match port.as_number().filter(|n| *n >= 1.0) {
        Some(number) => {
            let ip = cx.to_rust_string(ip)?;
            match parse_ip(&ip) {
                Some((ip, scope)) if ip.is_ipv6() == v6 => {
                    Some(with_port(ip, scope, number as u16))
                }
                _ => return failed(cx, d, errno("EINVAL"), (address, port), callback),
            }
        }
        None => None,
    };
    let mut bytes = Vec::new();
    payload.read(cx, &mut bytes)?;
    match send_bytes(cx, id, &bytes, to.as_ref())? {
        Ok(true) if callback.is_callable() => {
            let size = Local::number(bytes.len() as f64);
            tick(cx, d, &[callback, Local::null(), size])
        }
        Ok(true) => Ok(()),
        Ok(false) => {
            let req = match callback.is_callable() {
                true => {
                    let list = payload.list(cx, d)?;
                    request(cx, d, list, (address, port), callback)?
                }
                false => Local::undefined(),
            };
            wait_send(cx, d, handle, req, bytes.len())
        }
        Err(errno) => failed(cx, d, errno, (address, port), callback),
    }
}

/// The callback hears of an errno in the next tick. With no callback nobody does, as in node.
fn failed<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    errno: i32,
    (address, port): (Local<'s>, Local<'s>),
    callback: Local<'s>,
) -> JsResult<()> {
    if callback.is_callable() {
        let e = host::connect_error(cx, errno, "send", address, port, None)?;
        tick(cx, d, &[callback, e])?;
    }
    Ok(())
}

/// `new SendWrap()` with its fields.
fn request<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    list: Local<'s, JsArray>,
    (address, port): (Local<'s>, Local<'s>),
    callback: Local<'s>,
) -> JsResult<Local<'s>> {
    let class = d.item(cx, It::SendWrap);
    let req: Local<'s> = cx.construct(class, &[], class)?.into();
    for (key, v) in [("list", list.into()), ("address", address), ("port", port)] {
        write(cx, req, key, v)?;
    }
    if callback.is_callable() {
        let done = function(cx, d, It::AfterSend, after_send, "afterSend", 2)?;
        write(cx, req, "callback", callback)?;
        write(cx, req, "oncomplete", done)?;
    }
    Ok(req)
}

/// The way of node, for a handle whose `send` a program has changed.
fn send_by<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    handle: Local<'s>,
    ip: Local<'s>,
    payload: Payload<'s>,
    (address, port): (Local<'s>, Local<'s>),
    callback: Local<'s>,
) -> JsResult<()> {
    let list = payload.list(cx, d)?;
    let req = request(cx, d, list, (address, port), callback)?;
    let count = Local::number(cx.array_length(list).unwrap_or(0) as f64);
    let wants = Local::boolean(callback.is_callable());
    let r = match cx.to_boolean(port) {
        true => call_m(
            cx,
            handle,
            "send",
            &[req, list.into(), count, port, ip, wants],
        )?,
        false => call_m(cx, handle, "send", &[req, list.into(), count, wants])?,
    };
    let n = r.as_number().unwrap_or(0.0);
    if n >= 1.0 {
        if callback.is_callable() {
            tick(cx, d, &[callback, Local::null(), Local::number(n - 1.0)])?;
        }
        return Ok(());
    }
    match n < 0.0 {
        true => failed(cx, d, n as i32, (address, port), callback),
        false => Ok(()),
    }
}

/// node's `afterSend(error, sent)`.
fn after_send<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let error = match args.get(0).as_number() {
        Some(n) if n != 0.0 => {
            let (address, port) = (read(cx, this, "address")?, read(cx, this, "port")?);
            host::connect_error(cx, n as i32, "send", address, port, None)?
        }
        _ => Local::null(),
    };
    call_m(cx, this, "callback", &[error, args.get(1)])
}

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
// Ported for ep9 from Node.js lib/net.js and lib/internal/stream_base_commons.js (v24.22.1).

//! `net.Socket`: a Duplex on a handle (`lib/net.js`, `lib/internal/stream_base_commons.js`).
//!
//! ```text
//!  write(chunk) ─► Writable ─► _write ─► _writeGeneric ─► the system takes all: cb() at once
//!                                             └─► it takes a part: the rest waits; Written ─► cb(null)
//!  bytes come ─► on_bytes ─► push(Buffer) ─► 'data'      push gives false ─► readStop
//!                 `onread` of the options ─► on_readable: into the buffer of the program
//! ```
//!
//! The own properties of a socket stand in the order of node: `console.log(socket)` shows them.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_os::FdKind;
use ep9_vm::{
    Args, Cx, HostFn, HostTable, JsObject, JsResult, Local, PropAttrs, PropertyDescriptor,
};

use super::super::buffer::check::old_kind;
use super::super::buffer::{self, Enc};
use super::super::errors::{self, Code, host, validate};
use super::super::timers;
use super::handle::{self, Written};
use super::{
    It, N, blocklist, call, call_m, child_class, connect, copy_of, emit, errno, int32, is_a,
    is_true, read, read_at, rt, seconds, server, timer_call, write, write_at,
};
use crate::net::sock::{SockEvent, SockKind};

old_kind! {
    unref_timer => unref_timer_steps;
    final_ => final_steps;
    set_timeout => set_timeout_steps;
    on_timeout => on_timeout_steps;
    set_no_delay => set_no_delay_steps;
    set_keep_alive => set_keep_alive_steps;
    set_type_of_service => set_type_of_service_steps;
    get_type_of_service => get_type_of_service_steps;
    address => address_steps;
    read_under => read_under_steps;
    end => end_steps;
    reset_and_destroy => reset_and_destroy_steps;
    pause => pause_steps;
    resume => resume_steps;
    read_ => read_steps;
    destroy_soon => destroy_soon_steps;
    destroy => destroy_steps;
    reset => reset_steps;
    getpeername => getpeername_steps;
    getsockname => getsockname_steps;
    write_generic => write_generic_steps;
    writev => writev_steps;
    write_under => write_under_steps;
    ref_ => ref_steps;
    unref => unref_steps;
}

const VISIBLE: PropAttrs = PropAttrs {
    writable: false,
    enumerable: true,
    configurable: false,
};

fn table(t: &mut HostTable) {
    t.file("node:net");
    t.function_class("Socket", 1, construct);
    let mut old = |name: &'static str, shown: &'static str, length: u32, f: HostFn| {
        t.method(name, length, f)
            .named(shown)
            .attrs(PropAttrs::ALL)
            .constructs();
    };
    old("_unrefTimer", "_unrefTimer", 0, unref_timer);
    old("_final", "", 1, final_);
    old("setTimeout", "setStreamTimeout", 2, set_timeout);
    old("_onTimeout", "", 0, on_timeout);
    old("setNoDelay", "", 1, set_no_delay);
    old("setKeepAlive", "", 4, set_keep_alive);
    old("setTypeOfService", "", 1, set_type_of_service);
    old("getTypeOfService", "", 0, get_type_of_service);
    old("address", "", 0, address);
    let mut hidden = |name: &'static str, attrs, f: HostFn| {
        t.getter(name, f).named("get").attrs(attrs);
    };
    hidden("_connecting", PropAttrs::NONE, get_connecting);
    hidden("pending", PropAttrs::CONFIGURABLE, get_pending);
    hidden("readyState", PropAttrs::NONE, get_ready_state);
    hidden("bufferSize", PropAttrs::NONE, get_buffer_size);
    let mut old = |name: &'static str, length: u32, f: HostFn| {
        t.method(name, length, f)
            .named("")
            .attrs(PropAttrs::ALL)
            .constructs();
    };
    old("_read", 1, read_under);
    old("end", 3, end);
    old("resetAndDestroy", 0, reset_and_destroy);
    old("pause", 0, pause);
    old("resume", 0, resume);
    old("read", 1, read_);
    old("destroySoon", 0, destroy_soon);
    old("_destroy", 2, destroy);
    old("_reset", 0, reset);
    old("_getpeername", 0, getpeername);
    let mut shown = |name: &'static str, f: HostFn| {
        t.getter(name, f).named(name).attrs(VISIBLE);
    };
    shown("bytesRead", get_bytes_read);
    shown("remoteAddress", get_name::<REMOTE, 0>);
    shown("remoteFamily", get_name::<REMOTE, 1>);
    shown("remotePort", get_name::<REMOTE, 2>);
    let mut old = |name: &'static str, length: u32, f: HostFn| {
        t.method(name, length, f)
            .named("")
            .attrs(PropAttrs::ALL)
            .constructs();
    };
    old("_getsockname", 0, getsockname);
    let mut shown = |name: &'static str, f: HostFn| {
        t.getter(name, f).named(name).attrs(VISIBLE);
    };
    shown("localAddress", get_name::<LOCAL, 0>);
    shown("localPort", get_name::<LOCAL, 2>);
    shown("localFamily", get_name::<LOCAL, 1>);
    let mut old = |name: &'static str, length: u32, f: HostFn| {
        t.method(name, length, f)
            .named("")
            .attrs(PropAttrs::ALL)
            .constructs();
    };
    old("_writeGeneric", 4, write_generic);
    old("_writev", 2, writev);
    old("_write", 3, write_under);
    t.getter("_bytesDispatched", get_dispatched)
        .named("_bytesDispatched")
        .attrs(VISIBLE);
    t.getter("bytesWritten", get_bytes_written)
        .named("bytesWritten")
        .attrs(VISIBLE);
    let mut old = |name: &'static str, length: u32, f: HostFn| {
        t.method(name, length, f)
            .named("")
            .attrs(PropAttrs::ALL)
            .constructs();
    };
    old("connect", 0, connect::socket_connect);
    old("ref", 0, ref_);
    old("unref", 0, unref);
}

/// Makes the class `Socket`.
pub(super) fn make_class<'s>(cx: &mut Cx<'s>, n: N<'s>) -> JsResult<()> {
    let class = child_class(cx, n, table, Some(It::Duplex))?;
    let proto = read(cx, class.into(), "prototype")?;
    if let Some(proto) = proto.as_object() {
        let get = cx.new_builtin_closure(get_handle, "get", 0, n.value());
        let set = cx.new_builtin_closure(set_handle, "set", 1, n.value());
        let both = PropertyDescriptor {
            value: None,
            get: Some(get.into()),
            set: Some(set.into()),
            writable: None,
            enumerable: Some(false),
            configurable: Some(false),
        };
        cx.define_property_or_throw(proto, "_handle", both)?;
    }
    n.put(cx, It::Socket, class)?;
    n.put(cx, It::SocketProto, proto)
}

fn get_handle<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    read_at(cx, n, this, It::KHandle)
}

fn set_handle<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    write_at(cx, n, this, It::KHandle, args.get(0))?;
    Ok(Local::undefined())
}

/// `this._handle`, or `None` if there is none.
pub(super) fn handle_of<'s>(cx: &mut Cx<'s>, socket: Local<'s>) -> JsResult<Option<Local<'s>>> {
    let h = read(cx, socket, "_handle")?;
    Ok(cx.to_boolean(h).then_some(h))
}

/// Has `handle` a function `name`?
pub(super) fn method<'s>(
    cx: &mut Cx<'s>,
    handle: Local<'s>,
    name: &str,
) -> JsResult<Option<Local<'s>>> {
    let f = read(cx, handle, name)?;
    Ok(cx.to_boolean(f).then_some(f))
}

// ---- the constructor ----------------------------------------------------------------------------------------------

/// `new Socket(options)`.
fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let class = args.callee();
    let given = args.get(0);
    let this = match nt.as_object() {
        Some(nt) => {
            let proto = ep9_vm::IntrinsicId::ObjectPrototype;
            cx.ordinary_create_from_constructor(nt, proto)?.into()
        }
        None => this,
    };
    if !cx.instance_of(this, class)? {
        return Ok(cx.construct(class, &[given], class)?.into());
    }
    init(cx, n, this, given)?;
    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        this
    })
}

/// `this instanceof Socket` holds: the steps of the constructor.
fn init<'s>(cx: &mut Cx<'s>, n: N<'s>, this: Local<'s>, given: Local<'s>) -> JsResult<()> {
    let null = Local::null();
    if !given.is_undefined_or_null() {
        for name in ["objectMode", "readableObjectMode", "writableObjectMode"] {
            if is_true(cx, given, name)? {
                let v = read(cx, given, name)?;
                let name = format!("options.{name}");
                let why = "is not supported".into();
                return Err(errors::invalid_arg_value(
                    cx,
                    &name.as_str().into(),
                    v,
                    &why,
                ));
            }
        }
        clamp_delay(cx, given)?;
    }
    write(cx, this, "connecting", Local::boolean(false))?;
    write_at(cx, n, this, It::AsyncId, Local::int32(-1))?;
    write(cx, this, "_hadError", Local::boolean(false))?;
    write_at(cx, n, this, It::KHandle, null)?;
    write(cx, this, "_parent", null)?;
    write(cx, this, "_host", null)?;
    write_at(cx, n, this, It::KLastQueue, Local::int32(0))?;
    for key in [It::KTimeout, It::KBuffer, It::KBufferCb, It::KBufferGen] {
        write_at(cx, n, this, key, null)?;
    }
    write(cx, this, "_closeAfterHandlingError", Local::boolean(false))?;

    let options = if given.is_number() {
        let o = cx.new_object();
        super::define(cx, o, "fd", given)?;
        o
    } else {
        copy_of(cx, given)?
    };
    let o: Local<'s> = options.into();
    let half = is_true(cx, o, "allowHalfOpen")?;
    write(cx, o, "allowHalfOpen", Local::boolean(half))?;
    write(cx, o, "emitClose", Local::boolean(false))?;
    write(cx, o, "autoDestroy", Local::boolean(true))?;
    write(cx, o, "decodeStrings", Local::boolean(false))?;
    let duplex = n.item(cx, It::Duplex);
    cx.call(duplex, this, &[o])?;

    let mut is_bound = false;
    let given = read(cx, o, "handle")?;
    let fd = read(cx, o, "fd")?;
    if cx.to_boolean(given) {
        if is_a(cx, n, given, It::BoundSocket)? {
            is_bound = true;
            adopt_bound(cx, n, this, given)?;
        } else {
            write(cx, this, "_handle", given)?;
        }
        set_async_id(cx, n, this)?;
    } else if !fd.is_undefined() {
        open_descriptor(cx, n, this, fd)?;
    }

    let onread = read(cx, o, "onread")?;
    if onread.is_object() && !onread.is_callable() {
        let buffer = read(cx, onread, "buffer")?;
        let callback = read(cx, onread, "callback")?;
        if callback.is_callable() && (buffer.is_callable() || is_uint8(cx, buffer)) {
            if buffer.is_callable() {
                write_at(cx, n, this, It::KBuffer, Local::boolean(true))?;
                write_at(cx, n, this, It::KBufferGen, buffer)?;
            } else {
                write_at(cx, n, this, It::KBuffer, buffer)?;
            }
            write_at(cx, n, this, It::KBufferCb, callback)?;
        }
    }

    let no_delay = is_true(cx, o, "noDelay")?;
    write_at(cx, n, this, It::KNoDelay, Local::boolean(no_delay))?;
    let keep_alive = is_true(cx, o, "keepAlive")?;
    write_at(cx, n, this, It::KKeepAlive, Local::boolean(keep_alive))?;
    let delay = read(cx, o, "keepAliveInitialDelay")?;
    let delay = seconds(cx, delay)?;
    write_at(cx, n, this, It::KKaDelay, Local::int32(delay))?;
    let service = read(cx, o, "typeOfService")?;
    if !service.is_undefined() {
        int32(cx, service, "options.typeOfService", 0, 255)?;
    }
    write_at(cx, n, this, It::KTos, service)?;

    let on_end = n.function(cx, It::OnEnd, on_readable_end, "onReadableStreamEnd", 0)?;
    let event = cx.key("end").value();
    call_m(cx, this, "on", &[event, on_end])?;

    init_handle(cx, n, this)?;

    write(cx, this, "_pendingData", null)?;
    let empty = cx.key("").value();
    write(cx, this, "_pendingEncoding", empty)?;

    if !is_bound
        && let Some(h) = handle_of(cx, this)?
        && read(cx, o, "readable")?.as_bool() != Some(false)
    {
        if is_true(cx, o, "pauseOnCreate")? {
            write(cx, h, "reading", Local::boolean(false))?;
            call_m(cx, h, "readStop", &[])?;
            write(cx, this, "readableFlowing", Local::boolean(false))?;
        } else if !is_true(cx, o, "manualStart")? {
            call_m(cx, this, "read", &[Local::int32(0)])?;
        }
    }

    let signal = read(cx, o, "signal")?;
    if cx.to_boolean(signal) {
        connect::add_abort_signal(cx, n, this, signal)?;
    }

    write(cx, this, "server", null)?;
    write(cx, this, "_server", null)?;
    write_at(cx, n, this, It::KBytesRead, Local::int32(0))?;
    write_at(cx, n, this, It::KBytesWritten, Local::int32(0))?;
    let list = block_list_option(cx, n, o)?;
    if !list.is_undefined() {
        write(cx, this, "blockList", list)?;
    }
    Ok(())
}

/// The check of `options.keepAliveInitialDelay`: a negative one gets 0.
pub(super) fn clamp_delay<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<()> {
    let delay = read(cx, options, "keepAliveInitialDelay")?;
    if !delay.is_undefined() {
        let ms = validate::number(
            cx,
            delay,
            "options.keepAliveInitialDelay".into(),
            None,
            None,
        )?;
        if ms < 0.0 {
            write(cx, options, "keepAliveInitialDelay", Local::int32(0))?;
        }
    }
    Ok(())
}

/// `options.blockList`, if it is one: undefined for none.
pub(super) fn block_list_option<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = read(cx, options, "blockList")?;
    if !cx.to_boolean(list) {
        return Ok(Local::undefined());
    }
    if !blocklist::is_list(cx, n, list)? {
        let (name, class) = ("options.blockList".into(), ["net.BlockList".into()]);
        return Err(errors::invalid_arg_type(cx, &name, &class, list));
    }
    Ok(list)
}

pub(super) fn is_uint8<'s>(cx: &Cx<'s>, v: Local<'s>) -> bool {
    cx.typed_array_element(v) == Some(buffer::UINT8)
}

/// Takes the handle of the `BoundSocket` `given`.
fn adopt_bound<'s>(cx: &mut Cx<'s>, n: N<'s>, this: Local<'s>, given: Local<'s>) -> JsResult<()> {
    let path = server::bound_path(cx, n, given)?;
    let handle = server::consume(cx, n, given)?;
    write(cx, this, "_handle", handle)?;
    write_at(cx, n, this, It::KBoundSource, Local::boolean(true))?;
    if !path.is_undefined() {
        write_at(cx, n, this, It::KBoundPath, path)?;
    }
    Ok(())
}

/// `createHandle(fd, false)` and its `open`.
fn open_descriptor<'s>(cx: &mut Cx<'s>, n: N<'s>, this: Local<'s>, fd: Local<'s>) -> JsResult<()> {
    let handle = handle_for(cx, n, fd)?;
    write(cx, this, "_handle", handle)?;
    let status = call_m(cx, handle, "open", &[fd])?;
    if cx.to_boolean(status) {
        let e = host::errno_error(cx, super::super::uv::int(status), "open")?;
        return Err(cx.throw(e));
    }
    set_async_id(cx, n, this)
}

/// `createHandle(fd)`: a handle of the kind of the descriptor.
pub(super) fn handle_for<'s>(cx: &mut Cx<'s>, n: N<'s>, fd: Local<'s>) -> JsResult<Local<'s>> {
    let fd = int32(cx, fd, "fd", 0, i32::MAX)?;
    let kind = match ep9_os::fd_kind(fd) {
        FdKind::Pipe => SockKind::Pipe,
        FdKind::Tcp => SockKind::Tcp,
        other => {
            let name = match other {
                FdKind::Tty => "TTY",
                FdKind::File => "FILE",
                FdKind::Udp => "UDP",
                // (Windows: the numbers of files are ours, the system does not know them)
                _ if cfg!(windows) && rt(cx)?.files.has(fd) => "FILE",
                _ => "UNKNOWN",
            };
            return Err(errors::throw_with(cx, Code::InvalidFdType, &[name]));
        }
    };
    handle::fresh(cx, n, kind)
}

/// `getNewAsyncId(this._handle)`.
pub(super) fn set_async_id<'s>(cx: &mut Cx<'s>, n: N<'s>, this: Local<'s>) -> JsResult<()> {
    let id = match handle_of(cx, this)? {
        Some(h) => match method(cx, h, "getAsyncId")? {
            Some(f) if f.is_callable() => cx.call(f, h, &[])?,
            _ => Local::int32(-1),
        },
        None => Local::int32(-1),
    };
    write_at(cx, n, this, It::AsyncId, id)
}

/// `initSocketHandle(this)`.
pub(super) fn init_handle<'s>(cx: &mut Cx<'s>, n: N<'s>, this: Local<'s>) -> JsResult<()> {
    call_m(cx, this, "_undestroy", &[])?;
    write(cx, this, "_sockname", Local::null())?;
    let Some(h) = handle_of(cx, this)? else {
        return Ok(());
    };
    write_at(cx, n, h, It::Owner, this)?;
    let onread = n.function(cx, It::OnRead, on_stream_read, "onStreamRead", 1)?;
    write(cx, h, "onread", onread)?;
    set_async_id(cx, n, this)?;
    let mut buffer = read_at(cx, n, this, It::KBuffer)?;
    if cx.to_boolean(buffer) {
        let make = read_at(cx, n, this, It::KBufferGen)?;
        if !make.is_null() {
            buffer = call(cx, make, &[])?;
            if !is_uint8(cx, buffer) {
                return Ok(());
            }
            write_at(cx, n, this, It::KBuffer, buffer)?;
        }
        call_m(cx, h, "useUserBuffer", &[buffer])?;
    }
    Ok(())
}

// ---- reads ----------------------------------------------------------------------------------------------------------

/// The socket of `handle`.
fn owner_of<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>) -> JsResult<Local<'s>> {
    read_at(cx, n, handle, It::Owner)
}

/// Does the socket of `handle` read into a buffer of the program?
pub(super) fn has_user_buffer<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>) -> JsResult<bool> {
    let owner = owner_of(cx, n, handle)?;
    if !owner.is_object() {
        return Ok(false);
    }
    let buffer = read_at(cx, n, owner, It::KBuffer)?;
    Ok(is_uint8(cx, buffer))
}

/// `stream[kUpdateTimer]()`.
fn update_timer<'s>(cx: &mut Cx<'s>, socket: Local<'s>) -> JsResult<()> {
    call_m(cx, socket, "_unrefTimer", &[])?;
    Ok(())
}

/// `count` bytes came for `handle`.
pub(super) fn on_bytes<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    k: Local<'s, JsObject>,
    (handle, _): (Local<'s>, u32),
    count: usize,
) -> JsResult<()> {
    let key = n.key(cx, It::POnread)?;
    let onread = cx.private_get(handle, key).unwrap_or(Local::undefined());
    if !cx.runs_host(onread, on_stream_read) {
        // (a program or another module of the runtime has a function of its own there)
        if onread.is_callable() {
            let rt = rt(cx)?;
            let proto = cx.intrinsic(ep9_vm::IntrinsicId::ArrayBufferPrototype);
            let bytes = rt
                .lp
                .socks(|net| cx.new_array_buffer_with(proto, net.sock_bytes(count)))?;
            cx.call(onread, handle, &[bytes.into()])?;
        }
        return Ok(());
    }
    let socket = owner_of(cx, n, handle)?;
    update_timer(cx, socket)?;
    if is_true(cx, socket, "destroyed")? {
        return Ok(());
    }
    let rt = rt(cx)?;
    // (copy out of `net.scratch` before `buffer_view` reads `K.mods` and may run JS getters)
    let array = cx.intrinsic(ep9_vm::IntrinsicId::ArrayBufferPrototype);
    let (raw, len) = rt.lp.socks(|net| {
        let slice = net.sock_bytes(count);
        cx.new_array_buffer_with(array, slice)
            .map(|raw| (raw, slice.len() as u64))
    })?;
    let chunk = buffer::buffer_view(cx, k, raw, 0, len)?;
    let more = call_m(cx, socket, "push", &[chunk])?;
    if !cx.to_boolean(more) {
        stop(cx, socket, handle)?;
    }
    Ok(())
}

/// The stream wants no more: `handle.reading = false; handle.readStop()`.
fn stop<'s>(cx: &mut Cx<'s>, socket: Local<'s>, handle: Local<'s>) -> JsResult<()> {
    write(cx, handle, "reading", Local::boolean(false))?;
    if is_true(cx, socket, "destroyed")? {
        return Ok(());
    }
    let status = call_m(cx, handle, "readStop", &[])?;
    destroy_if(cx, socket, status, "read")
}

/// Destroys `socket` if `status` is an error.
fn destroy_if<'s>(
    cx: &mut Cx<'s>,
    socket: Local<'s>,
    status: Local<'s>,
    syscall: &str,
) -> JsResult<()> {
    if cx.to_boolean(status) {
        let e = host::errno_error(cx, super::super::uv::int(status), syscall)?;
        call_m(cx, socket, "destroy", &[e])?;
    }
    Ok(())
}

/// Bytes are there for the buffer of the program: reads them into it, and calls the callback of `onread`.
pub(super) fn on_readable<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    k: Local<'s, JsObject>,
    (handle, id): (Local<'s>, u32),
) -> JsResult<()> {
    let socket = owner_of(cx, n, handle)?;
    if !socket.is_object() {
        return Ok(());
    }
    let user = read_at(cx, n, socket, It::KBuffer)?;
    let Some((buffer, from, len)) = crate::web::buffer_source(cx, user)? else {
        return Ok(());
    };
    if len == 0 {
        return on_end(cx, n, handle, errno("ENOBUFS"));
    }
    let rt = rt(cx)?;
    let event = if cx.is_shared_array_buffer(buffer) {
        // (another thread may use the bytes: they come through a buffer of this thread)
        let mut bytes = vec![0; len.min(65536) as usize];
        let event = rt.lp.socks(|net| net.sock_read_into(id, &mut bytes));
        if let Some(SockEvent::Read(count)) = &event {
            cx.write_buffer_bytes(buffer, from, bytes.get(..*count).unwrap_or_default())?;
        }
        event
    } else {
        cx.fill_buffer_bytes(buffer, from, len, |bytes| {
            rt.lp.socks(|net| net.sock_read_into(id, bytes))
        })?
    };
    let count = match event {
        None => return Ok(()),
        Some(SockEvent::Read(count)) => count,
        Some(other) => return handle::deliver(cx, k, id, other),
    };
    update_timer(cx, socket)?;
    if is_true(cx, socket, "destroyed")? {
        return Ok(());
    }
    let callback = read_at(cx, n, socket, It::KBufferCb)?;
    let count = Local::number(count as f64);
    let go_on = cx.call(callback, socket, &[count, user])?.as_bool() != Some(false);
    let make = read_at(cx, n, socket, It::KBufferGen)?;
    if !make.is_null() {
        let next = cx.call(make, Local::undefined(), &[])?;
        if is_uint8(cx, next) {
            write_at(cx, n, socket, It::KBuffer, next)?;
        }
    }
    if !go_on {
        stop(cx, socket, handle)?;
    }
    Ok(())
}

/// The reads of `handle` are over: `status` is that of the end (EOF) or of an error.
pub(super) fn on_end<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    status: i32,
) -> JsResult<()> {
    let key = n.key(cx, It::POnread)?;
    let onread = cx.private_get(handle, key).unwrap_or(Local::undefined());
    if !cx.runs_host(onread, on_stream_read) {
        if onread.is_callable() {
            cx.call(onread, handle, &[Local::undefined()])?;
        }
        return Ok(());
    }
    end_of(cx, n, handle, status)
}

/// The end or the error of a handle whose `onread` is the one of this module.
fn end_of<'s>(cx: &mut Cx<'s>, n: N<'s>, handle: Local<'s>, status: i32) -> JsResult<()> {
    let socket = owner_of(cx, n, handle)?;
    update_timer(cx, socket)?;
    if status != super::EOF {
        return destroy_if(cx, socket, Local::int32(status), "read");
    }
    let state = read(cx, socket, "_readableState")?;
    if !is_true(cx, state, "endEmitted")? {
        call_m(cx, socket, "push", &[Local::null()])?;
        call_m(cx, socket, "read", &[Local::int32(0)])?;
    }
    Ok(())
}

/// `handle.onread(arrayBuffer)`: the events do not come this way ([`on_bytes`]); a program can call it.
fn on_stream_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    if !cx.is_array_buffer(args.get(0)) {
        end_of(cx, n, this, super::EOF)?;
        return Ok(Local::undefined());
    }
    let mut bytes = Vec::new();
    let count = cx.array_buffer_byte_length(args.get(0))?;
    cx.read_buffer_bytes(args.get(0), 0, count, &mut bytes)?;
    let k = n.keep(cx)?;
    let chunk = buffer::new_buffer(cx, k, &bytes)?;
    let socket = owner_of(cx, n, this)?;
    call_m(cx, socket, "push", &[chunk])?;
    Ok(Local::undefined())
}

/// `tryReadStart(socket)`.
fn start<'s>(cx: &mut Cx<'s>, socket: Local<'s>, handle: Local<'s>) -> JsResult<()> {
    write(cx, handle, "reading", Local::boolean(true))?;
    let status = call_m(cx, handle, "readStart", &[])?;
    destroy_if(cx, socket, status, "read")
}

/// Starts the reads of a socket with a buffer of the program, whose stream never asks for them.
fn start_user_reads<'s>(cx: &mut Cx<'s>, n: N<'s>, this: Local<'s>) -> JsResult<()> {
    let buffer = read_at(cx, n, this, It::KBuffer)?;
    if cx.to_boolean(buffer)
        && !is_true(cx, this, "connecting")?
        && let Some(h) = handle_of(cx, this)?
        && !is_true(cx, h, "reading")?
    {
        start(cx, this, h)?;
    }
    Ok(())
}

/// The method `name` of `Duplex.prototype` for `this`.
fn above<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    this: Local<'s>,
    name: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let proto = n.item(cx, It::DuplexProto);
    let f = read(cx, proto, name)?;
    cx.call(f, this, args)
}

fn read_under_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let handle = handle_of(cx, this)?;
    match handle {
        Some(h) if !is_true(cx, this, "connecting")? => {
            if !is_true(cx, h, "reading")? {
                start(cx, this, h)?;
            }
        }
        _ => {
            let name = cx_key(cx, "_read");
            let later = n.closure(cx, call_later, "", 0, &[this, name, args.get(0)]);
            let event = cx.key("connect").value();
            call_m(cx, this, "once", &[event, later])?;
        }
    }
    Ok(Local::undefined())
}

fn cx_key<'s>(cx: &mut Cx<'s>, name: &str) -> Local<'s> {
    cx.key(name).value()
}

/// `() => socket[name](arg)`.
fn call_later<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = N::bound(cx, &args)?;
    let (socket, name) = (state.item(cx, 1), state.item(cx, 2));
    let key = cx.to_property_key(name)?;
    let f = cx.get_v(socket, key)?;
    cx.call(f, socket, &[state.item(cx, 3)])
}

fn read_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    start_user_reads(cx, n, this)?;
    above(cx, n, this, "read", &[args.get(0)])
}

fn resume_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    start_user_reads(cx, n, this)?;
    above(cx, n, this, "resume", &[])
}

fn pause_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let buffer = read_at(cx, n, this, It::KBuffer)?;
    if cx.to_boolean(buffer)
        && !is_true(cx, this, "connecting")?
        && let Some(h) = handle_of(cx, this)?
        && is_true(cx, h, "reading")?
    {
        stop(cx, this, h)?;
    }
    above(cx, n, this, "pause", &[])
}

// ---- writes ---------------------------------------------------------------------------------------------------------

fn write_under_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let all = [Local::boolean(false), args.get(0), args.get(1), args.get(2)];
    call_m(cx, this, "_writeGeneric", &all)?;
    Ok(Local::undefined())
}

fn writev_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let empty = cx_key(cx, "");
    let all = [Local::boolean(true), args.get(0), empty, args.get(1)];
    call_m(cx, this, "_writeGeneric", &all)?;
    Ok(Local::undefined())
}

/// `_writeGeneric(writev, data, encoding, cb)`.
fn write_generic_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let (many, data, encoding, cb) = (args.get(0), args.get(1), args.get(2), args.get(3));
    if is_true(cx, this, "connecting")? {
        write(cx, this, "_pendingData", data)?;
        write(cx, this, "_pendingEncoding", encoding)?;
        let on_close = n.closure(cx, closed_before_connect, "onClose", 0, &[cb]);
        let state = [this, many, data, encoding, cb, on_close];
        let on_connect = n.closure(cx, write_after_connect, "connect", 0, &state);
        let event = cx_key(cx, "connect");
        call_m(cx, this, "once", &[event, on_connect])?;
        let event = cx_key(cx, "close");
        call_m(cx, this, "once", &[event, on_close])?;
        return Ok(Local::undefined());
    }
    write(cx, this, "_pendingData", Local::null())?;
    let empty = cx_key(cx, "");
    write(cx, this, "_pendingEncoding", empty)?;
    if handle_of(cx, this)?.is_none() {
        let e = host::error_of(cx, Code::SocketClosed, &[])?;
        call(cx, cb, &[e])?;
        return Ok(Local::boolean(false));
    }
    update_timer(cx, this)?;
    let Some(h) = handle_of(cx, this)? else {
        return Err(cx.throw_type_error("Cannot read properties of null"));
    };
    let waits = if cx.to_boolean(many) {
        write_many(cx, n, h, data, cb)?
    } else {
        write_one(cx, n, h, (data, encoding), cb)?
    };
    if let Some(bytes) = waits {
        write_at(cx, n, this, It::KLastQueue, bytes)?;
    }
    Ok(Local::undefined())
}

fn closed_before_connect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = N::bound(cx, &args)?;
    let e = host::error_of(cx, Code::SocketClosedBeforeConnection, &[])?;
    let cb = state.item(cx, 1);
    call(cx, cb, &[e])?;
    Ok(Local::undefined())
}

fn write_after_connect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = N::bound(cx, &args)?;
    let socket = state.item(cx, 1);
    let event = cx_key(cx, "close");
    let on_close = state.item(cx, 6);
    call_m(cx, socket, "off", &[event, on_close])?;
    let all = [
        state.item(cx, 2),
        state.item(cx, 3),
        state.item(cx, 4),
        state.item(cx, 5),
    ];
    call_m(cx, socket, "_writeGeneric", &all)?;
    Ok(Local::undefined())
}

/// The function that waits for a write: `cb`, or one that destroys the socket on an error if there is none.
fn write_request<'s>(cx: &mut Cx<'s>, n: N<'s>, cb: Local<'s>) -> JsResult<Local<'s>> {
    match cb.is_callable() {
        true => Ok(cb),
        false => n.function(cx, It::Noop, noop, "noop", 0),
    }
}

pub(super) fn noop<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// `afterWriteDispatched` for a handle of this module. The bytes, if the write waits.
fn written<'s>(
    cx: &mut Cx<'s>,
    cb: Local<'s>,
    bytes: u64,
    w: Written,
) -> JsResult<Option<Local<'s>>> {
    match w {
        Written::Later => return Ok(Some(Local::number(bytes as f64))),
        Written::Now(0) => {
            if cb.is_callable() {
                call(cx, cb, &[])?;
            }
        }
        Written::Now(status) => {
            let e = host::errno_error(cx, status, "write")?;
            call(cx, cb, &[e])?;
        }
    }
    Ok(None)
}

/// `writeGeneric(self, data, encoding, cb)`.
fn write_one<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    (data, encoding): (Local<'s>, Local<'s>),
    cb: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let enc = buffer::name_enc(cx, encoding)?;
    if handle::is_plain(cx, n, handle) {
        let req = write_request(cx, n, cb)?;
        if let (Some(s), Some(enc)) = (data.as_string(), enc) {
            let (bytes, w) = handle::write_string(cx, n, handle, (s, enc), req)?;
            return written(cx, cb, bytes, w);
        }
        if !data.is_string() {
            let (bytes, w) = handle::write_view(cx, n, handle, data, req)?;
            return written(cx, cb, bytes, w);
        }
    }
    let name = match enc {
        Some(Enc::Latin1) => "writeLatin1String",
        Some(Enc::Utf8) => "writeUtf8String",
        Some(Enc::Ascii) => "writeAsciiString",
        Some(Enc::Utf16le) => "writeUcs2String",
        _ => "writeBuffer",
    };
    let mut data = data;
    if name == "writeBuffer" && data.is_string() {
        let k = n.keep(cx)?;
        let module = super::get(cx, k, "node:buffer")?;
        let class = read(cx, module, "Buffer")?;
        data = call_m(cx, class, "from", &[data, encoding])?;
    }
    let ret = call_m(cx, handle, name, &[Local::null(), data])?;
    dispatched(cx, n, handle, ret, cb)
}

/// `writevGeneric(self, data, cb)`.
fn write_many<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    data: Local<'s>,
    cb: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let all_buffers = is_true(cx, data, "allBuffers")?;
    let Some(list) = data.as_object() else {
        return Err(cx.throw_type_error("chunks is not an array"));
    };
    let count = read(cx, data, "length")?;
    let count = cx.to_length(count)?;
    if handle::is_plain(cx, n, handle) {
        let mut parts = handle::Parts::default();
        for i in 0..count {
            let entry = cx.get_index(list, i)?;
            let chunk = read(cx, entry, "chunk")?;
            let encoding = match chunk.is_string() {
                true => read(cx, entry, "encoding")?,
                false => Local::undefined(),
            };
            parts.push(cx, chunk, encoding)?;
        }
        let req = write_request(cx, n, cb)?;
        let (bytes, w) = parts.write(cx, n, handle, req)?;
        return written(cx, cb, bytes, w);
    }
    let chunks = cx.new_array();
    let mut at = 0;
    for i in 0..count {
        let entry = cx.get_index(list, i)?;
        for name in ["chunk", "encoding"]
            .iter()
            .take(2 - usize::from(all_buffers))
        {
            let v = read(cx, entry, name)?;
            cx.set_index(chunks, at, v, true)?;
            at += 1;
        }
    }
    let all = [Local::null(), chunks.into(), Local::boolean(all_buffers)];
    let ret = call_m(cx, handle, "writev", &all)?;
    dispatched(cx, n, handle, ret, cb)
}

/// `afterWriteDispatched` for a handle of a program: `ret` is a status or a request.
fn dispatched<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    ret: Local<'s>,
    cb: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    if !ret.is_object() {
        let status = Written::Now(super::super::uv::int(ret));
        return written(cx, cb, 0, status);
    }
    write(cx, ret, "handle", handle)?;
    let done = n.closure(cx, on_write_complete, "onWriteComplete", 1, &[handle, cb]);
    write(cx, ret, "oncomplete", done)?;
    write(cx, ret, "callback", cb)?;
    write(cx, ret, "async", Local::boolean(true))?;
    let status = read(cx, ret, "writeStatus")?;
    if status.is_number() {
        write(cx, ret, "writeStatus", Local::null())?;
        call_m(cx, ret, "oncomplete", &[status])?;
    }
    let bytes = read(cx, handle, "writeQueueSize")?;
    Ok(Some(match bytes.is_number() {
        true => bytes,
        false => Local::int32(0),
    }))
}

fn on_write_complete<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, state) = N::bound(cx, &args)?;
    let (handle, cb) = (state.item(cx, 1), state.item(cx, 2));
    let status = super::super::uv::int(args.get(0));
    write_done(cx, n, handle, cb, status)?;
    Ok(Local::undefined())
}

/// `onWriteComplete(status)` of the write of `handle` that had `cb`.
pub(super) fn write_done<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    handle: Local<'s>,
    cb: Local<'s>,
    status: i32,
) -> JsResult<()> {
    let socket = owner_of(cx, n, handle)?;
    let has_cb = cb.is_callable() && !cx.runs_host(cb, noop);
    if status < 0 {
        let e = host::errno_error(cx, status, "write")?;
        if has_cb {
            call(cx, cb, &[e])?;
        } else {
            call_m(cx, socket, "destroy", &[e])?;
        }
        return Ok(());
    }
    if !is_true(cx, socket, "destroyed")? {
        update_timer(cx, socket)?;
        write_at(cx, n, socket, It::KLastQueue, Local::int32(0))?;
    }
    if has_cb {
        call(cx, cb, &[Local::null()])?;
    }
    Ok(())
}

fn end_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    above(cx, n, this, "end", &[args.get(0), args.get(1), args.get(2)])?;
    Ok(this)
}

/// `_final(cb)`: ends the write side.
fn final_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let cb = args.get(0);
    if is_true(cx, this, "connecting")? {
        let name = cx_key(cx, "_final");
        let later = n.closure(cx, call_later, "", 0, &[this, name, cb]);
        let event = cx_key(cx, "connect");
        return call_m(cx, this, "once", &[event, later]);
    }
    let Some(h) = handle_of(cx, this)? else {
        return call(cx, cb, &[]);
    };
    let status = if handle::is_plain(cx, n, h) {
        handle::end_writes(cx, n, h, cb)?
    } else {
        let req = cx.new_object();
        let done = n.closure(cx, after_shutdown, "afterShutdown", 0, &[cb]);
        super::define(cx, req, "oncomplete", done)?;
        super::define(cx, req, "handle", h)?;
        super::define(cx, req, "callback", cb)?;
        let status = call_m(cx, h, "shutdown", &[req.into()])?;
        super::super::uv::int(status)
    };
    if status == 1 || status != 0 && status == errno("ENOTCONN") {
        return call(cx, cb, &[]);
    }
    if status != 0 {
        let e = host::errno_error(cx, status, "shutdown")?;
        return call(cx, cb, &[e]);
    }
    Ok(Local::undefined())
}

fn after_shutdown<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = N::bound(cx, &args)?;
    let cb = state.item(cx, 1);
    call(cx, cb, &[])
}

/// The listener of 'end': a socket that cannot be half open refuses writes from then on.
fn on_readable_end<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    if !is_true(cx, this, "allowHalfOpen")? {
        let f = n.function(cx, It::WriteAfterFin, write_after_fin, "writeAfterFIN", 3)?;
        write(cx, this, "write", f)?;
    }
    Ok(Local::undefined())
}

fn write_after_fin<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    if !is_true(cx, this, "writableEnded")? {
        let all = [args.get(0), args.get(1), args.get(2)];
        return above(cx, n, this, "write", &all);
    }
    let cb = match args.get(1).is_callable() {
        true => args.get(1),
        false => args.get(2),
    };
    let text = "This socket has been ended by the other party";
    let t = cx.throw_error(ep9_vm::ErrorKind::Error, text);
    let e = cx.catch_exception(t)?;
    let code = cx_key(cx, "EPIPE");
    write(cx, e, "code", code)?;
    if cb.is_callable() {
        n.tick(cx, &[cb, e])?;
    }
    call_m(cx, this, "destroy", &[e])?;
    Ok(Local::boolean(false))
}

// ---- the time of a socket --------------------------------------------------------------------------------------------

/// `for (s = this; s != null; s = s._parent) s[kTimeout]?.refresh()`.
fn unref_timer_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let mut s = this;
    while !s.is_undefined_or_null() {
        cx.poll_interrupt()?;
        let timer = read_at(cx, n, s, It::KTimeout)?;
        if cx.to_boolean(timer) {
            call_m(cx, timer, "refresh", &[])?;
        }
        s = read(cx, s, "_parent")?;
    }
    Ok(Local::undefined())
}

/// `setTimeout(msecs, callback)`.
fn set_timeout_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    if is_true(cx, this, "destroyed")? {
        return Ok(this);
    }
    let (ms, callback) = (args.get(0), args.get(1));
    write(cx, this, "timeout", ms)?;
    let after = validate::number(cx, ms, "msecs".into(), None, None)?;
    if after < 0.0 || !after.is_finite() {
        let range = "a non-negative finite number";
        return Err(errors::out_of_range(cx, &"msecs".into(), range, ms));
    }
    let most = f64::from(i32::MAX);
    if after > most {
        let shown = cx.to_rust_string(ms)?;
        let text = format!(
            "{shown} does not fit into a 32-bit signed integer.\nTimer duration was truncated to {most}."
        );
        let process = n.item(cx, It::Process);
        let (text, kind) = (
            super::text(cx, &text)?,
            cx_key(cx, "TimeoutOverflowWarning"),
        );
        call_m(cx, process, "emitWarning", &[text, kind])?;
    }
    clear_timer(cx, n, this)?;
    let event = cx_key(cx, "timeout");
    if after == 0.0 {
        if !callback.is_undefined() {
            validate::function(cx, callback, "callback".into())?;
            call_m(cx, this, "removeListener", &[event, callback])?;
        }
    } else {
        let f = n.function(cx, It::OnTimeout, on_stream_timeout, "onStreamTimeout", 1)?;
        let all = [f, Local::number(after.min(most)), this];
        let timer = timer_call(cx, n, timers::set_timeout, &all)?;
        call_m(cx, timer, "unref", &[])?;
        write_at(cx, n, this, It::KTimeout, timer)?;
        if !callback.is_undefined() {
            validate::function(cx, callback, "callback".into())?;
            call_m(cx, this, "once", &[event, callback])?;
        }
    }
    Ok(this)
}

/// `clearTimeout(socket[kTimeout])`.
fn clear_timer<'s>(cx: &mut Cx<'s>, n: N<'s>, socket: Local<'s>) -> JsResult<()> {
    let timer = read_at(cx, n, socket, It::KTimeout)?;
    if timer.is_object() {
        timer_call(cx, n, timers::clear_timeout, &[timer])?;
    }
    Ok(())
}

fn on_stream_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    call_m(cx, args.get(0), "_onTimeout", &[])?;
    Ok(Local::undefined())
}

fn on_timeout_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let last = read_at(cx, n, this, It::KLastQueue)?;
    if last.as_number().is_some_and(|q| q > 0.0)
        && let Some(h) = handle_of(cx, this)?
    {
        // (a write is under way: the queue got shorter since the last look)
        let now = read(cx, h, "writeQueueSize")?;
        if !cx.is_strictly_equal(last, now) {
            write_at(cx, n, this, It::KLastQueue, now)?;
            update_timer(cx, this)?;
            return Ok(Local::undefined());
        }
    }
    emit(cx, this, "timeout", &[])?;
    Ok(Local::undefined())
}

// ---- options of the connection ------------------------------------------------------------------------------------------

fn set_no_delay_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let on = args.get(0).is_undefined() || cx.to_boolean(args.get(0));
    let on = Local::boolean(on);
    let Some(h) = handle_of(cx, this)? else {
        write_at(cx, n, this, It::KNoDelay, on)?;
        return Ok(this);
    };
    let old = read_at(cx, n, this, It::KNoDelay)?;
    if let Some(f) = method(cx, h, "setNoDelay")?
        && !cx.is_strictly_equal(old, on)
    {
        write_at(cx, n, this, It::KNoDelay, on)?;
        cx.call(f, h, &[on])?;
    }
    Ok(this)
}

fn set_keep_alive_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let mut on = args.get(0);
    let (mut delay, mut interval, mut count) = (args.get(1), args.get(2), args.get(3));
    if on.is_object() && !on.is_callable() {
        let o = on;
        on = read(cx, o, "enable")?;
        delay = read(cx, o, "initialDelay")?;
        interval = read(cx, o, "interval")?;
        count = read(cx, o, "count")?;
    }
    let on = Local::boolean(cx.to_boolean(on));
    let delay = Local::int32(seconds(cx, delay)?);
    if !interval.is_undefined() {
        interval = Local::int32(seconds(cx, interval)?);
    }
    let new = [
        (It::KKeepAlive, on),
        (It::KKaDelay, delay),
        (It::KKaInterval, interval),
        (It::KKaCount, count),
    ];
    let handle = handle_of(cx, this)?;
    let f = match handle {
        Some(h) => match method(cx, h, "setKeepAlive")? {
            Some(f) => Some((h, f)),
            None => return Ok(this),
        },
        None => None,
    };
    if f.is_some() {
        let mut same = true;
        for (i, (key, v)) in new.into_iter().enumerate() {
            let old = read_at(cx, n, this, key)?;
            // (off: only that counts)
            if (i == 0 || on.as_bool() == Some(true)) && !cx.is_strictly_equal(old, v) {
                same = false;
            }
        }
        if same {
            return Ok(this);
        }
    }
    for (key, v) in new {
        write_at(cx, n, this, key, v)?;
    }
    if let Some((h, f)) = f {
        cx.call(f, h, &[on, delay, interval, count])?;
    }
    Ok(this)
}

fn set_type_of_service_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let tos = args.get(0);
    if tos.as_number().is_some_and(f64::is_nan) {
        let (name, want) = ("tos".into(), ["number".into()]);
        return Err(errors::invalid_arg_type(cx, &name, &want, tos));
    }
    int32(cx, tos, "tos", 0, 255)?;
    let old = read_at(cx, n, this, It::KTos)?;
    let f = match handle_of(cx, this)? {
        Some(h) => method(cx, h, "setTypeOfService")?.map(|f| (h, f)),
        None => None,
    };
    write_at(cx, n, this, It::KTos, tos)?;
    if let Some((h, f)) = f
        && !cx.is_strictly_equal(old, tos)
    {
        let status = cx.call(f, h, &[tos])?;
        if cx.to_boolean(status) && !cfg!(windows) {
            let e = host::errno_error(cx, super::super::uv::int(status), "setTypeOfService")?;
            return Err(cx.throw(e));
        }
    }
    Ok(this)
}

fn get_type_of_service_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let set = read_at(cx, n, this, It::KTos)?;
    let set = if set.is_undefined() {
        Local::int32(0)
    } else {
        set
    };
    let Some(h) = handle_of(cx, this)? else {
        return Ok(set);
    };
    let Some(f) = method(cx, h, "getTypeOfService")? else {
        return Ok(set);
    };
    let v = cx.call(f, h, &[])?;
    if v.as_number().is_some_and(|v| v < 0.0) {
        if cfg!(windows) {
            return Ok(set);
        }
        let e = host::errno_error(cx, super::super::uv::int(v), "getTypeOfService")?;
        return Err(cx.throw(e));
    }
    Ok(v)
}

// ---- what a socket shows -------------------------------------------------------------------------------------------------

fn get_connecting<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    read(cx, this, "connecting")
}

fn get_pending<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    match handle_of(cx, this)? {
        Some(_) => read(cx, this, "connecting"),
        None => Ok(Local::boolean(true)),
    }
}

fn get_ready_state<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = if is_true(cx, this, "connecting")? {
        "opening"
    } else {
        let (reads, writes) = (
            is_true(cx, this, "readable")?,
            is_true(cx, this, "writable")?,
        );
        match (reads, writes) {
            (true, true) => "open",
            (true, false) => "readOnly",
            (false, true) => "writeOnly",
            (false, false) => "closed",
        }
    };
    Ok(cx_key(cx, state))
}

fn get_buffer_size<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    match handle_of(cx, this)? {
        Some(_) => read(cx, this, "writableLength"),
        None => Ok(Local::undefined()),
    }
}

/// `this._handle ? this._handle[name] : this[key]`.
fn count_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    (name, key): (&str, It),
) -> JsResult<Local<'s>> {
    let n = N::of(cx, args)?;
    match handle_of(cx, this)? {
        Some(h) => read(cx, h, name),
        None => read_at(cx, n, this, key),
    }
}

fn get_bytes_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    count_of(cx, this, &args, ("bytesRead", It::KBytesRead))
}

fn get_dispatched<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    count_of(cx, this, &args, ("bytesWritten", It::KBytesWritten))
}

/// The bytes of a chunk that waits.
fn chunk_bytes<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    chunk: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<f64> {
    if !chunk.is_string() {
        let len = read(cx, chunk, "length")?;
        return cx.to_number(len);
    }
    let k = n.keep(cx)?;
    let module = super::get(cx, k, "node:buffer")?;
    let class = read(cx, module, "Buffer")?;
    let len = call_m(cx, class, "byteLength", &[chunk, encoding])?;
    cx.to_number(len)
}

fn get_bytes_written<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let sent = read(cx, this, "_bytesDispatched")?;
    let mut bytes = cx.to_number(sent)?;
    let data = read(cx, this, "_pendingData")?;
    let encoding = read(cx, this, "_pendingEncoding")?;
    let waiting = read(cx, this, "writableBuffer")?;
    if !cx.to_boolean(waiting) {
        return Ok(Local::undefined());
    }
    for list in [waiting, data] {
        let Some(chunks) = list.as_object().filter(|_| cx.is_array(list)) else {
            continue;
        };
        let count = read(cx, list, "length")?;
        for i in 0..cx.to_length(count)? {
            cx.poll_interrupt()?;
            let entry = cx.get_index(chunks, i)?;
            let chunk = read(cx, entry, "chunk")?;
            let (chunk, encoding) = match chunk.is_undefined() {
                // (`allBuffers`: the entries of the list are the Buffers themselves)
                true => (entry, Local::undefined()),
                false => (chunk, read(cx, entry, "encoding")?),
            };
            bytes += chunk_bytes(cx, n, chunk, encoding)?;
        }
    }
    if cx.to_boolean(data) && !cx.is_array(data) {
        bytes += chunk_bytes(cx, n, data, encoding)?;
    }
    Ok(Local::number(bytes))
}

fn address_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    call_m(cx, this, "_getsockname", &[])
}

fn getpeername_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    let known = read(cx, this, "_peername")?;
    let f = match handle_of(cx, this)? {
        Some(h) => method(cx, h, "getpeername")?.map(|f| (h, f)),
        None => None,
    };
    let Some((h, f)) = f else {
        return Ok(known_or_empty(cx, known));
    };
    if is_true(cx, this, "connecting")? {
        return Ok(known_or_empty(cx, known));
    }
    if cx.to_boolean(known) {
        return Ok(known);
    }
    let out: Local<'s> = cx.new_object().into();
    let status = cx.call(f, h, &[out])?;
    if !cx.to_boolean(status) {
        write(cx, this, "_peername", out)?;
    }
    Ok(out)
}

fn known_or_empty<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> Local<'s> {
    match cx.to_boolean(v) {
        true => v,
        false => cx.new_object().into(),
    }
}

fn getsockname_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let path = read_at(cx, n, this, It::KBoundPath)?;
    if !path.is_undefined() {
        let o = cx.new_object();
        super::define(cx, o, "address", path)?;
        return Ok(o.into());
    }
    let f = match handle_of(cx, this)? {
        Some(h) => method(cx, h, "getsockname")?.map(|f| (h, f)),
        None => None,
    };
    let Some((h, f)) = f else {
        return Ok(cx.new_object().into());
    };
    let known = read(cx, this, "_sockname")?;
    if cx.to_boolean(known) {
        return Ok(known);
    }
    let out: Local<'s> = cx.new_object().into();
    write(cx, this, "_sockname", out)?;
    cx.call(f, h, &[out])?;
    read(cx, this, "_sockname")
}

const REMOTE: bool = true;
const LOCAL: bool = false;

/// `remoteAddress`, .. : a part of the name of one end.
fn get_name<'s, const PEER: bool, const PART: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = if PEER { "_getpeername" } else { "_getsockname" };
    let name = call_m(cx, this, f, &[])?;
    let part = ["address", "family", "port"].get(PART).copied();
    read(cx, name, part.unwrap_or_default())
}

// ---- the end --------------------------------------------------------------------------------------------------------------

fn reset_and_destroy_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let Some(h) = handle_of(cx, this)? else {
        let e = host::error_of(cx, Code::SocketClosed, &[])?;
        call_m(cx, this, "destroy", &[e])?;
        return Ok(this);
    };
    if !is_a(cx, n, h, It::Tcp)? {
        return Err(errors::throw_with(cx, Code::InvalidHandleType, &[]));
    }
    if is_true(cx, this, "connecting")? {
        let state = [this, cx_key(cx, "_reset"), Local::undefined()];
        let later = n.closure(cx, call_later, "", 0, &state);
        let event = cx_key(cx, "connect");
        call_m(cx, this, "once", &[event, later])?;
    } else {
        call_m(cx, this, "_reset", &[])?;
    }
    Ok(this)
}

fn reset_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    write(cx, this, "resetAndClosing", Local::boolean(true))?;
    call_m(cx, this, "destroy", &[])
}

fn destroy_soon_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if is_true(cx, this, "writable")? {
        call_m(cx, this, "end", &[])?;
    }
    if is_true(cx, this, "writableFinished")? {
        call_m(cx, this, "destroy", &[])?;
    } else {
        let destroy = read(cx, this, "destroy")?;
        let event = cx_key(cx, "finish");
        call_m(cx, this, "once", &[event, destroy])?;
    }
    Ok(Local::undefined())
}

/// `_destroy(exception, cb)`.
fn destroy_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let (exception, cb) = (args.get(0), args.get(1));
    write(cx, this, "connecting", Local::boolean(false))?;
    let mut s = this;
    while !s.is_undefined_or_null() {
        cx.poll_interrupt()?;
        clear_timer(cx, n, s)?;
        s = read(cx, s, "_parent")?;
    }
    if let Some(h) = handle_of(cx, this)? {
        let is_exception = Local::boolean(cx.to_boolean(exception));
        let bytes = read(cx, h, "bytesRead")?;
        write_at(cx, n, this, It::KBytesRead, bytes)?;
        let bytes = read(cx, h, "bytesWritten")?;
        write_at(cx, n, this, It::KBytesWritten, bytes)?;
        let is_late = is_true(cx, this, "_closeAfterHandlingError")?;
        if is_true(cx, this, "resetAndClosing")? {
            write(cx, this, "resetAndClosing", Local::boolean(false))?;
            let state = [this, is_exception, Local::boolean(false)];
            let done = n.closure(cx, on_closed, "", 0, &state);
            let status = call_m(cx, h, "reset", &[done])?;
            if cx.to_boolean(status) {
                let e = host::errno_error(cx, super::super::uv::int(status), "reset")?;
                emit(cx, this, "error", &[e])?;
            }
        } else if is_late {
            // (the socket stays as it is for the listeners of the error)
            let later = n.closure(cx, close_late, "", 0, &[this, is_exception]);
            cx.enqueue_job(later, Local::undefined())?;
        } else {
            close_handle(cx, n, this, is_exception, false)?;
        }
        if !is_late {
            let f = n.function(cx, It::Noop, noop, "noop", 0)?;
            write(cx, h, "onread", f)?;
            write(cx, this, "_handle", Local::null())?;
            write(cx, this, "_sockname", Local::null())?;
        }
        call(cx, cb, &[exception])?;
    } else {
        call(cx, cb, &[exception])?;
        let f = n.function(cx, It::EmitCloseNt, server::emit_close_nt, "emitCloseNT", 1)?;
        n.tick(cx, &[f, this])?;
    }
    let server = read(cx, this, "_server")?;
    if cx.to_boolean(server) {
        let count = read(cx, server, "_connections")?;
        let count = cx.to_number(count)?;
        write(cx, server, "_connections", Local::number(count - 1.0))?;
        if let Some(f) = method(cx, server, "_emitCloseIfDrained")? {
            cx.call(f, server, &[])?;
        }
    }
    Ok(Local::undefined())
}

/// `closeSocketHandle(this, isException, isCleanupPending)`.
fn close_handle<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    socket: Local<'s>,
    is_exception: Local<'s>,
    clean_up: bool,
) -> JsResult<()> {
    if let Some(h) = handle_of(cx, socket)? {
        let state = [socket, is_exception, Local::boolean(clean_up)];
        let done = n.closure(cx, on_closed, "", 0, &state);
        call_m(cx, h, "close", &[done])?;
    }
    Ok(())
}

fn close_late<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, state) = N::bound(cx, &args)?;
    let (socket, is_exception) = (state.item(cx, 1), state.item(cx, 2));
    close_handle(cx, n, socket, is_exception, true)?;
    Ok(Local::undefined())
}

/// The handle is closed: 'close'.
fn on_closed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, state) = N::bound(cx, &args)?;
    let socket = state.item(cx, 1);
    let is_exception = state.item(cx, 2);
    emit(cx, socket, "close", &[is_exception])?;
    if state.item(cx, 3).as_bool() == Some(true) {
        if let Some(h) = handle_of(cx, socket)? {
            let f = n.function(cx, It::Noop, noop, "noop", 0)?;
            write(cx, h, "onread", f)?;
        }
        write(cx, socket, "_handle", Local::null())?;
        write(cx, socket, "_sockname", Local::null())?;
    }
    Ok(Local::undefined())
}

/// `ref()` and `unref()`: a socket with no handle does it once it is connected.
fn set_ref<'s>(cx: &mut Cx<'s>, this: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    match handle_of(cx, this)? {
        None => {
            let f = read(cx, this, name)?;
            let event = cx_key(cx, "connect");
            call_m(cx, this, "once", &[event, f])?;
        }
        Some(h) => {
            let f = read(cx, h, name)?;
            if f.is_callable() {
                cx.call(f, h, &[])?;
            }
        }
    }
    Ok(this)
}

fn ref_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    set_ref(cx, this, "ref")
}

fn unref_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    set_ref(cx, this, "unref")
}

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
// Ported for ep9 from Node.js lib/dgram.js and lib/internal/dgram.js (v24.22.1).

//! The class `Socket` of `node:dgram`: bind, connect, close and the options. `send` is in `send.rs`.
//!
//! ```text
//!  bindState      unbound ─► binding ─► (lookup) ─► bound ─► 'listening'
//!                     ▲                    └─ error ─► 'error'
//!                     └────────────────────┘
//!  connectState   disconnected ─► connecting ─► (lookup) ─► connected ─► 'connect'
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_os::FdKind;
use ep9_vm::{
    Args, Cx, HostFn, HostTable, IntrinsicId, JsResult, Local, PropAttrs, WellKnownSymbol,
};

use super::super::buffer::check::old_kind;
use super::super::errors::{self, Code, host, validate};
use super::super::net::{
    call_m, emit, errno, is_block_list, is_blocked, port_above_0, port_of, read, version_of, write,
};
use super::super::{cluster, diagnostics_channel, get, shared};
use super::handle::{self, REUSE_ADDR, REUSE_PORT, V6_ONLY, buffer_of, id_of, size_error};
use super::{
    BINDING, BOUND, CONNECTED, CONNECTING, D, DISCONNECTED, Data, It, STATE, St, UNBOUND, bound,
    closure, emit_later, field, function, is, keep_of, set, state_of, tick,
};
use crate::flow::{self, Flow, FlowState, Got, Next};

old_kind! {
    bind => bind_steps;
    bind_sync => bind_sync_steps;
    connect => connect_steps;
    connect_sync => connect_sync_steps;
    disconnect => disconnect_steps;
    sendto => sendto_steps;
    send => super::send::send_steps;
    close => close_steps;
    address => address_steps;
    remote_address => remote_address_steps;
    set_broadcast => set_broadcast_steps;
    set_ttl => set_ttl_steps;
    set_multicast_ttl => set_multicast_ttl_steps;
    set_multicast_loopback => set_multicast_loopback_steps;
    set_multicast_interface => set_multicast_interface_steps;
    add_membership => add_membership_steps;
    drop_membership => drop_membership_steps;
    add_source => add_source_steps;
    drop_source => drop_source_steps;
    ref_ => ref_steps;
    unref => unref_steps;
    set_recv_buffer_size => set_recv_steps;
    set_send_buffer_size => set_send_steps;
    get_recv_buffer_size => get_recv_steps;
    get_send_buffer_size => get_send_steps;
    get_send_queue_size => queue_size_steps;
    get_send_queue_count => queue_count_steps;
    old_health_check => old_health_check_steps;
    old_stop_receiving => old_stop_receiving_steps;
    create_socket_handle => create_socket_handle_steps;
}

fn table(t: &mut HostTable) {
    t.file("node:dgram");
    t.function_class("Socket", 2, construct);
    let rows: [(&'static str, u32, HostFn); 27] = [
        ("bind", 2, bind),
        ("bindSync", 0, bind_sync),
        ("connect", 3, connect),
        ("connectSync", 2, connect_sync),
        ("disconnect", 0, disconnect),
        ("sendto", 6, sendto),
        ("send", 6, send),
        ("close", 1, close),
        ("address", 0, address),
        ("remoteAddress", 0, remote_address),
        ("setBroadcast", 1, set_broadcast),
        ("setTTL", 1, set_ttl),
        ("setMulticastTTL", 1, set_multicast_ttl),
        ("setMulticastLoopback", 1, set_multicast_loopback),
        ("setMulticastInterface", 1, set_multicast_interface),
        ("addMembership", 2, add_membership),
        ("dropMembership", 2, drop_membership),
        ("addSourceSpecificMembership", 3, add_source),
        ("dropSourceSpecificMembership", 3, drop_source),
        ("ref", 0, ref_),
        ("unref", 0, unref),
        ("setRecvBufferSize", 1, set_recv_buffer_size),
        ("setSendBufferSize", 1, set_send_buffer_size),
        ("getRecvBufferSize", 0, get_recv_buffer_size),
        ("getSendBufferSize", 0, get_send_buffer_size),
        ("getSendQueueSize", 0, get_send_queue_size),
        ("getSendQueueCount", 0, get_send_queue_count),
    ];
    for (i, (name, length, f)) in rows.into_iter().enumerate() {
        t.method(name, length, f)
            .named("")
            .attrs(PropAttrs::ALL)
            .constructs();
        if i == 7 {
            t.method(WellKnownSymbol::ASYNC_DISPOSE, 0, async_dispose)
                .named("")
                .attrs(PropAttrs::ALL);
        }
    }
    // (the old names: `deprecate` of node makes a function with this name)
    let rows: [(&'static str, HostFn, HostFn); 5] = [
        ("_handle", get_old::<0>, set_old::<0>),
        ("_receiving", get_old::<1>, set_old::<1>),
        ("_bindState", get_old::<2>, set_old::<2>),
        ("_queue", get_old::<4>, set_old::<4>),
        ("_reuseAddr", get_old::<5>, set_old::<5>),
    ];
    for (name, get, set) in rows {
        t.accessor(name, get, set)
            .named("deprecated")
            .attrs(PropAttrs::NONE);
    }
    for (name, f) in [
        ("_healthCheck", old_health_check as HostFn),
        ("_stopReceiving", old_stop_receiving),
    ] {
        t.method(name, 0, f)
            .named("deprecated")
            .attrs(PropAttrs::ALL)
            .constructs();
    }
}

pub(super) fn make_class<'s>(cx: &mut Cx<'s>, d: D<'s>) -> JsResult<()> {
    let above = d.item(cx, It::Emitter).as_function();
    let class = cx.new_host_class(table, d.value(), above)?;
    d.put(cx, It::Socket, class)
}

/// `dgram.createSocket(type, listener)`.
pub(super) fn create_socket<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let class = d.item(cx, It::Socket);
    let socket = cx.construct(class, &[args.get(0), args.get(1)], class)?;
    Ok(socket.into())
}

/// `new Socket(type, listener)`, and `Socket.call(object, ..)` of a class of the old kind above it.
fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let Some(nt) = nt.as_object() else {
        init(cx, d, this, args.get(0), args.get(1))?;
        return Ok(Local::undefined());
    };
    let this: Local<'s> = cx
        .ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?
        .into();
    init(cx, d, this, args.get(0), args.get(1))?;
    Ok(this)
}

/// `options[name]`, a size: 0, undefined and others that are false are good too.
fn size_option<'s>(cx: &mut Cx<'s>, options: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    let v = read(cx, options, name)?;
    if cx.to_boolean(v) {
        let name = format!("options.{name}");
        validate::integer(cx, v, (&*name).into(), (0.0, f64::from(u32::MAX)))?;
    }
    Ok(v)
}

/// `options[name]`, a `BlockList`: undefined for none.
fn list_option<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    options: Local<'s>,
    name: &str,
) -> JsResult<Local<'s>> {
    let v = read(cx, options, name)?;
    if !cx.to_boolean(v) {
        return Ok(Local::undefined());
    }
    let k = keep_of(cx, d)?;
    if !is_block_list(cx, k, v)? {
        let (name, class) = (format!("options.{name}"), ["net.BlockList".into()]);
        return Err(errors::invalid_arg_type(cx, &(&*name).into(), &class, v));
    }
    Ok(v)
}

fn init<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    this: Local<'s>,
    given: Local<'s>,
    listener: Local<'s>,
) -> JsResult<()> {
    let emitter = d.item(cx, It::Emitter);
    cx.call(emitter, this, &[])?;
    let none = Local::undefined();
    let options = given.is_object() && !given.is_callable();
    let (mut kind, mut lookup) = (given, none);
    let (mut sizes, mut lists) = ([none; 2], [none; 2]);
    if options {
        kind = read(cx, given, "type")?;
        lookup = read(cx, given, "lookup")?;
        sizes = [
            size_option(cx, given, "recvBufferSize")?,
            size_option(cx, given, "sendBufferSize")?,
        ];
        lists = [
            list_option(cx, d, given, "receiveBlockList")?,
            list_option(cx, d, given, "sendBlockList")?,
        ];
    }
    let handle = new_handle(cx, d, kind, lookup)?;
    let key = d.key(cx, It::Owner)?;
    cx.put(handle, key, this)?;
    let id = call_m(cx, handle, "getAsyncId", &[])?;
    let key = d.key(cx, It::AsyncId)?;
    cx.put(this, key, id)?;
    write(cx, this, "type", kind)?;
    if listener.is_callable() {
        let event = cx.key("message").value();
        call_m(cx, this, "on", &[event, listener])?;
    }
    let mut flags = [none; 3];
    if options {
        for (to, name) in flags.iter_mut().zip(["reuseAddr", "reusePort", "ipv6Only"]) {
            *to = read(cx, given, name)?;
        }
    }
    let values: [Local<'s>; STATE.len()] = [
        handle,
        Local::boolean(false),
        Local::int32(UNBOUND),
        Local::int32(DISCONNECTED),
        none,
        flags[0],
        flags[1],
        flags[2],
        sizes[0],
        sizes[1],
        lists[0],
        lists[1],
    ];
    let like = d.object(cx, It::StateModel)?;
    let state = match cx.new_object_from(like, &values) {
        Some(state) => state,
        None => {
            let state = cx.new_object();
            for (name, v) in STATE.into_iter().zip(values) {
                cx.create_data_property_or_throw(state, name, v)?;
            }
            state
        }
    };
    let key = d.key(cx, It::State)?;
    cx.put(this, key, state)?;
    if options {
        let signal = read(cx, given, "signal")?;
        if !signal.is_undefined() {
            listen_to(cx, d, this, signal)?;
        }
    }
    if diagnostics_channel::any(&*shared(cx)?) {
        diagnostics_channel::tell(cx, "udp.socket", |cx| {
            let data = cx.new_object();
            cx.create_data_property_or_throw(data, "socket", this)?;
            Ok(data.into())
        })?;
    }
    Ok(())
}

/// An abort of `signal` closes the socket.
fn listen_to<'s>(cx: &mut Cx<'s>, d: D<'s>, socket: Local<'s>, signal: Local<'s>) -> JsResult<()> {
    validate::abort_signal(cx, signal, "options.signal".into())?;
    let on_aborted = closure(cx, d, on_aborted, "onAborted", 0, &[socket]);
    let aborted = read(cx, signal, "aborted")?;
    if cx.to_boolean(aborted) {
        cx.call(on_aborted, Local::undefined(), &[])?;
        return Ok(());
    }
    let emitter = d.item(cx, It::Emitter);
    let disposable = call_m(cx, emitter, "addAbortListener", &[signal, on_aborted])?;
    let key = cx.well_known_symbol(WellKnownSymbol::DISPOSE);
    let dispose = cx.get_v(disposable, key)?;
    let event = cx.key("close").value();
    call_m(cx, socket, "once", &[event, dispose])?;
    Ok(())
}

fn on_aborted<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, s) = bound(cx, &args)?;
    let socket = s.item(cx, 1_u64);
    let state = state_of(cx, d, socket)?;
    let handle = field(cx, d, state, St::Handle)?;
    if cx.to_boolean(handle) {
        call_m(cx, socket, "close", &[])?;
    }
    Ok(Local::undefined())
}

// ---- the handle and its lookup ------------------------------------------------------------------------------------

/// `newHandle(type, lookup)`.
fn new_handle<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    kind: Local<'s>,
    lookup: Local<'s>,
) -> JsResult<Local<'s>> {
    if !lookup.is_undefined() {
        validate::function(cx, lookup, "lookup".into())?;
    }
    let text = match kind.as_string() {
        Some(kind) => cx.to_rust_string(kind)?,
        None => String::new(),
    };
    let v6 = match text.as_str() {
        "udp4" => false,
        "udp6" => true,
        _ => return Err(errors::throw_with(cx, Code::SocketBadType, &[])),
    };
    let handle = handle::fresh(cx, d)?;
    let name = if v6 { "bound lookup6" } else { "bound lookup4" };
    let family = Local::int32(if v6 { 6 } else { 4 });
    let lookup = closure(cx, d, bound_lookup, name, 2, &[lookup, family]);
    write(cx, handle, "lookup", lookup)?;
    if v6 {
        for (key, f) in [
            ("bind", It::Bind6),
            ("connect", It::Connect6),
            ("send", It::Send6),
        ] {
            let f = d.item(cx, f);
            write(cx, handle, key, f)?;
        }
    }
    Ok(handle)
}

/// The address that an empty one stands for.
fn own_address<'s>(cx: &Cx<'s>, d: D<'s>, family: i32) -> Local<'s> {
    d.item(cx, if family == 6 { It::Loop6 } else { It::Loop4 })
}

/// `handle.lookup(address, callback)`: `lookup4` or `lookup6` of node with the lookup of the options.
fn bound_lookup<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, s) = bound(cx, &args)?;
    let (lookup, family) = (s.item(cx, 1_u64), s.item(cx, 2_u64));
    let (mut address, callback) = (args.get(0), args.get(1));
    let number = family.as_int32().unwrap_or(4);
    if !cx.to_boolean(address) {
        address = own_address(cx, d, number);
    }
    if lookup.is_callable() {
        return cx.call(lookup, Local::undefined(), &[address, family, callback]);
    }
    if version_of(cx, address)? == number {
        tick(cx, d, &[callback, Local::null(), address, family])?;
        return Ok(Local::undefined());
    }
    let k = keep_of(cx, d)?;
    let dns = get(cx, k, "node:dns")?;
    call_m(cx, dns, "lookup", &[address, family, callback])
}

/// The address that `handle.lookup(address, ..)` would give in the next tick, if the lookup is that of node and the
/// address needs none.
pub(super) fn literal_of<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    handle: Local<'s>,
    address: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let lookup = read(cx, handle, "lookup")?;
    if !cx.runs_host(lookup, bound_lookup) {
        return Ok(None);
    }
    let Some(s) = Data::from(cx.closure_data(lookup)) else {
        return Ok(None);
    };
    if s.item(cx, 1_u64).is_callable() {
        return Ok(None);
    }
    let family = s.item(cx, 2_u64).as_int32().unwrap_or(4);
    if !cx.to_boolean(address) {
        return Ok(Some(own_address(cx, d, family)));
    }
    Ok((version_of(cx, address)? == family).then_some(address))
}

/// `dgram._createSocketHandle(address, port, type, fd, flags)`: a handle, or the number of an error.
fn create_socket_handle_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    warn_old(cx, d, "dgram._createSocketHandle()")?;
    bound_handle(cx, d, std::array::from_fn(|i| args.get(i)))
}

/// The same with no warning: the primary of a cluster calls it too.
pub(super) fn bound_handle<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    [address, port, kind, fd, flags]: [Local<'s>; 5],
) -> JsResult<Local<'s>> {
    let handle = new_handle(cx, d, kind, Local::undefined())?;
    let status = if let Some(number) = fd_of(fd) {
        match kind_name(number) {
            "UDP" => call_m(cx, handle, "open", &[fd])?,
            _ => Local::int32(errno("EINVAL")),
        }
    } else if cx.to_boolean(port) || cx.to_boolean(address) {
        let port = or_zero(cx, port);
        call_m(cx, handle, "bind", &[address, port, flags])?
    } else {
        Local::undefined()
    };
    if cx.to_boolean(status) {
        call_m(cx, handle, "close", &[])?;
        return Ok(status);
    }
    Ok(handle)
}

/// `isInt32(fd) && fd > 0`.
fn fd_of(fd: Local<'_>) -> Option<i32> {
    let n = fd.as_number()?;
    (n > 0.0 && n <= f64::from(i32::MAX) && n.trunc() == n).then_some(n as i32)
}

/// `guessHandleType(fd)`.
fn kind_name(fd: i32) -> &'static str {
    match ep9_os::fd_kind(fd) {
        FdKind::Tty => "TTY",
        FdKind::File => "FILE",
        FdKind::Pipe => "PIPE",
        FdKind::Tcp => "TCP",
        FdKind::Udp => "UDP",
        FdKind::Unknown => "UNKNOWN",
    }
}

/// `v || 0`.
fn or_zero<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> Local<'s> {
    match cx.to_boolean(v) {
        true => v,
        false => Local::int32(0),
    }
}

/// `healthCheck(socket)`.
pub(super) fn health_check<'s>(cx: &mut Cx<'s>, d: D<'s>, state: Local<'s>) -> JsResult<()> {
    let handle = field(cx, d, state, St::Handle)?;
    match cx.to_boolean(handle) {
        true => Ok(()),
        false => Err(errors::throw_with(cx, Code::SocketDgramNotRunning, &[])),
    }
}

/// `new ErrnoException(status, syscall)` is thrown for a status that is an error.
fn check<'s>(cx: &mut Cx<'s>, status: Local<'s>, syscall: &str) -> JsResult<()> {
    match cx.to_boolean(status) {
        true => Err(errors::throw_errno_exception(
            cx,
            super::super::uv::int(status),
            syscall,
        )),
        false => Ok(()),
    }
}

// ---- bind -------------------------------------------------------------------------------------------------------------

/// `this.bind({ port: 0, exclusive: true }, null)`.
pub(super) fn bind_any<'s>(cx: &mut Cx<'s>, socket: Local<'s>) -> JsResult<()> {
    let options = cx.new_object();
    cx.create_data_property_or_throw(options, "port", Local::int32(0))?;
    cx.create_data_property_or_throw(options, "exclusive", Local::boolean(true))?;
    call_m(cx, socket, "bind", &[options.into(), Local::null()])?;
    Ok(())
}

fn start_receiving<'s>(cx: &mut Cx<'s>, d: D<'s>, socket: Local<'s>) -> JsResult<()> {
    let state = state_of(cx, d, socket)?;
    let handle = field(cx, d, state, St::Handle)?;
    let on_message = function(cx, d, It::OnMessage, handle::on_message, "onMessage", 4)?;
    let on_error = function(cx, d, It::OnError, handle::on_error, "onError", 3)?;
    write(cx, handle, "onmessage", on_message)?;
    write(cx, handle, "onerror", on_error)?;
    call_m(cx, handle, "recvStart", &[])?;
    set(cx, state, St::Receiving, Local::boolean(true))?;
    set(cx, state, St::BindState, Local::int32(BOUND))?;
    for (f, receives) in [(St::RecvBufferSize, true), (St::SendBufferSize, false)] {
        let size = field(cx, d, state, f)?;
        if cx.to_boolean(size) {
            buffer_size(cx, d, socket, size, receives)?;
        }
    }
    Ok(())
}

fn start_listening<'s>(cx: &mut Cx<'s>, d: D<'s>, socket: Local<'s>) -> JsResult<()> {
    start_receiving(cx, d, socket)?;
    emit(cx, socket, "listening", &[])?;
    Ok(())
}

/// `replaceHandle(socket, handle)`: the handle of another socket.
fn replace_handle<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    socket: Local<'s>,
    new: Local<'s>,
) -> JsResult<()> {
    let state = state_of(cx, d, socket)?;
    let old = field(cx, d, state, St::Handle)?;
    let has_ref = call_m(cx, old, "hasRef", &[])?;
    if !cx.to_boolean(has_ref) && read(cx, new, "unref")?.is_callable() {
        call_m(cx, new, "unref", &[])?;
    }
    for name in ["lookup", "bind", "send"] {
        let f = read(cx, old, name)?;
        write(cx, new, name, f)?;
    }
    let key = d.key(cx, It::Owner)?;
    cx.put(new, key, socket)?;
    call_m(cx, old, "close", &[])?;
    set(cx, state, St::Handle, new)
}

/// The listeners of `bind(.., callback)`: the callback runs once, and not after an error.
fn on_bound<'s>(cx: &mut Cx<'s>, d: D<'s>, socket: Local<'s>, callback: Local<'s>) -> JsResult<()> {
    let none = Local::undefined();
    let remove = closure(cx, d, remove_listeners, "removeListeners", 0, &[none]);
    let listening = closure(cx, d, on_listening, "onListening", 0, &[remove, callback]);
    if let Some(s) = Data::from(cx.closure_data(remove)) {
        s.put(cx, 1_u64, listening)?;
    }
    let monitor = d.item(cx, It::ErrorMonitor);
    call_m(cx, socket, "on", &[monitor, remove])?;
    let event = cx.key("listening").value();
    call_m(cx, socket, "on", &[event, listening])?;
    Ok(())
}

fn remove_listeners<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, s) = bound(cx, &args)?;
    let monitor = d.item(cx, It::ErrorMonitor);
    call_m(cx, this, "removeListener", &[monitor, args.callee().into()])?;
    let event = cx.key("listening").value();
    let listening = s.item(cx, 1_u64);
    call_m(cx, this, "removeListener", &[event, listening])?;
    Ok(Local::undefined())
}

fn on_listening<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, s) = bound(cx, &args)?;
    let (remove, callback) = (s.item(cx, 1_u64), s.item(cx, 2_u64));
    cx.call(remove, this, &[])?;
    cx.call(callback, this, &[])?;
    Ok(Local::undefined())
}

fn already_bound(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    errors::throw_with(cx, Code::SocketAlreadyBound, &[])
}

/// The flags of `handle.bind` for the options of the socket.
fn bind_flags<'s>(cx: &mut Cx<'s>, d: D<'s>, state: Local<'s>) -> JsResult<Local<'s>> {
    let mut flags = 0;
    for (f, bit) in [
        (St::ReuseAddr, REUSE_ADDR),
        (St::Ipv6Only, V6_ONLY),
        (St::ReusePort, REUSE_PORT),
    ] {
        let on = field(cx, d, state, f)?;
        if cx.to_boolean(on) {
            flags |= bit;
        }
    }
    Ok(Local::int32(flags))
}

/// The address of `bind` with none: all interfaces.
fn any_address<'s>(cx: &mut Cx<'s>, socket: Local<'s>) -> JsResult<Local<'s>> {
    let kind = read(cx, socket, "type")?;
    let v4 = match kind.as_string() {
        Some(kind) => cx.to_rust_string(kind)? == "udp4",
        None => false,
    };
    Ok(cx.key(if v4 { "0.0.0.0" } else { "::" }).value())
}

/// `socket.bind(port, address, callback)`, `socket.bind(options, callback)`.
fn bind_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    health_check(cx, d, state)?;
    if !is(cx, d, state, St::BindState, UNBOUND)? {
        return Err(already_bound(cx));
    }
    set(cx, state, St::BindState, Local::int32(BINDING))?;
    if let Some(last) = args.len().checked_sub(1)
        && args.get(last).is_callable()
    {
        on_bound(cx, d, this, args.get(last))?;
    }
    let (mut port, mut address) = (args.get(0), args.get(1));
    let mut is_exclusive = false;
    if port.is_object() && !port.is_callable() {
        let options = port;
        if read(cx, options, "recvStart")?.is_callable() {
            replace_handle(cx, d, this, options)?;
            start_listening(cx, d, this)?;
            return Ok(this);
        }
        let fd = read(cx, options, "fd")?;
        if let Some(number) = fd_of(fd) {
            let exclusive = read(cx, options, "exclusive")?;
            let k = keep_of(cx, d)?;
            if !cx.to_boolean(exclusive) && cluster::is_worker(cx, k)? {
                let null = Local::null();
                ask_primary(cx, d, [this, state], [null, null, fd, null])?;
                return Ok(this);
            }
            let name = kind_name(number);
            if name != "UDP" {
                return Err(errors::throw_with(cx, Code::InvalidFdType, &[name]));
            }
            let handle = field(cx, d, state, St::Handle)?;
            let status = call_m(cx, handle, "open", &[fd])?;
            check(cx, status, "open")?;
            start_listening(cx, d, this)?;
            return Ok(this);
        }
        address = read(cx, options, "address")?;
        let exclusive = read(cx, options, "exclusive")?;
        is_exclusive = cx.to_boolean(exclusive);
        port = read(cx, options, "port")?;
    } else if address.is_callable() {
        address = Local::undefined();
    }
    if !cx.to_boolean(address) {
        address = any_address(cx, this)?;
    }
    let handle = field(cx, d, state, St::Handle)?;
    let exclusive = Local::boolean(is_exclusive);
    let then = closure(cx, d, bind_found, "", 2, &[this, state, port, exclusive]);
    call_m(cx, handle, "lookup", &[address, then])?;
    Ok(this)
}

/// `bindServerHandle(socket, options, errCb)`: a worker of a cluster asks the primary for a handle, and all workers
/// with one address share it.
fn ask_primary<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    [socket, state]: [Local<'s>; 2],
    [address, port, fd, flags]: [Local<'s>; 4],
) -> JsResult<()> {
    let kind = read(cx, socket, "type")?;
    let query = cx.new_object();
    for (name, v) in [
        ("address", address),
        ("port", port),
        ("addressType", kind),
        ("fd", fd),
        ("flags", flags),
    ] {
        cx.create_data_property_or_throw(query, name, v)?;
    }
    let then = closure(
        cx,
        d,
        on_primary_handle,
        "",
        2,
        &[socket, state, address, port],
    );
    let k = keep_of(cx, d)?;
    cluster::get_server(cx, k, [socket, query.into(), then])
}

/// The answer of the primary: (the number of an error, a handle).
fn on_primary_handle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, s) = bound(cx, &args)?;
    let [socket, state, address, port]: [Local<'s>; 4] =
        std::array::from_fn(|i| s.item(cx, i as u64 + 1));
    let (status, new) = (args.get(0), args.get(1));
    let handle = field(cx, d, state, St::Handle)?;
    // (closed until now)
    let is_open = cx.to_boolean(handle);
    if cx.to_boolean(status) {
        if is_open {
            let status = super::super::uv::int(status);
            let error = match address.is_null() {
                true => host::errno_error(cx, status, "open")?,
                false => host::connect_error(cx, status, "bind", address, port, None)?,
            };
            set(cx, state, St::BindState, Local::int32(UNBOUND))?;
            emit(cx, socket, "error", &[error])?;
        }
    } else if is_open {
        replace_handle(cx, d, socket, new)?;
        start_listening(cx, d, socket)?;
    } else {
        call_m(cx, new, "close", &[])?;
    }
    Ok(Local::undefined())
}

/// The address of `bind` is there: (error, ip).
fn bind_found<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, s) = bound(cx, &args)?;
    let [socket, state, port]: [Local<'s>; 3] = std::array::from_fn(|i| s.item(cx, i as u64 + 1));
    let (mut error, ip) = (args.get(0), args.get(1));
    let handle = field(cx, d, state, St::Handle)?;
    if !cx.to_boolean(handle) {
        // (closed until now)
        return Ok(Local::undefined());
    }
    if !cx.to_boolean(error) {
        let flags = bind_flags(cx, d, state)?;
        let reuse_port = field(cx, d, state, St::ReusePort)?;
        let is_exclusive = cx.to_boolean(s.item(cx, 4_u64)) || cx.to_boolean(reuse_port);
        let k = keep_of(cx, d)?;
        if !is_exclusive && cluster::is_worker(cx, k)? {
            let no_fd = Local::int32(-1);
            ask_primary(cx, d, [socket, state], [ip, port, no_fd, flags])?;
            return Ok(Local::undefined());
        }
        let number = or_zero(cx, port);
        let status = call_m(cx, handle, "bind", &[ip, number, flags])?;
        if !cx.to_boolean(status) {
            start_listening(cx, d, socket)?;
            return Ok(Local::undefined());
        }
        let status = super::super::uv::int(status);
        error = host::connect_error(cx, status, "bind", ip, port, None)?;
    }
    set(cx, state, St::BindState, Local::int32(UNBOUND))?;
    emit(cx, socket, "error", &[error])?;
    Ok(Local::undefined())
}

/// `address` of a function that does no lookup: a text that is an address of IPv4 or IPv6.
fn literal<'s>(cx: &mut Cx<'s>, address: Local<'s>, name: &str, call: &str) -> JsResult<()> {
    validate::string(cx, address, name.into())?;
    if version_of(cx, address)? != 0 {
        return Ok(());
    }
    let why = format!("must be a numeric IP address; {call} does not perform DNS resolution");
    Err(errors::invalid_arg_value(
        cx,
        &name.into(),
        address,
        &(&*why).into(),
    ))
}

/// `socket.bindSync(options)`: the address.
fn bind_sync_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    health_check(cx, d, state)?;
    let mut options = args.get(0);
    if options.is_undefined() {
        options = cx.new_object_with_proto(Local::null()).into();
    }
    validate::object(cx, options, "options".into(), 0)?;
    if !is(cx, d, state, St::BindState, UNBOUND)? {
        return Err(already_bound(cx));
    }
    let port = read(cx, options, "port")?;
    let port = match port.is_undefined_or_null() {
        true => 0,
        false => port_of(cx, port, "options.port")?,
    };
    let port = Local::int32(port.into());
    let mut address = read(cx, options, "address")?;
    if cx.to_boolean(address) {
        literal(cx, address, "options.address", "bindSync")?;
    } else {
        address = any_address(cx, this)?;
    }
    set(cx, state, St::BindState, Local::int32(BINDING))?;
    let flags = bind_flags(cx, d, state)?;
    let handle = field(cx, d, state, St::Handle)?;
    let status = call_m(cx, handle, "bind", &[address, port, flags])?;
    if cx.to_boolean(status) {
        set(cx, state, St::BindState, Local::int32(UNBOUND))?;
        let status = super::super::uv::int(status);
        let e = host::connect_error(cx, status, "bind", address, port, None)?;
        return Err(cx.throw(e));
    }
    start_receiving(cx, d, this)?;
    emit_later(cx, d, this, "listening", None, true)?;
    call_m(cx, this, "address", &[])
}

// ---- the calls that wait for the bind -----------------------------------------------------------------------------------

/// `enqueue(socket, call)`: `call` runs at 'listening'.
pub(super) fn enqueue<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    socket: Local<'s>,
    state: Local<'s>,
    call: Local<'s>,
) -> JsResult<()> {
    let mut queue = field(cx, d, state, St::Queue)?;
    if queue.is_undefined() {
        queue = cx.new_array().into();
        set(cx, state, St::Queue, queue)?;
        let monitor = d.item(cx, It::ErrorMonitor);
        let f = function(
            cx,
            d,
            It::OnListenError,
            on_listen_error,
            "onListenError",
            1,
        )?;
        call_m(cx, socket, "once", &[monitor, f])?;
        let event = cx.key("listening").value();
        let f = function(
            cx,
            d,
            It::OnListenSuccess,
            on_listen_success,
            "onListenSuccess",
            0,
        )?;
        call_m(cx, socket, "once", &[event, f])?;
    }
    push(cx, queue, call)
}

/// `queue.push(call)`.
fn push<'s>(cx: &mut Cx<'s>, queue: Local<'s>, call: Local<'s>) -> JsResult<()> {
    if let Some(list) = queue.as_object() {
        let at = cx.array_length(queue).unwrap_or(0);
        cx.set_index(list, at, call, true)?;
    }
    Ok(())
}

fn on_listen_success<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let monitor = d.item(cx, It::ErrorMonitor);
    let f = d.item(cx, It::OnListenError);
    call_m(cx, this, "removeListener", &[monitor, f])?;
    let state = state_of(cx, d, this)?;
    let queue = field(cx, d, state, St::Queue)?;
    set(cx, state, St::Queue, Local::undefined())?;
    let Some(list) = queue.as_object() else {
        return Ok(Local::undefined());
    };
    let mut i = 0;
    while i < cx.array_length(queue).unwrap_or(0) {
        cx.poll_interrupt()?;
        let call = cx.get_index(list, i)?;
        cx.call(call, Local::undefined(), &[])?;
        i += 1;
    }
    Ok(Local::undefined())
}

fn on_listen_error<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let event = cx.key("listening").value();
    let f = d.item(cx, It::OnListenSuccess);
    call_m(cx, this, "removeListener", &[event, f])?;
    let state = state_of(cx, d, this)?;
    set(cx, state, St::Queue, Local::undefined())?;
    Ok(Local::undefined())
}

// ---- connect --------------------------------------------------------------------------------------------------------------

fn is_connected_error(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    errors::throw_with(cx, Code::SocketDgramIsConnected, &[])
}

/// `socket.connect(port, address, callback)`.
fn connect_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let port = Local::int32(port_above_0(cx, args.get(0), "Port")?.into());
    let (mut address, mut callback) = (args.get(1), args.get(2));
    if address.is_callable() {
        callback = address;
        address = Local::undefined();
    }
    if address.is_undefined() {
        address = cx.key("").value();
    }
    validate::string(cx, address, "address".into())?;
    let state = state_of(cx, d, this)?;
    if !is(cx, d, state, St::ConnectState, DISCONNECTED)? {
        return Err(is_connected_error(cx));
    }
    set(cx, state, St::ConnectState, Local::int32(CONNECTING))?;
    if is(cx, d, state, St::BindState, UNBOUND)? {
        bind_any(cx, this)?;
    }
    let call = closure(
        cx,
        d,
        connect_now,
        "bound _connect",
        0,
        &[this, port, address, callback],
    );
    if !is(cx, d, state, St::BindState, BOUND)? {
        enqueue(cx, d, this, state, call)?;
    } else {
        cx.call(call, Local::undefined(), &[])?;
    }
    Ok(Local::undefined())
}

/// node's `_connect`.
fn connect_now<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, s) = bound(cx, &args)?;
    let all: [Local<'s>; 4] = std::array::from_fn(|i| s.item(cx, i as u64 + 1));
    let [socket, _, address, callback] = all;
    let state = state_of(cx, d, socket)?;
    if cx.to_boolean(callback) {
        let event = cx.key("connect").value();
        call_m(cx, socket, "once", &[event, callback])?;
    }
    let then = closure(cx, d, connect_found, "afterDns", 2, &all);
    let handle = field(cx, d, state, St::Handle)?;
    call_m(cx, handle, "lookup", &[address, then])?;
    Ok(Local::undefined())
}

/// node's `doConnect`: (error, ip).
fn connect_found<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, s) = bound(cx, &args)?;
    let [socket, port, address, callback]: [Local<'s>; 4] =
        std::array::from_fn(|i| s.item(cx, i as u64 + 1));
    let (mut error, ip) = (args.get(0), args.get(1));
    let state = state_of(cx, d, socket)?;
    let handle = field(cx, d, state, St::Handle)?;
    if !cx.to_boolean(handle) {
        return Ok(Local::undefined());
    }
    if !cx.to_boolean(error) && is_send_blocked(cx, d, state, ip)? {
        error = host::blocked_error(cx, ip)?;
    }
    if !cx.to_boolean(error) {
        let status = call_m(cx, handle, "connect", &[ip, port])?;
        if cx.to_boolean(status) {
            let status = super::super::uv::int(status);
            error = host::connect_error(cx, status, "connect", address, port, None)?;
        }
    }
    if cx.to_boolean(error) {
        set(cx, state, St::ConnectState, Local::int32(DISCONNECTED))?;
        let f = function(cx, d, It::ConnectFailedNt, connect_failed_nt, "", 0)?;
        tick(cx, d, &[f, socket, callback, error])?;
        return Ok(Local::undefined());
    }
    set(cx, state, St::ConnectState, Local::int32(CONNECTED))?;
    emit_later(cx, d, socket, "connect", None, false)?;
    Ok(Local::undefined())
}

/// `state.sendBlockList?.check(ip)`.
fn is_send_blocked<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    state: Local<'s>,
    ip: Local<'s>,
) -> JsResult<bool> {
    let list = field(cx, d, state, St::SendBlockList)?;
    if list.is_undefined_or_null() {
        return Ok(false);
    }
    let version = version_of(cx, ip)?;
    is_blocked(cx, list, ip, version)
}

fn connect_failed_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (socket, callback, error) = (args.get(0), args.get(1), args.get(2));
    if cx.to_boolean(callback) {
        let event = cx.key("connect").value();
        call_m(cx, socket, "removeListener", &[event, callback])?;
        cx.call(callback, Local::undefined(), &[error])?;
    } else {
        emit(cx, socket, "error", &[error])?;
    }
    Ok(Local::undefined())
}

/// `socket.connectSync(port, address)`.
fn connect_sync_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    health_check(cx, d, state)?;
    let port = Local::int32(port_above_0(cx, args.get(0), "Port")?.into());
    if !is(cx, d, state, St::ConnectState, DISCONNECTED)? {
        return Err(is_connected_error(cx));
    }
    let mut address = args.get(1);
    let is_empty = address.is_string() && !cx.to_boolean(address);
    if address.is_undefined_or_null() || is_empty {
        let any = any_address(cx, this)?;
        let family = if version_of(cx, any)? == 4 { 4 } else { 6 };
        address = own_address(cx, d, family);
    } else {
        literal(cx, address, "address", "connectSync")?;
    }
    if is(cx, d, state, St::BindState, UNBOUND)? {
        call_m(cx, this, "bindSync", &[])?;
    } else if !is(cx, d, state, St::BindState, BOUND)? {
        return Err(already_bound(cx));
    }
    set(cx, state, St::ConnectState, Local::int32(CONNECTING))?;
    if is_send_blocked(cx, d, state, address)? {
        set(cx, state, St::ConnectState, Local::int32(DISCONNECTED))?;
        let e = host::blocked_error(cx, address)?;
        return Err(cx.throw(e));
    }
    let handle = field(cx, d, state, St::Handle)?;
    let status = call_m(cx, handle, "connect", &[address, port])?;
    if cx.to_boolean(status) {
        set(cx, state, St::ConnectState, Local::int32(DISCONNECTED))?;
        let status = super::super::uv::int(status);
        let e = host::connect_error(cx, status, "connect", address, port, None)?;
        return Err(cx.throw(e));
    }
    set(cx, state, St::ConnectState, Local::int32(CONNECTED))?;
    emit_later(cx, d, this, "connect", None, true)?;
    Ok(Local::undefined())
}

fn not_connected(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    errors::throw_with(cx, Code::SocketDgramNotConnected, &[])
}

/// `socket.disconnect()`.
fn disconnect_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    if !is(cx, d, state, St::ConnectState, CONNECTED)? {
        return Err(not_connected(cx));
    }
    let handle = field(cx, d, state, St::Handle)?;
    let status = call_m(cx, handle, "disconnect", &[])?;
    check(cx, status, "connect")?;
    set(cx, state, St::ConnectState, Local::int32(DISCONNECTED))?;
    Ok(Local::undefined())
}

/// `socket.sendto(buffer, offset, length, port, address, callback)`.
fn sendto_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    for (i, name) in [(1, "offset"), (2, "length"), (3, "port")] {
        validate::number(cx, args.get(i), name.into(), None, None)?;
    }
    validate::string(cx, args.get(4), "address".into())?;
    let all: [Local<'s>; 6] = std::array::from_fn(|i| args.get(i));
    call_m(cx, this, "send", &all)?;
    Ok(Local::undefined())
}

// ---- close --------------------------------------------------------------------------------------------------------------------

/// `socket.close(callback)`.
fn close_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    let queue = field(cx, d, state, St::Queue)?;
    if args.get(0).is_callable() {
        let event = cx.key("close").value();
        call_m(cx, this, "on", &[event, args.get(0)])?;
    }
    if !queue.is_undefined() {
        let f = read(cx, this, "close")?;
        let call = closure(cx, d, close_again, "bound ", 0, &[f, this]);
        push(cx, queue, call)?;
        return Ok(this);
    }
    health_check(cx, d, state)?;
    stop_receiving(cx, d, state)?;
    let handle = field(cx, d, state, St::Handle)?;
    call_m(cx, handle, "close", &[])?;
    set(cx, state, St::Handle, Local::null())?;
    emit_later(cx, d, this, "close", None, false)?;
    Ok(this)
}

fn close_again<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, s) = bound(cx, &args)?;
    let (f, this) = (s.item(cx, 1_u64), s.item(cx, 2_u64));
    cx.call(f, this, &[])
}

fn stop_receiving<'s>(cx: &mut Cx<'s>, d: D<'s>, state: Local<'s>) -> JsResult<()> {
    let receiving = field(cx, d, state, St::Receiving)?;
    if cx.to_boolean(receiving) {
        let handle = field(cx, d, state, St::Handle)?;
        call_m(cx, handle, "recvStop", &[])?;
        set(cx, state, St::Receiving, Local::boolean(false))?;
    }
    Ok(())
}

struct AsyncDispose;

impl Flow for AsyncDispose {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        if at > 0 {
            got.value(cx)?;
            return Ok(flow::done(Local::undefined()));
        }
        let d = match Data::from(s.get(cx, 0)) {
            Some(d) => d,
            None => return Ok(flow::done(Local::undefined())),
        };
        let this = s.this(cx);
        let state = state_of(cx, d, this)?;
        let handle = field(cx, d, state, St::Handle)?;
        if !cx.to_boolean(handle) {
            return Ok(flow::done(Local::undefined()));
        }
        let promise = cx.intrinsic(IntrinsicId::PromisePrototype);
        let promise = cx.new_promise(promise);
        let done = cx.new_builtin_closure(settle, "", 1, promise);
        call_m(cx, this, "close", &[done.into()])?;
        Ok(flow::wait(promise, 1))
    }
}

/// `(err) => err ? reject(err) : resolve()` for the promise of the function.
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

/// `socket[Symbol.asyncDispose]()`.
fn async_dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    flow::start::<AsyncDispose>(cx, (args.callee(), this), &[d.value()]).map(Into::into)
}

// ---- the addresses ---------------------------------------------------------------------------------------------------------------

/// `{ address, family, port }` that `handle[method]` fills.
fn name_from<'s>(cx: &mut Cx<'s>, handle: Local<'s>, method: &str) -> JsResult<Local<'s>> {
    let out: Local<'s> = cx.new_object().into();
    let status = call_m(cx, handle, method, &[out])?;
    check(cx, status, method)?;
    Ok(out)
}

fn address_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    health_check(cx, d, state)?;
    let handle = field(cx, d, state, St::Handle)?;
    name_from(cx, handle, "getsockname")
}

fn remote_address_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    health_check(cx, d, state)?;
    if !is(cx, d, state, St::ConnectState, CONNECTED)? {
        return Err(not_connected(cx));
    }
    let handle = field(cx, d, state, St::Handle)?;
    name_from(cx, handle, "getpeername")
}

// ---- the options --------------------------------------------------------------------------------------------------------------------

/// `this[kStateSymbol].handle[method](...args)`; an error is thrown with the name of the method.
fn option<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    this: Local<'s>,
    method: &str,
    args: &[Local<'s>],
) -> JsResult<()> {
    let state = state_of(cx, d, this)?;
    let handle = field(cx, d, state, St::Handle)?;
    let status = call_m(cx, handle, method, args)?;
    check(cx, status, method)
}

fn set_broadcast_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let on = Local::int32(cx.to_boolean(args.get(0)).into());
    option(cx, d, this, "setBroadcast", &[on])?;
    Ok(Local::undefined())
}

/// `setTTL` and `setMulticastTTL`.
fn hops<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>, method: &str) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let ttl = args.get(0);
    validate::number(cx, ttl, "ttl".into(), None, None)?;
    option(cx, d, this, method, &[ttl])?;
    Ok(ttl)
}

fn set_ttl_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    hops(cx, this, args, "setTTL")
}

fn set_multicast_ttl_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    hops(cx, this, args, "setMulticastTTL")
}

fn set_multicast_loopback_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let on = Local::int32(cx.to_boolean(args.get(0)).into());
    option(cx, d, this, "setMulticastLoopback", &[on])?;
    Ok(args.get(0))
}

fn set_multicast_interface_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    health_check(cx, d, state)?;
    validate::string(cx, args.get(0), "interfaceAddress".into())?;
    option(cx, d, this, "setMulticastInterface", &[args.get(0)])?;
    Ok(Local::undefined())
}

/// `addMembership` and `dropMembership`.
fn membership<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    method: &str,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    health_check(cx, d, state)?;
    if !cx.to_boolean(args.get(0)) {
        return Err(errors::missing_args(cx, &["multicastAddress"]));
    }
    option(cx, d, this, method, &[args.get(0), args.get(1)])?;
    Ok(Local::undefined())
}

fn add_membership_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    membership(cx, this, args, "addMembership")
}

fn drop_membership_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    membership(cx, this, args, "dropMembership")
}

/// `addSourceSpecificMembership` and `dropSourceSpecificMembership`.
fn source<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    method: &str,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    health_check(cx, d, state)?;
    validate::string(cx, args.get(0), "sourceAddress".into())?;
    validate::string(cx, args.get(1), "groupAddress".into())?;
    let all = [args.get(0), args.get(1), args.get(2)];
    option(cx, d, this, method, &all)?;
    Ok(Local::undefined())
}

fn add_source_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    source(cx, this, args, "addSourceSpecificMembership")
}

fn drop_source_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    source(cx, this, args, "dropSourceSpecificMembership")
}

/// `ref` and `unref`.
fn hold<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>, method: &str) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    let handle = field(cx, d, state, St::Handle)?;
    if cx.to_boolean(handle) {
        call_m(cx, handle, method, &[])?;
    }
    Ok(this)
}

fn ref_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    hold(cx, this, args, "ref")
}

fn unref_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    hold(cx, this, args, "unref")
}

/// node's `bufferSize(socket, size, buffer)`: 0 asks for the size.
fn buffer_size<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    socket: Local<'s>,
    size: Local<'s>,
    receives: bool,
) -> JsResult<Local<'s>> {
    let number = size.as_number().unwrap_or(-1.0);
    if !(0.0..=f64::from(u32::MAX)).contains(&number) || number.trunc() != number {
        return Err(errors::throw_with(cx, Code::SocketBadBufferSize, &[]));
    }
    let state = state_of(cx, d, socket)?;
    let handle = field(cx, d, state, St::Handle)?;
    if id_of(cx, d, handle)?.is_none() && !handle.is_object() {
        // (node reads a field of null)
        return read(cx, handle, "bufferSize");
    }
    match buffer_of(cx, d, handle, (number as u32, receives))? {
        Ok(now) if number == 0.0 => Ok(Local::int32(now)),
        Ok(_) => Ok(size),
        Err(errno) => Err(size_error(cx, errno, receives)),
    }
}

fn set_recv_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    buffer_size(cx, d, this, args.get(0), true)?;
    Ok(Local::undefined())
}

fn set_send_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    buffer_size(cx, d, this, args.get(0), false)?;
    Ok(Local::undefined())
}

fn get_recv_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    buffer_size(cx, d, this, Local::int32(0), true)
}

fn get_send_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    buffer_size(cx, d, this, Local::int32(0), false)
}

/// `this[kStateSymbol].handle[method]()`.
fn ask<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>, method: &str) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state_of(cx, d, this)?;
    let handle = field(cx, d, state, St::Handle)?;
    call_m(cx, handle, method, &[])
}

fn queue_size_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    ask(cx, this, args, "getSendQueueSize")
}

fn queue_count_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    ask(cx, this, args, "getSendQueueCount")
}

// ---- the old names (DEP0112) ---------------------------------------------------------------------------------------------------------

/// The warning about the old names: once, for the first one of them, as `deprecate` of node does it for one code.
fn warn_old<'s>(cx: &mut Cx<'s>, d: D<'s>, what: &str) -> JsResult<()> {
    if !d.item(cx, It::Warned).is_undefined() {
        return Ok(());
    }
    let process = d.item(cx, It::Process);
    let quiet = read(cx, process, "noDeprecation")?;
    if cx.to_boolean(quiet) {
        return Ok(());
    }
    d.put(cx, It::Warned, Local::boolean(true))?;
    let message = cx.new_string(&format!("{what} is deprecated"))?.into();
    let (kind, code) = (cx.key("DeprecationWarning"), cx.key("DEP0112"));
    call_m(
        cx,
        process,
        "emitWarning",
        &[message, kind.value(), code.value()],
    )?;
    Ok(())
}

/// The field of the state with the number `n` and its old name.
fn old_field(n: u8) -> (St, &'static str) {
    match n {
        0 => (St::Handle, "Socket.prototype._handle"),
        1 => (St::Receiving, "Socket.prototype._receiving"),
        2 => (St::BindState, "Socket.prototype._bindState"),
        4 => (St::Queue, "Socket.prototype._queue"),
        _ => (St::ReuseAddr, "Socket.prototype._reuseAddr"),
    }
}

fn get_old<'s, const F: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (f, name) = old_field(F);
    warn_old(cx, d, name)?;
    let state = state_of(cx, d, this)?;
    field(cx, d, state, f)
}

fn set_old<'s, const F: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (f, name) = old_field(F);
    warn_old(cx, d, name)?;
    let state = state_of(cx, d, this)?;
    set(cx, state, f, args.get(0))?;
    Ok(Local::undefined())
}

fn old_health_check_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    warn_old(cx, d, "Socket.prototype._healthCheck()")?;
    let state = state_of(cx, d, this)?;
    health_check(cx, d, state)?;
    Ok(Local::undefined())
}

fn old_stop_receiving_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    warn_old(cx, d, "Socket.prototype._stopReceiving()")?;
    let state = state_of(cx, d, this)?;
    stop_receiving(cx, d, state)?;
    Ok(Local::undefined())
}

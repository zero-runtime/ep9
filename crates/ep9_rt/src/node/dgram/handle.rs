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
// Ported for ep9 from Node.js src/udp_wrap.cc (v24.22.1).

//! The object behind a socket of `node:dgram`: the class `UDP` of node (`src/udp_wrap.cc`, `src/handle_wrap.cc`), and
//! the way of an event of the reactor to it.
//!
//! ```text
//!  handle { lookup, onmessage, onerror, [owner_symbol] }   what a program sees
//!         { #id, #sends, #close }
//!
//!  Message ─► handle.onmessage(size, handle, buffer, rinfo) ─► socket.emit('message', buffer, rinfo)
//!  Failed  ─► handle.onmessage(errno, handle)
//!  Sent    ─► the first of #sends: req.oncomplete(status, size)
//!  the close ─► each send that waits, with ECANCELED; then #close
//! ```
//!
//! `#sends` is a list whose first item is the number of the sends at its start that are over. Behind it, 3 items for
//! each send: its request (or undefined), its size, its async context.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::Cell;
use std::io::{self, IoSlice};
use std::net::{IpAddr, SocketAddr};

use ep9_os::socket::udp::{BindFlags, Hops};
use ep9_vm::{Args, Cx, HostFn, HostTable, JsArray, JsObject, JsResult, Local};

use super::super::async_hooks::scope::{self, Held};
use super::super::buffer::{self, ViewBytes};
use super::super::errors::{self, Code, host};
use super::super::net::{errno, is_blocked, parse_ip, read, text, text_of, with_port, write};
use super::super::{shared, uv};
use super::{D, Data, It, St, field, keep_of, loaded, state_of};
use crate::net::udp::{Group, UdpEvent};

/// The number of a handle that is closed.
const CLOSED: i32 = -1;

/// So many sends at the start of `#sends` are over before the rest moves to a new list.
const MANY_OVER: u64 = 1000;

/// The flags of `handle.bind`.
pub(super) const V6_ONLY: i32 = 1;
pub(super) const REUSE_ADDR: i32 = 4;
pub(super) const REUSE_PORT: i32 = 64;

// ---- the classes ------------------------------------------------------------------------------------------------

fn table(t: &mut HostTable) {
    t.file("node:dgram");
    t.function_class("UDP", 0, construct);
    let rows: [(&'static str, HostFn); 29] = [
        ("getAsyncId", get_async_id),
        ("close", close),
        ("hasRef", has_ref),
        ("ref", set_ref::<true>),
        ("unref", set_ref::<false>),
        ("recvStart", recv_start),
        ("recvStop", recv_stop),
        ("getSendQueueSize", get_queue::<false>),
        ("getSendQueueCount", get_queue::<true>),
        ("open", open),
        ("bind", bind::<false>),
        ("connect", connect::<false>),
        ("send", send::<false>),
        ("bind6", bind::<true>),
        ("connect6", connect::<true>),
        ("send6", send::<true>),
        ("disconnect", disconnect),
        ("getpeername", name_of::<true>),
        ("getsockname", name_of::<false>),
        ("addMembership", membership::<true>),
        ("dropMembership", membership::<false>),
        ("addSourceSpecificMembership", source_membership::<true>),
        ("dropSourceSpecificMembership", source_membership::<false>),
        ("setMulticastInterface", set_interface),
        ("setMulticastTTL", set_hops::<{ HOPS_MULTICAST }>),
        ("setMulticastLoopback", set_hops::<{ HOPS_LOOP }>),
        ("setBroadcast", set_broadcast),
        ("setTTL", set_hops::<{ HOPS_TTL }>),
        ("bufferSize", buffer_size),
    ];
    for (name, f) in rows {
        t.method(name, 0, f);
    }
    t.getter("fd", get_fd);
    t.accessor("owner", get_owner, set_owner);
}

fn send_table(t: &mut HostTable) {
    t.file("node:dgram");
    t.function_class("SendWrap", 0, construct_send);
}

/// Makes the classes, and the objects that each new handle and each `rinfo` are copies of.
pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, d: D<'s>) -> JsResult<()> {
    let class = cx.new_host_class(table, d.value(), None)?;
    d.put(cx, It::Udp, class)?;
    let proto = read(cx, class.into(), "prototype")?;
    for (at, name) in [
        (It::Bind6, "bind6"),
        (It::Connect6, "connect6"),
        (It::Send6, "send6"),
    ] {
        let f = read(cx, proto, name)?;
        d.put(cx, at, f)?;
    }
    let none = Local::undefined();
    if let Some(proto) = proto.as_object() {
        let fields = [
            (d.key(cx, It::PId)?, Local::int32(CLOSED)),
            (d.key(cx, It::PSends)?, none),
            (d.key(cx, It::PClose)?, none),
        ];
        let like = cx.new_template(proto, &fields);
        d.put(cx, It::UdpModel, like)?;
    }
    let class = cx.new_host_class(send_table, d.value(), None)?;
    d.put(cx, It::SendWrap, class)?;
    let above = cx.intrinsic(ep9_vm::IntrinsicId::ObjectPrototype);
    let fields = [
        (cx.key("address"), d.item(cx, It::Loop4)),
        (cx.key("family"), d.item(cx, It::Ipv4)),
        (cx.key("port"), Local::int32(0)),
        (cx.key("size"), Local::int32(0)),
    ];
    let like = cx.new_template(above, &fields);
    d.put(cx, It::InfoModel, like)
}

/// `new UDP()`: a socket with no descriptor.
pub(super) fn fresh<'s>(cx: &mut Cx<'s>, d: D<'s>) -> JsResult<Local<'s>> {
    let id = shared(cx)?.lp.socks(|net| net.udp_new());
    let none = Local::undefined();
    let like = d.object(cx, It::UdpModel)?;
    let Some(handle) = cx.new_object_from(like, &[Local::int32(id as i32), none, none]) else {
        return Err(cx.throw_type_error("ep9_rt: the model of a handle is missing"));
    };
    let handles = d.object(cx, It::Handles)?;
    cx.set_index(handles, u64::from(id), handle, true)?;
    scope::hold(cx, Held::Socket(id), "UDPWRAP", handle)?;
    Ok(handle.into())
}

fn construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(cx.throw_type_error("Class constructor UDP cannot be invoked without 'new'"));
    }
    let d = Data::of(cx, &args)?;
    fresh(cx, d)
}

fn construct_send<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(nt) = nt.as_object() else {
        return Err(
            cx.throw_type_error("Class constructor SendWrap cannot be invoked without 'new'")
        );
    };
    let o = cx.ordinary_create_from_constructor(nt, ep9_vm::IntrinsicId::ObjectPrototype)?;
    Ok(o.into())
}

// ---- the number of a handle ---------------------------------------------------------------------------------------

/// The id of the socket of `handle`: `None` for another object and for a handle that is closed.
#[inline]
pub(super) fn id_of<'s>(cx: &mut Cx<'s>, d: D<'s>, handle: Local<'s>) -> JsResult<Option<u32>> {
    let key = d.key(cx, It::PId)?;
    let id = cx.private_get(handle, key).and_then(|v| v.as_int32());
    Ok(id.and_then(|id| u32::try_from(id).ok()))
}

/// The record and the id of a method's receiver. `None`: it is closed.
fn this_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(D<'s>, Option<u32>)> {
    let d = Data::of(cx, args)?;
    let key = d.key(cx, It::PId)?;
    match cx.private_get(this, key).and_then(|v| v.as_int32()) {
        Some(id) => Ok((d, u32::try_from(id).ok())),
        None => Err(cx.throw_type_error("Illegal invocation")),
    }
}

/// The status of a call: 0, or node's `errno`.
fn status(r: io::Result<()>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => uv::of(&e).1,
    }
}

/// The status of `f` for the socket of `this`: EBADF for a closed one.
fn with_socket<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    f: impl FnOnce(&mut crate::net::Net, u32) -> io::Result<()>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, args)?;
    let r = match id {
        Some(id) => shared(cx)?.lp.socks(|net| f(net, id)),
        None => Err(crate::net::sock::no_socket()),
    };
    Ok(Local::int32(status(r)))
}

fn invalid() -> io::Error {
    crate::net::sock::invalid()
}

/// A value as a text of C: undefined is "undefined".
fn text_at<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    cx.to_rust_string(v)
}

// ---- HandleWrap -----------------------------------------------------------------------------------------------------

/// A number for the handle. It is not that of `node:async_hooks`.
fn get_async_id<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    Ok(Local::int32(id.map_or(-1, |id| id as i32 + 2)))
}

fn close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, id) = this_of(cx, this, &args)?;
    if let Some(id) = id {
        if args.get(0).is_callable() {
            let key = d.key(cx, It::PClose)?;
            cx.private_set(this, key, args.get(0));
        }
        let key = d.key(cx, It::PId)?;
        cx.private_set(this, key, Local::int32(CLOSED));
        shared(cx)?.lp.udp_close(id);
    }
    Ok(Local::undefined())
}

fn set_ref<'s, const ON: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    if let Some(id) = id {
        shared(cx)?.lp.socks(|net| net.udp_set_ref(id, ON));
    }
    Ok(Local::undefined())
}

fn has_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let has = match id {
        Some(id) => shared(cx)?.lp.socks(|net| net.udp_has_ref(id)),
        None => false,
    };
    Ok(Local::boolean(has))
}

/// (node gives undefined for another receiver: `Object.getPrototypeOf(handle).fd`)
fn get_fd<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    Ok(match id_of(cx, d, this)? {
        Some(id) => {
            let fd = shared(cx)?.lp.socks(|net| net.udp_fd(id));
            Local::int32(if fd < 0 { errno("EBADF") } else { fd })
        }
        None => Local::int32(errno("EBADF")),
    })
}

fn get_owner<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, It::Owner)?;
    cx.get_v(this, key)
}

fn set_owner<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, It::Owner)?;
    cx.put(this, key, args.get(0))?;
    Ok(args.get(0))
}

// ---- bind, connect, the options -----------------------------------------------------------------------------------------

/// The address of a call: `sockaddr_for_family`.
fn address_of<'s>(
    cx: &mut Cx<'s>,
    address: Local<'s>,
    port: Local<'s>,
    v6: bool,
) -> JsResult<io::Result<SocketAddr>> {
    let address = text_at(cx, address)?;
    let port = cx.to_uint32(port)? as u16;
    Ok(match parse_ip(&address) {
        Some((ip, scope)) if ip.is_ipv6() == v6 => Ok(with_port(ip, scope, port)),
        _ => Err(invalid()),
    })
}

/// `handle.bind(address, port, flags)`.
fn bind<'s, const V6: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let addr = address_of(cx, args.get(0), args.get(1), V6)?;
    let bits = cx.to_uint32(args.get(2))? as i32;
    let flags = BindFlags {
        v6_only: bits & V6_ONLY != 0,
        reuse_addr: bits & REUSE_ADDR != 0,
        reuse_port: bits & REUSE_PORT != 0,
    };
    with_socket(cx, this, &args, |net, id| {
        let addr = addr?;
        // (`uv__udp_bind`: an address of IPv4 takes no such flag)
        if flags.v6_only && !addr.is_ipv6() {
            return Err(invalid());
        }
        net.udp_bind(id, &addr, flags)
    })
}

/// `handle.open(fd)`.
fn open<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = cx.to_int32(args.get(0))?;
    with_socket(cx, this, &args, |net, id| {
        #[cfg(unix)]
        return net.udp_open(id, fd);
        // (Windows: the number of a file is ours, no socket of the system has one)
        #[cfg(not(unix))]
        {
            let _ = (net, id, fd);
            Err(invalid())
        }
    })
}

/// `handle.connect(address, port)`.
fn connect<'s, const V6: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let addr = address_of(cx, args.get(0), args.get(1), V6)?;
    with_socket(cx, this, &args, |net, id| net.udp_connect(id, &addr?))
}

fn disconnect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    with_socket(cx, this, &args, |net, id| net.udp_disconnect(id))
}

/// `handle.getsockname(out)` and `handle.getpeername(out)`: `{ address, family, port }` go into `out`.
fn name_of<'s, const PEER: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, id) = this_of(cx, this, &args)?;
    let Some(id) = id else {
        return Ok(Local::int32(status(Err(crate::net::sock::no_socket()))));
    };
    let found = shared(cx)?.lp.socks(|net| match PEER {
        true => net.udp_peer(id),
        false => net.udp_local(id),
    });
    match found {
        Ok(addr) => {
            let (out, address) = (args.get(0), text(cx, &text_of(&addr))?);
            let family = family_of(cx, d, &addr);
            write(cx, out, "address", address)?;
            write(cx, out, "family", family)?;
            write(cx, out, "port", Local::int32(addr.port().into()))?;
            Ok(Local::int32(0))
        }
        Err(e) => Ok(Local::int32(status(Err(e)))),
    }
}

fn family_of<'s>(cx: &Cx<'s>, d: D<'s>, addr: &SocketAddr) -> Local<'s> {
    d.item(
        cx,
        match addr {
            SocketAddr::V4(_) => It::Ipv4,
            SocketAddr::V6(_) => It::Ipv6,
        },
    )
}

/// An address of an argument that can be missing: `None` for undefined and null.
fn optional<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<String>> {
    match v.is_undefined_or_null() {
        true => Ok(None),
        false => text_at(cx, v).map(Some),
    }
}

/// The group of `uv_udp_set_membership` and `uv_udp_set_source_membership`.
fn group_of(group: &str, via: Option<&str>, source: Option<&str>) -> io::Result<Group> {
    let ip = |text: &str| parse_ip(text).ok_or_else(invalid);
    match (ip(group)?, source.map(ip).transpose()?) {
        ((IpAddr::V4(group), _), None | Some((IpAddr::V4(_), _))) => {
            let v4 = |found| match found {
                (IpAddr::V4(a), _) => Ok(a),
                _ => Err(invalid()),
            };
            Ok(Group::V4 {
                group,
                via: match via {
                    Some(via) => v4(ip(via)?)?,
                    None => std::net::Ipv4Addr::UNSPECIFIED,
                },
                source: source.map(|s| v4(ip(s)?)).transpose()?,
            })
        }
        ((IpAddr::V6(group), _), from) => Ok(Group::V6 {
            group,
            // (only the number of the interface counts)
            via: match via.map(ip).transpose()? {
                Some((IpAddr::V6(_), scope)) => scope,
                Some(_) => return Err(invalid()),
                None => 0,
            },
            source: match from {
                Some((IpAddr::V6(a), _)) => Some(a),
                Some(_) => return Err(invalid()),
                None => None,
            },
        }),
        _ => Err(invalid()),
    }
}

/// `handle.addMembership(group, interface)`, `handle.dropMembership(..)`.
fn membership<'s, const JOIN: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let group = text_at(cx, args.get(0))?;
    let via = optional(cx, args.get(1))?;
    with_socket(cx, this, &args, |net, id| {
        net.udp_group(id, group_of(&group, via.as_deref(), None)?, JOIN)
    })
}

/// `handle.addSourceSpecificMembership(source, group, interface)`, `handle.dropSourceSpecificMembership(..)`.
fn source_membership<'s, const JOIN: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let source = text_at(cx, args.get(0))?;
    let group = text_at(cx, args.get(1))?;
    let via = optional(cx, args.get(2))?;
    with_socket(cx, this, &args, |net, id| {
        let group = group_of(&group, via.as_deref(), Some(&source))?;
        net.udp_group(id, group, JOIN)
    })
}

fn set_interface<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let via = text_at(cx, args.get(0))?;
    with_socket(cx, this, &args, |net, id| {
        net.udp_interface(id, parse_ip(&via).ok_or_else(invalid)?)
    })
}

const HOPS_TTL: u8 = 0;
const HOPS_MULTICAST: u8 = 1;
const HOPS_LOOP: u8 = 2;

/// `handle.setTTL(n)`, `handle.setMulticastTTL(n)`, `handle.setMulticastLoopback(on)`.
fn set_hops<'s, const WHAT: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let value = cx.to_int32(args.get(0))?;
    let what = match WHAT {
        HOPS_TTL => Hops::Ttl,
        HOPS_MULTICAST => Hops::Multicast,
        _ => Hops::Loop,
    };
    with_socket(cx, this, &args, |net, id| net.udp_hops(id, what, value))
}

fn set_broadcast<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let on = cx.to_int32(args.get(0))? != 0;
    with_socket(cx, this, &args, |net, id| net.udp_broadcast(id, on))
}

/// The size of a buffer of the socket `id`, or the errno. 0 asks for it, another size sets it.
pub(super) fn buffer_of<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    handle: Local<'s>,
    (size, receives): (u32, bool),
) -> JsResult<Result<i32, i32>> {
    let (Some(id), Ok(size)) = (id_of(cx, d, handle)?, i32::try_from(size)) else {
        return Ok(Err(errno("EINVAL")));
    };
    let r = shared(cx)?
        .lp
        .socks(|net| net.udp_buffer(id, receives, size));
    Ok(r.map_err(|e| uv::of(&e).1))
}

/// `handle.bufferSize(size, receives, ctx)`: undefined, and the error is in `ctx`.
fn buffer_size<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let size = cx.to_uint32(args.get(0))?;
    let receives = cx.to_boolean(args.get(1));
    match buffer_of(cx, d, this, (size, receives))? {
        // (the system gives the size that it has now for 0; a size that was set comes back as it is)
        Ok(now) => Ok(Local::number(f64::from(if size == 0 {
            now as u32
        } else {
            size
        }))),
        Err(errno) => {
            let (code, message) = uv::code_and_text(errno);
            let (code, message) = (text(cx, &code)?, text(cx, &message)?);
            let syscall = text(cx, size_call(receives))?;
            let ctx = args.get(2);
            write(cx, ctx, "errno", Local::int32(errno))?;
            write(cx, ctx, "code", code)?;
            write(cx, ctx, "message", message)?;
            write(cx, ctx, "syscall", syscall)?;
            Ok(Local::undefined())
        }
    }
}

/// The name of libuv's function for a buffer.
pub(super) fn size_call(receives: bool) -> &'static str {
    match receives {
        true => "uv_recv_buffer_size",
        false => "uv_send_buffer_size",
    }
}

// ---- send and receive -----------------------------------------------------------------------------------------------------

/// `handle.getSendQueueSize()` and `handle.getSendQueueCount()`.
fn get_queue<'s, const COUNT: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    Ok(match id {
        Some(id) => {
            let (bytes, count) = shared(cx)?.lp.socks(|net| net.udp_queue(id));
            Local::number(if COUNT { count } else { bytes } as f64)
        }
        None => Local::int32(errno("EBADF")),
    })
}

/// `handle.recvStart()`.
fn recv_start<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, id) = this_of(cx, this, &args)?;
    let r = match id {
        Some(id) => shared(cx)?
            .lp
            .socks_at(|net, rt| net.udp_read_start(id, rt)),
        None => Err(crate::net::sock::no_socket()),
    };
    Ok(Local::int32(status(r)))
}

fn recv_stop<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    with_socket(cx, this, &args, |net, id| {
        net.udp_read_stop(id);
        Ok(())
    })
}

/// Is `f` our `handle.send`? Then the family that it sends to.
#[inline]
pub(super) fn own_send<'s>(cx: &Cx<'s>, f: Local<'s>) -> Option<bool> {
    if cx.runs_host(f, send::<false>) {
        return Some(false);
    }
    cx.runs_host(f, send::<true>).then_some(true)
}

/// Sends `bytes` from the socket `id` to `to`. `Ok(false)`: it waits, and [`wait_send`] must keep its request.
#[inline]
pub(super) fn send_bytes<'s>(
    cx: &mut Cx<'s>,
    id: u32,
    bytes: &[u8],
    to: Option<&SocketAddr>,
) -> JsResult<Result<bool, i32>> {
    let r = shared(cx)?.lp.udp_send(id, &[IoSlice::new(bytes)], to);
    Ok(r.map_err(|e| uv::of(&e).1))
}

/// Puts a send of `size` bytes behind those of `handle` that wait. `req`: undefined for one with no callback.
pub(super) fn wait_send<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    handle: Local<'s>,
    req: Local<'s>,
    size: usize,
) -> JsResult<()> {
    let kept = match req.is_object() {
        true => scope::keep(cx, "UDPSENDWRAP", req)?,
        false => Local::undefined(),
    };
    let key = d.key(cx, It::PSends)?;
    let list = cx.private_get(handle, key).and_then(|v| v.as_array());
    let list = match list {
        Some(list) => list,
        None => {
            let list = cx.new_record(&[Local::int32(0)]);
            cx.private_set(handle, key, list);
            list
        }
    };
    let at = cx.array_length(list).unwrap_or(1);
    for (i, v) in (at..).zip([req, Local::number(size as f64), kept]) {
        cx.create_data_property_index_or_throw(list, i, v)?;
    }
    Ok(())
}

/// The oldest send of `handle` that waits: its request, its size, its context. It waits no more.
fn next_send<'s>(cx: &mut Cx<'s>, d: D<'s>, handle: Local<'s>) -> JsResult<Option<[Local<'s>; 3]>> {
    let key = d.key(cx, It::PSends)?;
    let Some(list) = cx.private_get(handle, key).and_then(|v| v.as_array()) else {
        return Ok(None);
    };
    let over = cx.dense_element(list, 0).and_then(|v| v.as_number());
    let over = over.unwrap_or(0.0) as u64;
    let at = 1 + over * 3;
    let mut found = [Local::undefined(); 3];
    for (i, v) in (at..).zip(found.iter_mut()) {
        *v = cx.dense_element(list, i).unwrap_or(Local::undefined());
        cx.set_dense_item(list, i, Local::undefined());
    }
    let (next, end) = (at + 3, cx.array_length(list).unwrap_or(0));
    if next >= end {
        cx.private_set(handle, key, Local::undefined());
    } else if over >= MANY_OVER && next > end / 2 {
        // (a queue that always has something in it would grow without an end)
        let rest = cx.new_record(&[Local::int32(0)]);
        for (to, from) in (1..).zip(next..end) {
            let v = cx.dense_element(list, from).unwrap_or(Local::undefined());
            cx.create_data_property_index_or_throw(rest, to, v)?;
        }
        cx.private_set(handle, key, rest);
    } else {
        cx.set_dense_item(list, 0, Local::number((over + 1) as f64));
    }
    Ok(Some(found))
}

/// `handle.send(req, list, list.length, port, address, hasCallback)`, or with no address for a connected socket: the size
/// plus 1 if it is out, 0 if it waits (`req.oncomplete` hears of it), or an errno.
fn send<'s, const V6: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, id) = this_of(cx, this, &args)?;
    let Some(id) = id else {
        return Ok(Local::int32(errno("EBADF")));
    };
    let has_address = args.len() >= 6;
    let (req, list) = (args.get(0), args.get(1));
    let count = cx.to_uint32(args.get(2))?;
    let mut bytes = Vec::new();
    for i in 0..u64::from(count) {
        cx.poll_interrupt()?;
        let chunk = match list.as_object() {
            Some(list) => cx.get_index(list, i)?,
            None => Local::undefined(),
        };
        ViewBytes::of(cx, chunk)?.read_into(cx, &mut bytes)?;
    }
    let to = match has_address {
        true => match address_of(cx, args.get(4), args.get(3), V6)? {
            Ok(to) => Some(to),
            Err(e) => return Ok(Local::int32(status(Err(e)))),
        },
        false => None,
    };
    Ok(match send_bytes(cx, id, &bytes, to.as_ref())? {
        Ok(true) => Local::number(bytes.len() as f64 + 1.0),
        Ok(false) => {
            let wants = cx.to_boolean(args.get(if has_address { 5 } else { 3 }));
            let req = if wants { req } else { Local::undefined() };
            wait_send(cx, d, this, req, bytes.len())?;
            Local::int32(0)
        }
        Err(errno) => Local::int32(errno),
    })
}

/// Tells the request of the oldest send that waited its status.
fn sent<'s>(cx: &mut Cx<'s>, d: D<'s>, handle: Local<'s>, status: i32) -> JsResult<()> {
    let Some([req, size, kept]) = next_send(cx, d, handle)? else {
        return Ok(());
    };
    if !req.is_object() {
        return Ok(());
    }
    let out = scope::run(cx, kept, |cx| {
        let done = read(cx, req, "oncomplete")?;
        if done.is_callable() {
            cx.call(done, req, &[Local::int32(status), size])?;
        }
        Ok(())
    });
    scope::over(cx, kept);
    out
}

/// A datagram of the socket of `handle` with `size` bytes.
fn received<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    handle: Local<'s>,
    size: usize,
    from: &SocketAddr,
) -> JsResult<()> {
    let k = keep_of(cx, d)?;
    let rt = shared(cx)?;
    // (the bytes are in the table of the sockets until its next call: first the copy, then JS;
    //  release the borrow of `Loop::net` before `buffer_view` touches `K.mods`)
    let array = cx.intrinsic(ep9_vm::IntrinsicId::ArrayBufferPrototype);
    let (raw, len) = rt.lp.socks(|net| {
        let slice = net.udp_bytes(size);
        cx.new_array_buffer_with(array, slice)
            .map(|raw| (raw, slice.len() as u64))
    })?;
    let bytes = buffer::buffer_view(cx, k, raw, 0, len)?;
    let f = read(cx, handle, "onmessage")?;
    let ours = cx.runs_host(f, on_message);
    let values = [
        text(cx, &text_of(from))?,
        family_of(cx, d, from),
        Local::int32(from.port().into()),
        Local::int32(size as i32),
    ];
    if ours {
        let like = d.object(cx, It::InfoModel)?;
        if let Some(info) = cx.new_object_from(like, &values) {
            return message(cx, d, handle, bytes, info.into(), from.is_ipv6());
        }
    }
    if !f.is_callable() {
        return Ok(());
    }
    // (`size` comes from node's `onMessage`)
    let info = cx.new_object();
    for (key, v) in ["address", "family", "port"].into_iter().zip(values) {
        cx.create_data_property_or_throw(info, key, v)?;
    }
    let args = [Local::int32(size as i32), handle, bytes, info.into()];
    cx.call(f, handle, &args)?;
    Ok(())
}

/// The part of node's `onMessage` behind the error.
fn message<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    handle: Local<'s>,
    bytes: Local<'s>,
    info: Local<'s>,
    v6: bool,
) -> JsResult<()> {
    let key = d.key(cx, It::Owner)?;
    let socket = cx.get_v(handle, key)?;
    let state = state_of(cx, d, socket)?;
    if !state.is_undefined_or_null() {
        let list = field(cx, d, state, St::ReceiveBlockList)?;
        if !list.is_undefined_or_null() {
            let address = read(cx, info, "address")?;
            if is_blocked(cx, list, address, if v6 { 6 } else { 4 })? {
                return Ok(());
            }
        }
    }
    let event = cx.key("message").value();
    super::super::net::call_m(cx, socket, "emit", &[event, bytes, info])?;
    Ok(())
}

/// node's `onMessage(nread, handle, buf, rinfo)`, for a program that calls it.
pub(super) fn on_message<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (handle, bytes, info) = (args.get(1), args.get(2), args.get(3));
    let n = args.get(0).as_number().unwrap_or(0.0);
    if n < 0.0 {
        let key = d.key(cx, It::Owner)?;
        let socket = cx.get_v(handle, key)?;
        let e = host::errno_error(cx, n as i32, "recvmsg")?;
        return super::super::net::emit(cx, socket, "error", &[e]);
    }
    let size = read(cx, bytes, "length")?;
    write(cx, info, "size", size)?;
    let family = read(cx, info, "family")?;
    let v6 = cx.is_strictly_equal(family, d.item(cx, It::Ipv6));
    message(cx, d, handle, bytes, info, v6)?;
    Ok(Local::undefined())
}

/// node's `onError(nread, handle, error)`.
pub(super) fn on_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, It::Owner)?;
    let socket = cx.get_v(args.get(1), key)?;
    super::super::net::emit(cx, socket, "error", &[args.get(2)])
}

// ---- the events --------------------------------------------------------------------------------------------------------------

/// The handle of the socket `id`.
fn handle_at<'s>(cx: &mut Cx<'s>, d: D<'s>, id: u32) -> JsResult<Local<'s>> {
    let handles = d.object(cx, It::Handles)?;
    // (the other sockets of the process have ids of the same row: with many of them the list is no dense one)
    match cx.dense_element(handles, u64::from(id)) {
        Some(handle) => Ok(handle),
        None => cx.get_index(handles, u64::from(id)),
    }
}

/// Puts the sockets that are open and have a reference at the end of `out` (`process._getActiveHandles`).
pub(crate) fn active<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    out: Local<'s, JsArray>,
) -> JsResult<()> {
    let Some(d) = loaded(cx, k)? else {
        return Ok(());
    };
    let refed = shared(cx)?.lp.socks(|net| net.udp_refed());
    for id in refed {
        let handle = handle_at(cx, d, id)?;
        let key = d.key(cx, It::Owner)?;
        let owner = cx.get_v(handle, key)?;
        let shown = if owner.is_object() { owner } else { handle };
        let at = cx.array_length(out).unwrap_or(0);
        cx.create_data_property_index_or_throw(out, at, shown)?;
    }
    Ok(())
}

/// An event of the socket `id`, in a turn of its own (`turn.rs`).
pub(crate) fn deliver<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    event: UdpEvent,
) -> JsResult<()> {
    let Some(d) = loaded(cx, k)? else {
        return Ok(());
    };
    let handle = handle_at(cx, d, id)?;
    if !handle.is_object() {
        return Ok(());
    }
    match event {
        UdpEvent::Message(size, from) => scope::run_held(cx, Held::Socket(id), |cx| {
            received(cx, d, handle, size, &from)
        }),
        UdpEvent::Failed(e) => scope::run_held(cx, Held::Socket(id), |cx| {
            let f = read(cx, handle, "onmessage")?;
            if f.is_callable() {
                let none = Local::undefined();
                cx.call(f, handle, &[Local::int32(uv::of(&e).1), handle, none, none])?;
            }
            Ok(())
        }),
        UdpEvent::Sent(r) => sent(cx, d, handle, status(r)),
    }
}

/// The end of the closed socket `id`, one step for each call: a send that waited, or last (then `more` is false)
/// the callback of the close.
pub(crate) fn closed<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    more: &Cell<bool>,
) -> JsResult<()> {
    let rt = shared(cx)?;
    let Some(d) = loaded(cx, k)? else {
        more.set(false);
        return Ok(());
    };
    let handle = handle_at(cx, d, id)?;
    if let Some(r) = rt.lp.socks(|net| net.udp_cancelled(id)) {
        return match handle.is_object() {
            true => sent(cx, d, handle, status(r)),
            false => Ok(()),
        };
    }
    more.set(false);
    if !handle.is_object() {
        return Ok(());
    }
    let key = d.key(cx, It::PClose)?;
    let done = cx.private_get(handle, key).unwrap_or(Local::undefined());
    let end = |cx: &mut Cx<'s>| {
        scope::let_go(cx, Held::Socket(id));
        let handles = d.object(cx, It::Handles)?;
        cx.set_index(handles, u64::from(id), Local::null(), true)?;
        if done.is_callable() {
            cx.call(done, handle, &[])?;
        }
        Ok(())
    };
    // (`HandleWrap::OnClose`: with no callback there is no event for a hook)
    match done.is_callable() {
        true => scope::run_held(cx, Held::Socket(id), end),
        false => end(cx),
    }
}

/// Throws `ERR_SOCKET_BUFFER_SIZE` for an errno of [`buffer_of`].
pub(super) fn size_error(cx: &mut Cx<'_>, errno: i32, receives: bool) -> ep9_vm::Throw {
    errors::throw_system_error_of(cx, Code::SocketBufferSize, errno, size_call(receives))
}

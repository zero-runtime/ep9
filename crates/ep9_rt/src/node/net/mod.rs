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
// Ported for ep9 from Node.js lib/net.js and lib/internal/net.js (v24.22.1).

//! `node:net`: a port of `lib/net.js`, `lib/internal/net.js`, `lib/internal/blocklist.js`,
//! `lib/internal/socketaddress.js` and the parts of `lib/internal/stream_base_commons.js` that they use, from
//! node v24.22.1 (MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  Socket (socket.rs, connect.rs)   Server (server.rs)     JS objects, host classes
//!      │ _handle                        │ _handle
//!      ▼                                ▼
//!  TCP, Pipe (handle.rs)            its id, its requests that did not end, `onread`, `onconnection`
//!      │ id
//!      ▼
//!  crate::net::sock                 descriptors, bytes: Rust only
//!      │ Task::Net(id), Task::NetClosed(id)
//!      ▼
//!  deliver(), closed()              one turn for each event (turn.rs)
//! ```
//!
//! | File | What |
//! |---|---|
//! | `mod.rs` | the record of the module, its exports, small helpers |
//! | `handle.rs` | the classes `TCP` and `Pipe` of `socket._handle`, and the events of the reactor |
//! | `socket.rs` | the class `Socket`: reads, writes, the end |
//! | `connect.rs` | `socket.connect`, with the lookup and the choice between IPv4 and IPv6 |
//! | `server.rs` | the class `Server`, `BoundSocket` |
//! | `address.rs` | `isIP`, the text of an address, `SocketAddress` |
//! | `blocklist.rs` | `BlockList` |
//! | `child.rs` | what `node:child_process` and `node:cluster` have of this module |
//!
//! All JS values live in one record ([`N`]), the closure data of each function here (H40 rule 4), kept as
//! `K.mods["ep9:net"]`. No borrow of the socket table lives across a call into JS (H40 rule 12).
//!
//! Not here: a socket that goes to another thread (`postMessage` with a transfer list), `cluster`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod address;
mod blocklist;
pub(super) mod child;
mod connect;
mod handle;
mod server;
mod socket;

use std::rc::Rc;

use ep9_vm::{Args, Cx, HostFn, HostTable, JsArray, JsFunction, JsKey, JsObject, JsResult, Local};

pub(super) use address::{ip_version, parse_ip, text_of, text_of_ip, version_of, with_port};
pub(super) use blocklist::check_text as is_blocked;
pub(crate) use blocklist::{BlockLists, SharedBlockList};
pub(crate) use handle::{active, closed, deliver};
pub(super) use handle::{
    consume, id_of, make_tls_classes, new_client, of_stream, release, secure, stream_ended,
    takes_engine,
};

use super::{errors, get, shared};
use crate::keep;
use crate::state::Shared;

/// The record of this module among the modules: no id of a module.
pub(super) const RECORD: &str = "ep9:net";

/// Serialized data for `net.BlockList` and `net.SocketAddress` across `structuredClone` / `postMessage`.
pub(crate) enum ClonedNet {
    BlockList(SharedBlockList),
    SocketAddress {
        ip: std::net::IpAddr,
        port: u16,
        flow: u32,
    },
}

/// Captures a `net.BlockList` or `net.SocketAddress` for `structuredClone` / `postMessage`.
pub(crate) fn to_wire<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    o: Local<'s, JsObject>,
    private: bool,
) -> JsResult<Option<ClonedNet>> {
    if !private {
        return Ok(None);
    }
    let Some(n) = N::loaded(cx, k)? else {
        return Ok(None);
    };
    if let Some(shared) = blocklist::to_clone(cx, n, o.into())? {
        return Ok(Some(ClonedNet::BlockList(shared)));
    }
    if let Some((ip, port, flow)) = address::to_clone(cx, n, o.into())? {
        return Ok(Some(ClonedNet::SocketAddress { ip, port, flow }));
    }
    Ok(None)
}

/// Rebuilds a `net.BlockList` or `net.SocketAddress` in the receiving realm.
pub(crate) fn from_wire<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    item: &ClonedNet,
) -> JsResult<Local<'s>> {
    let n = match N::loaded(cx, k)? {
        Some(n) => n,
        None => {
            get(cx, k, "node:net")?;
            N::loaded(cx, k)?
                .ok_or_else(|| cx.throw_type_error("ep9_rt: node:net record is missing"))?
        }
    };
    match item {
        ClonedNet::BlockList(shared) => blocklist::from_clone(cx, n, shared),
        ClonedNet::SocketAddress { ip, port, flow } => address::from_clone(cx, n, ip, *port, *flow),
    }
}

/// The address of the text `ip` with `port`.
pub(super) fn socket_address(ip: &str, port: u16) -> Option<std::net::SocketAddr> {
    let (ip, scope) = address::parse_ip(ip)?;
    Some(address::with_port(ip, scope, port))
}

/// Is `v` a `BlockList`? (There is none before a program loads this module.)
pub(super) fn is_block_list<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<bool> {
    match N::loaded(cx, k)? {
        Some(n) => blocklist::is_list(cx, n, v),
        None => Ok(false),
    }
}

/// The end of a stream as a status (`UV_EOF`, one number on all systems).
pub(super) const EOF: i32 = -4095;

/// The number of node's `errno` for a code, on this system. It reads a text of many lines: not for what each
/// connection does.
pub(super) fn errno(code: &str) -> i32 {
    super::uv::number_of(code)
}

macro_rules! items {
    ($($name:ident)*) => {
        /// The places of the record.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub(super) enum It { $($name),* }
        const ITEMS: usize = [$(It::$name),*].len();
    };
}

items! {
    Keep Process
    // id of a socket ─► its handle
    Handles
    // symbols
    AsyncId KHandle KLastQueue KTimeout KBuffer KBufferCb KBufferGen KNoDelay KKeepAlive KKaDelay
    KKaInterval KKaCount KTos KBytesRead KBytesWritten KBoundSource KBoundPath Normalized Owner
    // private names of a handle, and of the classes
    PId POnread PWrites PConnect PShut PClose PBound PBlockList PAddress PParser PTls
    // classes and prototypes
    StreamWrap Tcp Pipe ConnectWrap Duplex DuplexProto Emitter Socket SocketProto Server BoundSocket BlockList
    SocketAddress TcpModel PipeModel TlsWrap TlsModel StreamModel
    // functions that are made once
    OnRead OnEnd OnConnection WriteAfterFin EmitCloseNt EmitErrorNt EmitListeningNt ServerCloseNt ConnectErrorNt
    ConnectNt OnTimeout Noop AfterConnect AfterShutdown DestroySelf ConnectLater AttemptOver OnSocketAbort
    // the module
    AutoSelect AutoTimeout
}

/// The record of the module.
#[derive(Clone, Copy)]
pub(super) struct N<'s>(Local<'s, JsArray>);

impl<'s> N<'s> {
    /// The record of a function of this module.
    #[inline]
    pub(super) fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<N<'s>> {
        N::from(cx, cx.closure_data(args.callee()))
    }

    fn from(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<N<'s>> {
        match v.as_array() {
            Some(a) => Ok(N(a)),
            None => Err(cx.throw_type_error("ep9_rt: the record of node:net is missing")),
        }
    }

    /// The record of a [`N::closure`], and its own state.
    #[inline]
    pub(super) fn bound(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(N<'s>, BoundData<'s>)> {
        let data = cx.closure_data(args.callee());
        let Some(state) = data.as_array() else {
            return Err(cx.throw_type_error("ep9_rt: the state of a function is missing"));
        };
        let first = cx.dense_element(state, 0).unwrap_or(Local::undefined());
        Ok((N::from(cx, first)?, BoundData(state)))
    }

    /// The record of the module, if a program has loaded it.
    pub(super) fn loaded(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Option<N<'s>>> {
        let v = keep::mods_get(cx, k, RECORD)?;
        Ok(v.and_then(|v| v.as_array()).map(N))
    }

    pub(super) fn value(self) -> Local<'s> {
        self.0.into()
    }

    #[inline]
    pub(super) fn item(self, cx: &Cx<'s>, i: It) -> Local<'s> {
        cx.dense_element(self.0, i as u64)
            .unwrap_or(Local::undefined())
    }

    #[inline]
    pub(super) fn key(self, cx: &mut Cx<'s>, i: It) -> JsResult<Local<'s, JsKey>> {
        let v = self.item(cx, i);
        match cx.as_key(v) {
            Some(k) => Ok(k),
            None => cx.to_property_key(v),
        }
    }

    pub(super) fn put(self, cx: &mut Cx<'s>, i: It, v: impl Into<Local<'s>>) -> JsResult<()> {
        let v = v.into();
        if cx.set_dense_item(self.0, i as u64, v) {
            return Ok(());
        }
        cx.create_data_property_index_or_throw(self.0, i as u64, v)
    }

    pub(super) fn keep(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        match self.item(cx, It::Keep).as_object() {
            Some(k) => Ok(k),
            None => Err(cx.throw_type_error("ep9_rt: K is missing")),
        }
    }

    /// The function `i` of the module, made at its first use.
    pub(super) fn function(
        self,
        cx: &mut Cx<'s>,
        i: It,
        f: HostFn,
        name: &'static str,
        length: u32,
    ) -> JsResult<Local<'s>> {
        let v = self.item(cx, i);
        if !v.is_undefined() {
            return Ok(v);
        }
        let made: Local<'s> = cx.new_builtin_closure(f, name, length, self.0).into();
        self.put(cx, i, made)?;
        Ok(made)
    }

    /// A new function with the record and `state`: [`N::bound`].
    pub(super) fn closure(
        self,
        cx: &mut Cx<'s>,
        f: HostFn,
        name: &'static str,
        length: u32,
        state: &[Local<'s>],
    ) -> Local<'s> {
        // (on the stack: the GC looks for values there, and not in a Vec)
        let mut all = [Local::undefined(); 12];
        let n = state.len().min(11);
        for (to, v) in all.iter_mut().zip([self.value()].iter().chain(state)) {
            *to = *v;
        }
        let data = cx.new_record(all.get(..=n).unwrap_or_default());
        cx.new_builtin_closure(f, name, length, data).into()
    }

    /// `process.nextTick(...args)`.
    pub(super) fn tick(self, cx: &mut Cx<'s>, args: &[Local<'s>]) -> JsResult<()> {
        let process = self.item(cx, It::Process);
        call_m(cx, process, "nextTick", args)?;
        Ok(())
    }
}

/// The state of a function: its items count from 1.
#[derive(Clone, Copy)]
pub(super) struct BoundData<'s>(Local<'s, JsArray>);

impl<'s> BoundData<'s> {
    pub(super) fn item(self, cx: &Cx<'s>, i: u64) -> Local<'s> {
        cx.dense_element(self.0, i).unwrap_or(Local::undefined())
    }
}

// ---- small helpers: one copy of the code for this folder, where the way is not hot --------------------------

#[inline(never)]
pub(super) fn read<'s>(cx: &mut Cx<'s>, v: Local<'s>, key: &str) -> JsResult<Local<'s>> {
    cx.get_v(v, key)
}

#[inline(never)]
pub(super) fn write<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    key: &str,
    to: impl Into<Local<'s>>,
) -> JsResult<()> {
    cx.put(v, key, to.into())
}

#[inline(never)]
pub(super) fn read_at<'s>(cx: &mut Cx<'s>, n: N<'s>, v: Local<'s>, key: It) -> JsResult<Local<'s>> {
    let key = n.key(cx, key)?;
    cx.get_v(v, key)
}

#[inline(never)]
pub(super) fn write_at<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    v: Local<'s>,
    key: It,
    to: Local<'s>,
) -> JsResult<()> {
    let key = n.key(cx, key)?;
    cx.put(v, key, to)
}

#[inline(never)]
pub(super) fn is_true<'s>(cx: &mut Cx<'s>, v: Local<'s>, key: &str) -> JsResult<bool> {
    let v = cx.get_v(v, key)?;
    Ok(cx.to_boolean(v))
}

#[inline(never)]
pub(super) fn call<'s>(cx: &mut Cx<'s>, f: Local<'s>, args: &[Local<'s>]) -> JsResult<Local<'s>> {
    cx.call(f, Local::undefined(), args)
}

/// `o.name(...args)`.
#[inline(never)]
pub(super) fn call_m<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s>,
    name: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = cx.get_v(o, name)?;
    if !f.is_callable() {
        return Err(cx.throw_type_error(&format!("{name} is not a function")));
    }
    cx.call(f, o, args)
}

/// `o.emit(event, ...args)`.
#[inline(never)]
pub(super) fn emit<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s>,
    event: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let mut all = [Local::undefined(); 8];
    let n = args.len().min(7);
    if let Some(first) = all.first_mut() {
        *first = cx.key(event).value();
    }
    for (to, v) in all.iter_mut().skip(1).zip(args) {
        *to = *v;
    }
    call_m(cx, o, "emit", all.get(..=n).unwrap_or_default())
}

#[inline(never)]
pub(super) fn text<'s>(cx: &mut Cx<'s>, s: &str) -> JsResult<Local<'s>> {
    Ok(cx.new_string(s)?.into())
}

/// `v` has the prototype of the class `class` above it.
#[inline(never)]
pub(super) fn is_a<'s>(cx: &mut Cx<'s>, n: N<'s>, v: Local<'s>, class: It) -> JsResult<bool> {
    let class = n.item(cx, class);
    if !v.is_object() || class.is_undefined() {
        return Ok(false);
    }
    cx.instance_of(v, class)
}

/// Defines `key` on a new object.
#[inline(never)]
pub(super) fn define<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: &str,
    v: impl Into<Local<'s>>,
) -> JsResult<()> {
    cx.create_data_property_or_throw(o, key, v.into())
}

/// Tells `node:diagnostics_channel` the object `parts` on the channel `name`, if somebody listens there.
pub(super) fn tell<'s>(cx: &mut Cx<'s>, name: &str, parts: &[(&str, Local<'s>)]) -> JsResult<()> {
    super::diagnostics_channel::tell(cx, name, |cx| {
        let o = cx.new_object();
        for (key, v) in parts {
            define(cx, o, key, *v)?;
        }
        Ok(o.into())
    })
}

/// `{ ...from }`.
pub(super) fn copy_of<'s>(cx: &mut Cx<'s>, from: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let to = cx.new_object();
    let Some(from) = from.as_object() else {
        return Ok(to);
    };
    let keys = cx.own_property_keys(from)?;
    let mut i = 0;
    while let Some(key) = cx.dense_element(keys, i) {
        i += 1;
        let key = cx.to_property_key(key)?;
        let Some(d) = cx.get_own_property(from, key)? else {
            continue;
        };
        if d.enumerable == Some(true) {
            let v = cx.get(from, key)?;
            cx.create_data_property_or_throw(to, key, v)?;
        }
    }
    Ok(to)
}

/// `~~(v / 1000)`.
pub(super) fn seconds<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<i32> {
    let ms = cx.to_number(v)?;
    cx.to_int32(Local::number(ms / 1000.0))
}

/// `Number(v) >= 0 ? Number(v) : false`: the `toNumber` of `lib/net.js`.
pub(super) fn to_count<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<f64>> {
    let v = cx.to_number(v)?;
    Ok((v >= 0.0).then_some(v))
}

/// `isPipeName(v)`: a string that is no number.
pub(super) fn is_pipe_name<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    Ok(v.is_string() && to_count(cx, v)?.is_none())
}

/// `validatePort(v, name)`: the port, as `v | 0`.
pub(super) fn port_of<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<u16> {
    port_from(cx, v, name, 0)
}

/// `validatePort(v, name, false)`: no port 0.
pub(super) fn port_above_0<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<u16> {
    port_from(cx, v, name, 1)
}

fn port_from<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str, least: u16) -> JsResult<u16> {
    let good = if v.is_number() {
        true
    } else if let Some(s) = v.as_string() {
        !cx.to_rust_string(s)?
            .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
            .is_empty()
    } else {
        false
    };
    if good {
        let port = cx.to_number(v)?;
        if (f64::from(least)..=65535.0).contains(&port) && port.trunc() == port {
            return Ok(port as u16);
        }
    }
    let e = errors::host::port_error(cx, name, v, least == 0)?;
    Err(cx.throw(e))
}

/// `validateInt32(v, name, min, max)`.
pub(super) fn int32<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: &str,
    min: i32,
    max: i32,
) -> JsResult<i32> {
    let limits = (f64::from(min), f64::from(max));
    Ok(errors::validate::integer(cx, v, name.into(), limits)? as i32)
}

/// Calls a function of `node:timers` that no program can replace.
pub(super) fn timer_call<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    f: HostFn,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let k = n.keep(cx)?;
    let data = keep::timers(cx, k)?;
    let f = cx.new_builtin_closure(f, "", args.len() as u32, data);
    cx.call(f, Local::undefined(), args)
}

/// Loads `node:stream` and `node:events`, for the classes above `Socket` and `Server`.
fn load_streams<'s>(cx: &mut Cx<'s>, n: N<'s>) -> JsResult<()> {
    let k = n.keep(cx)?;
    let stream = get(cx, k, "node:stream")?;
    let duplex = read(cx, stream, "Duplex")?;
    let proto = read(cx, duplex, "prototype")?;
    let emitter = get(cx, k, "node:events")?;
    n.put(cx, It::Duplex, duplex)?;
    n.put(cx, It::DuplexProto, proto)?;
    n.put(cx, It::Emitter, emitter)
}

/// The class `table`, a child of the class at `above`.
fn child_class<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    table: ep9_vm::HostTableFn,
    above: Option<It>,
) -> JsResult<Local<'s, JsFunction>> {
    let above = above.and_then(|a| n.item(cx, a).as_function());
    cx.new_host_class(table, n.value(), above)
}

// ---- the module ---------------------------------------------------------------------------------------------

fn exports(t: &mut HostTable) {
    t.file("node:net");
    let old = |t: &mut HostTable, name, length, f: HostFn| {
        t.method(name, length, f).enumerable().constructs();
    };
    t.method("_createServerHandle", 5, server::create_server_handle)
        .named("createServerHandle")
        .enumerable()
        .constructs();
    t.method("_normalizeArgs", 1, connect::normalize_args)
        .named("normalizeArgs")
        .enumerable()
        .constructs();
    old(t, "_TransferredBoundSocket", 0, server::transferred);
    t.getter("BlockList", blocklist::get_class).enumerable();
    t.getter("SocketAddress", address::get_class).enumerable();
    t.item("BoundSocket", It::BoundSocket as u32).enumerable();
    old(t, "connect", 0, connect::connect);
    t.same("createConnection", "connect").enumerable();
    old(t, "createServer", 2, server::create_server);
    old(t, "isIP", 1, address::is_ip);
    old(t, "isIPv4", 1, address::is_ipv4);
    old(t, "isIPv6", 1, address::is_ipv6);
    t.item("Server", It::Server as u32).enumerable();
    t.item("Socket", It::Socket as u32).enumerable();
    t.item("Stream", It::Socket as u32).enumerable();
    old(t, "getDefaultAutoSelectFamily", 0, get_auto_select);
    old(t, "setDefaultAutoSelectFamily", 1, set_auto_select);
    old(
        t,
        "getDefaultAutoSelectFamilyAttemptTimeout",
        0,
        get_auto_timeout,
    );
    old(
        t,
        "setDefaultAutoSelectFamilyAttemptTimeout",
        1,
        set_auto_timeout,
    );
}

/// The names that a program can import from `node:net`, in the order of node.
pub(super) const NAMES: &[&str] = &[
    "_createServerHandle",
    "_normalizeArgs",
    "_TransferredBoundSocket",
    "BlockList",
    "SocketAddress",
    "BoundSocket",
    "connect",
    "createConnection",
    "createServer",
    "isIP",
    "isIPv4",
    "isIPv6",
    "Server",
    "Socket",
    "Stream",
    "getDefaultAutoSelectFamily",
    "setDefaultAutoSelectFamily",
    "getDefaultAutoSelectFamilyAttemptTimeout",
    "setDefaultAutoSelectFamilyAttemptTimeout",
];

/// `net.Socket.prototype`: `undefined` if the module is not made.
pub(super) fn socket_proto<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let n = N::loaded(cx, k)?;
    Ok(n.map_or(Local::undefined(), |n| n.item(cx, It::SocketProto)))
}

/// Makes the exports of `node:net`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let n = make_record(cx, k)?;
    let out = cx.new_object();
    cx.define_host_members(out, exports, n.value())?;
    Ok(out.into())
}

/// Makes the record with the symbols, the private names and the classes.
fn make_record<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<N<'s>> {
    let n = N(cx.new_record(&[Local::undefined(); ITEMS]));
    n.put(cx, It::Keep, k)?;
    let process = get(cx, k, "node:process")?;
    n.put(cx, It::Process, process)?;
    let handles = cx.new_array();
    n.put(cx, It::Handles, handles)?;
    for (at, name) in [
        (It::AsyncId, "async_id_symbol"),
        (It::KHandle, "kHandle"),
        (It::KLastQueue, "lastWriteQueueSize"),
        (It::KTimeout, "timeout"),
        (It::KBuffer, "kBuffer"),
        (It::KBufferCb, "kBufferCb"),
        (It::KBufferGen, "kBufferGen"),
        (It::KNoDelay, "kSetNoDelay"),
        (It::KKeepAlive, "kSetKeepAlive"),
        (It::KKaDelay, "kSetKeepAliveInitialDelay"),
        (It::KKaInterval, "kSetKeepAliveInterval"),
        (It::KKaCount, "kSetKeepAliveCount"),
        (It::KTos, "kSetTOS"),
        (It::KBytesRead, "kBytesRead"),
        (It::KBytesWritten, "kBytesWritten"),
        (It::KBoundSource, "kBoundSource"),
        (It::KBoundPath, "kBoundPath"),
        (It::Normalized, "normalizedArgs"),
        (It::Owner, "owner_symbol"),
    ] {
        let name = cx.new_string(name)?;
        let symbol = cx.new_symbol(name)?;
        n.put(cx, at, symbol)?;
    }
    for (at, name) in [
        (It::PId, "#id"),
        (It::POnread, "#onread"),
        (It::PWrites, "#writes"),
        (It::PConnect, "#connect"),
        (It::PShut, "#shutdown"),
        (It::PClose, "#close"),
        (It::PParser, "#parser"),
        (It::PTls, "#tls"),
        (It::PBound, "#handle"),
        (It::PBlockList, "#blockList"),
        (It::PAddress, "#address"),
    ] {
        let name = cx.new_private_name(name);
        n.put(cx, at, name.value())?;
    }
    let node = std::sync::Arc::clone(&shared(cx)?.node);
    let on = node.on("--network-family-autoselection");
    n.put(cx, It::AutoSelect, Local::boolean(on))?;
    let after = node.whole("--network-family-autoselection-attempt-timeout");
    let after = after.map_or(250, |ms| ms.clamp(10, i64::from(i32::MAX)) as i32);
    n.put(cx, It::AutoTimeout, Local::int32(after))?;
    load_streams(cx, n)?;
    handle::make_classes(cx, n)?;
    socket::make_class(cx, n)?;
    server::make_classes(cx, n)?;
    keep::mods_set(cx, k, RECORD, n.value())?;
    Ok(n)
}

fn get_auto_select<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    Ok(n.item(cx, It::AutoSelect))
}

fn set_auto_select<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    errors::validate::boolean(cx, args.get(0), "value".into())?;
    n.put(cx, It::AutoSelect, args.get(0))?;
    Ok(Local::undefined())
}

fn get_auto_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    Ok(n.item(cx, It::AutoTimeout))
}

fn set_auto_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let ms = int32(cx, args.get(0), "value", 1, i32::MAX)?;
    n.put(cx, It::AutoTimeout, Local::int32(ms.max(10)))?;
    Ok(Local::undefined())
}

/// The state of the runtime. No borrow of it may live across a call into JS.
fn rt(cx: &mut Cx<'_>) -> JsResult<Rc<Shared>> {
    shared(cx)
}

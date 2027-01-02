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
// Ported for ep9 from Node.js lib/tls.js, lib/internal/tls/*.js, lib/internal/js_stream_socket.js and
// src/crypto/crypto_{tls,context}.cc (v24.22.1).

//! `node:tls`: a port of `lib/tls.js`, `lib/internal/tls/{common,secure-context,wrap}.js` and
//! `lib/internal/js_stream_socket.js` of node v24.22.1 (MIT: `THIRD-PARTY-LICENSE`, "Node.js") on the engine of
//! `ep9_tls` (rustls) in the place of OpenSSL.
//!
//! ```text
//!  TLSSocket (socket.rs) ── is a ──► net.Socket          Server (server.rs) ── is a ──► net.Server
//!      │ _handle
//!      ▼
//!  TLSWrap (wrap.rs, net/handle.rs) ── the same id ──► TCP, Pipe, or JSStream over a Duplex (duplex.rs)
//!      │ id
//!      ▼
//!  crate::net::sock::tls        ep9_tls::TlsEngine in the socket: bytes in, bytes out, events. Rust only
//!      │ SockEvent::Tls(event)
//!      ▼
//!  on_event (wrap.rs)           'secure', 'session', 'keylog', SNICallback, resumeSession, OCSPRequest, ..
//! ```
//!
//! | File | What |
//! |---|---|
//! | `mod.rs` | the record of the module, its exports, small helpers |
//! | `context.rs` | `SecureContext`, `createSecureContext`, the class behind `.context` |
//! | `trust.rs` | the root certificates: `rootCertificates`, `getCACertificates`, `setDefaultCACertificates` |
//! | `identity.rs` | `checkServerIdentity`, `convertALPNProtocols` |
//! | `wrap.rs` | the methods of `socket._handle`, and the events of the engine |
//! | `socket.rs`, `connect.rs`, `server.rs` | `TLSSocket`, `connect`, `Server` |
//! | `duplex.rs` | a stream of the program as the handle below a connection |
//!
//! All JS values live in one record ([`Rec`]), the closure data of each function here (H40 rule 4), kept as
//! `K.mods["ep9:tls"]`. A context is Rust data by its id ([`State`]). No borrow of it or of the socket table lives
//! across a call into JS (H40 rule 12).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod connect;
mod context;
mod duplex;
mod identity;
mod server;
mod socket;
mod trust;
mod wrap;

use std::rc::Rc;

use ep9_tls::TlsError;
use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostTable, HostTableFn, JsObject, JsResult, Local, PropAttrs,
};

pub(super) use connect::connect;
pub(crate) use context::State;
pub(crate) use duplex::{destroy_stream, end_stream, flow, move_records};
pub(super) use socket::reinitialize;
pub(crate) use wrap::on_event;

use super::crypto::data::Data;
use super::net::{self, N, call_m, define, read, text};
use super::{get, shared};
use crate::keep;
use crate::state::Shared;

/// The record of this module among the modules: no id of a module.
const RECORD: &str = "ep9:tls";

/// The record of the module: [`It`] names its items.
pub(super) type Rec<'s> = Data<'s>;

macro_rules! items {
    ($($name:ident)*) => {
        /// The places of the record.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub(super) enum It { $($name),* }
        const ITEMS: usize = [$(It::$name),*].len();
        impl From<It> for u64 {
            fn from(i: It) -> u64 {
                i as u64
            }
        }
    };
}

items! {
    Keep Process Net
    // symbols
    KConnectOptions KDisableReneg KErrorEmitted KHandshakeTimeout KRes KSecureContext KSni KAlpn KEnableTrace
    KPsk KPskHint KPending KVerified
    // private name of a native context
    PContext
    // classes, and the object that each native context is a copy of
    Native NativeModel SecureContext Socket Server
    // the exports of node:tls: a program can write some of them
    Exports
    // functions that are made once
    SniCallback KeylogNewListener NewListener OnCloseDestroy OnServerSecure OnSocketError OnSocketClose
    CreateContext CreateServer Connect
    OnSocketKeylog OnKeylogFile OnConnectSecure OnConnectEnd OnConnection InitRead DestroySsl
    // the lists of certificates, and what was said already
    Bundled Extra System Default Ciphers IsIpWarned IsAllWarned
}

/// The error of a connection: `ERR_SSL_..`.
pub(super) fn tls_error<'s>(cx: &mut Cx<'s>, e: &TlsError) -> JsResult<Local<'s>> {
    let t = cx.throw_error(ErrorKind::Error, &e.message());
    let made = cx.catch_exception(t)?;
    for (name, v) in [
        ("library", ep9_tls::LIBRARY),
        ("function", ep9_tls::FUNCTION),
        ("reason", e.reason.as_ref()),
        ("code", e.code.as_ref()),
    ] {
        if !v.is_empty() {
            let v = text(cx, v)?;
            net::write(cx, made, name, v)?;
        }
    }
    Ok(made)
}

// ---- small helpers ------------------------------------------------------------------------------------------

/// `v[key]` for a symbol of the module.
#[inline(never)]
fn at<'s>(cx: &mut Cx<'s>, t: Rec<'s>, v: Local<'s>, key: It) -> JsResult<Local<'s>> {
    let key = t.key(cx, key)?;
    cx.get_v(v, key)
}

/// `v[key] = to`.
#[inline(never)]
fn put_at<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    v: Local<'s>,
    key: It,
    to: impl Into<Local<'s>>,
) -> JsResult<()> {
    let key = t.key(cx, key)?;
    cx.put(v, key, to.into())
}

/// `!!v`, for a value that is there or not.
fn given<'s>(cx: &Cx<'s>, v: Local<'s>) -> Option<Local<'s>> {
    cx.to_boolean(v).then_some(v)
}

/// The bytes of a string as UTF-8, or those of a view: `None` for another value.
fn bytes_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Vec<u8>>> {
    if let Some(s) = v.as_string() {
        return super::buffer::utf8_bytes(cx, s).map(Some);
    }
    if !super::process::is_view(cx, v) {
        return Ok(None);
    }
    let Some((buffer, from, len)) = crate::web::buffer_source(cx, v)? else {
        return Ok(None);
    };
    let mut out: Vec<u8> = Vec::new();
    cx.read_buffer_bytes(buffer, from, len, &mut out)?;
    Ok(Some(out))
}

/// A new Buffer.
fn buffer<'s>(cx: &mut Cx<'s>, t: Rec<'s>, bytes: &[u8]) -> JsResult<Local<'s>> {
    let k = t.object(cx, It::Keep)?;
    super::buffer::new_buffer(cx, k, bytes)
}

/// The record of `node:net`.
fn net_of<'s>(cx: &mut Cx<'s>, t: Rec<'s>) -> JsResult<N<'s>> {
    let k = t.object(cx, It::Keep)?;
    match N::loaded(cx, k)? {
        Some(n) => Ok(n),
        None => Err(cx.throw_type_error("ep9_rt: the record of node:net is missing")),
    }
}

/// The function `i` of the module, made at its first use.
fn function<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    i: It,
    (name, length): (&'static str, u32),
    f: HostFn,
) -> JsResult<Local<'s>> {
    let v = t.item(cx, i);
    if !v.is_undefined() {
        return Ok(v);
    }
    let made: Local<'s> = cx.new_builtin_closure(f, name, length, t.value()).into();
    t.put(cx, i, made)?;
    Ok(made)
}

/// A new function with the record and `state` (at most 7 values): [`bound`].
fn closure<'s>(cx: &mut Cx<'s>, t: Rec<'s>, f: HostFn, state: &[Local<'s>]) -> Local<'s> {
    // (on the stack: the GC looks for values there, and not in a Vec)
    let mut all = [Local::undefined(); 8];
    let n = state.len().min(7);
    for (to, v) in all.iter_mut().zip([t.value()].iter().chain(state)) {
        *to = *v;
    }
    let data = cx.new_record(all.get(..=n).unwrap_or_default());
    cx.new_builtin_closure(f, "", 0, data).into()
}

/// The record of a [`closure`], and its state: the items count from 1.
fn bound<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(Rec<'s>, Data<'s>)> {
    let state = Data::of(cx, args)?;
    let first = state.item(cx, 0u64);
    match Data::from(first) {
        Some(t) => Ok((t, state)),
        None => Err(cx.throw_type_error("ep9_rt: the record of node:tls is missing")),
    }
}

/// The first use of a [`closure`] that may run once (`once` of node): false from the second on. `i`: an item of its
/// state that is undefined.
fn is_first<'s>(cx: &mut Cx<'s>, state: Data<'s>, i: u64) -> JsResult<bool> {
    let is_first = state.item(cx, i).is_undefined();
    state.put(cx, i, Local::boolean(true))?;
    Ok(is_first)
}

/// `o.on(event, f)`, or another method of that form.
fn listen<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s>,
    method: &str,
    event: &str,
    f: Local<'s>,
) -> JsResult<()> {
    let event = cx.key(event).value();
    call_m(cx, o, method, &[event, f])?;
    Ok(())
}

/// `o.listenerCount(event)`.
fn count<'s>(cx: &mut Cx<'s>, o: Local<'s>, event: &str) -> JsResult<f64> {
    let event = cx.key(event).value();
    let n = call_m(cx, o, "listenerCount", &[event])?;
    Ok(n.as_number().unwrap_or(0.0))
}

/// `process.nextTick(...args)`.
fn tick<'s>(cx: &mut Cx<'s>, t: Rec<'s>, args: &[Local<'s>]) -> JsResult<()> {
    let process = t.item(cx, It::Process);
    call_m(cx, process, "nextTick", args)?;
    Ok(())
}

/// `process.emitWarning(text, name, code)`.
fn warn<'s>(cx: &mut Cx<'s>, t: Rec<'s>, line: &str, rest: &[&'static str]) -> JsResult<()> {
    let process = t.item(cx, It::Process);
    let mut all = [Local::undefined(); 3];
    for (to, s) in all.iter_mut().zip([line].iter().chain(rest)) {
        *to = text(cx, s)?;
    }
    call_m(
        cx,
        process,
        "emitWarning",
        all.get(..=rest.len()).unwrap_or(&all),
    )?;
    Ok(())
}

/// The value `name` of the exports of `node:tls`: a program can write some of them.
fn export<'s>(cx: &mut Cx<'s>, t: Rec<'s>, name: &str) -> JsResult<Local<'s>> {
    let k = t.object(cx, It::Keep)?;
    let mut exports = t.item(cx, It::Exports);
    if !exports.is_object() {
        exports = get(cx, k, "node:tls")?;
    }
    read(cx, exports, name)
}

/// An object with `value` and the fields of the other values, in this order.
fn object_of<'s>(cx: &mut Cx<'s>, fields: &[(&str, Local<'s>)]) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    for (name, v) in fields {
        define(cx, o, name, *v)?;
    }
    Ok(o)
}

/// `Object.assign(to, from)` for the options of a call.
fn assign<'s>(cx: &mut Cx<'s>, to: Local<'s>, from: Local<'s>) -> JsResult<()> {
    let Some(from) = from.as_object() else {
        return Ok(());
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
            cx.put(to, key, v)?;
        }
    }
    Ok(())
}

/// The values of a list, or the one value: what node's `ArrayIsArray(v) ? v : [v]` walks over.
fn each<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    mut f: impl FnMut(&mut Cx<'s>, Local<'s>) -> JsResult<()>,
) -> JsResult<()> {
    if !cx.is_array_or_throw(v)? {
        return f(cx, v);
    }
    let mut i = 0;
    while i < length(cx, v)? {
        let one = nth(cx, v, i)?;
        f(cx, one)?;
        i += 1;
    }
    Ok(())
}

fn length<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<u64> {
    if let Some(n) = cx.array_length(v) {
        return Ok(n);
    }
    let n = read(cx, v, "length")?;
    Ok(u64::from(cx.to_uint32(n)?))
}

/// `v[i]`.
fn nth<'s>(cx: &mut Cx<'s>, v: Local<'s>, i: u64) -> JsResult<Local<'s>> {
    if let Some(list) = v.as_array()
        && let Some(one) = cx.dense_element(list, i)
    {
        return Ok(one);
    }
    let o = cx.to_object(v)?;
    cx.get_index(o, i)
}

/// A new list.
fn list_of<'s>(
    cx: &mut Cx<'s>,
    all: impl IntoIterator<Item = impl AsRef<str>>,
) -> JsResult<Local<'s>> {
    let list = cx.new_array();
    for (i, one) in (0u64..).zip(all) {
        let one = text(cx, one.as_ref())?;
        cx.create_data_property_index_or_throw(list, i, one)?;
    }
    Ok(list.into())
}

/// The state of the runtime. No borrow of it may live across a call into JS.
fn rt(cx: &mut Cx<'_>) -> JsResult<Rc<Shared>> {
    shared(cx)
}

/// `this` of a constructor of the old kind (`http/mod.rs`).
fn this_of<'s>(cx: &mut Cx<'s>, this: Local<'s>, nt: Local<'s>) -> JsResult<Local<'s>> {
    match nt.as_object() {
        Some(nt) => {
            let proto = ep9_vm::IntrinsicId::ObjectPrototype;
            Ok(cx.ordinary_create_from_constructor(nt, proto)?.into())
        }
        None => Ok(this),
    }
}

/// Is `v` an object of the class at `class`?
fn is_a<'s>(cx: &mut Cx<'s>, t: Rec<'s>, v: Local<'s>, class: It) -> JsResult<bool> {
    let class = t.item(cx, class);
    if !v.is_object() || class.is_undefined() {
        return Ok(false);
    }
    cx.instance_of(v, class)
}

// ---- the module ---------------------------------------------------------------------------------------------

fn exports(t: &mut HostTable) {
    t.file("node:tls");
    t.method("getCiphers", 0, context::get_ciphers)
        .attrs(PropAttrs::ALL);
    t.method(
        "getCertificateCompressionAlgorithms",
        0,
        context::get_compression,
    )
    .attrs(PropAttrs::ALL);
    t.getter("rootCertificates", trust::root_certificates)
        .attrs(PropAttrs {
            writable: false,
            enumerable: true,
            configurable: false,
        });
    t.method("getCACertificates", 0, trust::get_certificates)
        .attrs(PropAttrs::ALL);
    t.method("setDefaultCACertificates", 1, trust::set_default)
        .attrs(PropAttrs::ALL);
    t.method("convertALPNProtocols", 2, identity::convert_protocols)
        .attrs(PropAttrs::ALL);
    t.method("checkServerIdentity", 2, identity::check_server_identity)
        .attrs(PropAttrs::ALL);
    common_exports(t);
    wrap_exports(t);
}

/// `createSecureContext`, `SecureContext`: also of `node:_tls_common`.
fn common_exports(t: &mut HostTable) {
    t.item("createSecureContext", It::CreateContext as u32)
        .attrs(PropAttrs::ALL);
    t.item("SecureContext", It::SecureContext as u32)
        .attrs(PropAttrs::ALL);
}

fn of_common(t: &mut HostTable) {
    t.file("node:_tls_common");
    t.item("SecureContext", It::SecureContext as u32)
        .attrs(PropAttrs::ALL);
    t.item("createSecureContext", It::CreateContext as u32)
        .attrs(PropAttrs::ALL);
    t.method("translatePeerCertificate", 1, identity::translate)
        .attrs(PropAttrs::ALL);
}

/// The names of `node:_tls_wrap`.
fn wrap_exports(t: &mut HostTable) {
    t.item("TLSSocket", It::Socket as u32).attrs(PropAttrs::ALL);
    t.item("Server", It::Server as u32).attrs(PropAttrs::ALL);
    t.item("createServer", It::CreateServer as u32)
        .attrs(PropAttrs::ALL);
    t.item("connect", It::Connect as u32).attrs(PropAttrs::ALL);
}

fn of_wrap(t: &mut HostTable) {
    t.file("node:_tls_wrap");
    wrap_exports(t);
}

/// The names that a program can import from each id, in the order of node.
pub(super) fn names(id: &str) -> Option<&'static [&'static str]> {
    Some(match id {
        "node:tls" => &[
            "CLIENT_RENEG_LIMIT",
            "CLIENT_RENEG_WINDOW",
            "DEFAULT_CIPHERS",
            "DEFAULT_ECDH_CURVE",
            "DEFAULT_MIN_VERSION",
            "DEFAULT_MAX_VERSION",
            "getCiphers",
            "getCertificateCompressionAlgorithms",
            "rootCertificates",
            "getCACertificates",
            "setDefaultCACertificates",
            "convertALPNProtocols",
            "checkServerIdentity",
            "createSecureContext",
            "SecureContext",
            "TLSSocket",
            "Server",
            "createServer",
            "connect",
        ],
        "node:_tls_common" => &[
            "SecureContext",
            "createSecureContext",
            "translatePeerCertificate",
        ],
        "node:_tls_wrap" => &["TLSSocket", "Server", "createServer", "connect"],
        _ => return None,
    })
}

/// Makes the exports of `id`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, id: &str) -> JsResult<Local<'s>> {
    let t = record(cx, k)?;
    let out = cx.new_object();
    let table: HostTableFn = match id {
        "node:_tls_common" => of_common,
        "node:_tls_wrap" => of_wrap,
        _ => {
            t.put(cx, It::Exports, out)?;
            for (name, v) in [("CLIENT_RENEG_LIMIT", 3), ("CLIENT_RENEG_WINDOW", 600)] {
                define(cx, out, name, Local::int32(v))?;
            }
            let rt = rt(cx)?;
            let ciphers = rt.node.text("--tls-cipher-list");
            for (name, v) in [
                (
                    "DEFAULT_CIPHERS",
                    ciphers.unwrap_or(super::crypto::constants::CIPHERS),
                ),
                ("DEFAULT_ECDH_CURVE", "auto"),
                (
                    "DEFAULT_MIN_VERSION",
                    version_of_line(&rt, &MIN_FLAGS, "TLSv1.2"),
                ),
                (
                    "DEFAULT_MAX_VERSION",
                    version_of_line(&rt, &MAX_FLAGS, "TLSv1.3"),
                ),
            ] {
                let v = text(cx, v)?;
                define(cx, out, name, v)?;
            }
            exports
        }
    };
    cx.define_host_members(out, table, t.value())?;
    Ok(out.into())
}

/// The flags of node for the versions; the first one that is set counts.
const MIN_FLAGS: [(&str, &str); 4] = [
    ("--tls-min-v1.0", "TLSv1"),
    ("--tls-min-v1.1", "TLSv1.1"),
    ("--tls-min-v1.2", "TLSv1.2"),
    ("--tls-min-v1.3", "TLSv1.3"),
];
const MAX_FLAGS: [(&str, &str); 2] = [("--tls-max-v1.3", "TLSv1.3"), ("--tls-max-v1.2", "TLSv1.2")];

fn version_of_line(
    rt: &Shared,
    flags: &[(&str, &'static str)],
    with_none: &'static str,
) -> &'static str {
    let set = flags.iter().find(|(flag, _)| rt.node.on(flag));
    set.map_or(with_none, |(_, version)| version)
}

/// The record, if a program has loaded the module.
fn loaded<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Option<Rec<'s>>> {
    Ok(keep::mods_get(cx, k, RECORD)?.and_then(Data::from))
}

/// Whether `o` is the object that a `SecureContext` has in its `context`.
pub(crate) fn is_native_context<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    o: Local<'s, JsObject>,
) -> JsResult<bool> {
    let Some(t) = loaded(cx, k)? else {
        return Ok(false);
    };
    let key = t.key(cx, It::PContext)?;
    Ok(cx.private_get(o, key).is_some())
}

/// The record with the symbols, the private names and the classes, made at the first use of an id.
pub(super) fn record<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Rec<'s>> {
    if let Some(t) = loaded(cx, k)? {
        return Ok(t);
    }
    let t = Data::new::<ITEMS>(cx);
    t.put(cx, It::Keep, k)?;
    let process = get(cx, k, "node:process")?;
    t.put(cx, It::Process, process)?;
    let net = get(cx, k, "node:net")?;
    t.put(cx, It::Net, net)?;
    for (i, name) in [
        (It::KConnectOptions, "connect-options"),
        (It::KDisableReneg, "disable-renegotiation"),
        (It::KErrorEmitted, "error-emitted"),
        (It::KHandshakeTimeout, "handshake-timeout"),
        (It::KRes, "res"),
        (It::KSecureContext, "secureContext"),
        (It::KSni, "snicallback"),
        (It::KAlpn, "alpncallback"),
        (It::KEnableTrace, "enableTrace"),
        (It::KPsk, "pskcallback"),
        (It::KPskHint, "pskidentityhint"),
        (It::KPending, "pendingSession"),
        (It::KVerified, "verified"),
    ] {
        let name = cx.new_string(name)?;
        let symbol = cx.new_symbol(name)?;
        t.put(cx, i, symbol)?;
    }
    let name = cx.new_private_name("#context");
    t.put(cx, It::PContext, name.value())?;
    context::make_classes(cx, t)?;
    let n = net_of(cx, t)?;
    let proto = net::make_tls_classes(cx, n)?;
    cx.define_host_members(proto, wrap::table, t.value())?;
    socket::make_class(cx, t)?;
    server::make_class(cx, t)?;
    // (one function for two modules)
    for (i, name, f) in [
        (
            It::CreateContext,
            ("createSecureContext", 1),
            context::create as HostFn,
        ),
        (It::CreateServer, ("createServer", 2), server::create_server),
        (It::Connect, ("connect", 0), connect::connect_call),
    ] {
        function(cx, t, i, name, f)?;
    }
    keep::mods_set(cx, k, RECORD, t.value())?;
    trust::tell_failed(cx, t)?;
    Ok(t)
}

/// The class `table`, a child of the class `above`.
fn make_class<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    table: HostTableFn,
    above: Option<&str>,
    i: It,
) -> JsResult<Local<'s>> {
    let above = match above {
        Some(name) => {
            let net = t.item(cx, It::Net);
            read(cx, net, name)?.as_function()
        }
        None => None,
    };
    let made = cx.new_host_class(table, t.value(), above)?;
    t.put(cx, i, made)?;
    Ok(made.into())
}

/// The shape of the functions that take the record, `this` and the arguments.
type Steps = for<'s> fn(&mut Cx<'s>, Rec<'s>, Local<'s>, Args<'s>) -> JsResult<Local<'s>>;

/// Host functions with the record of the module.
macro_rules! methods {
    ($($name:ident => $steps:path;)*) => {$(
        pub(super) fn $name<'s>(
            cx: &mut ep9_vm::Cx<'s>,
            this: ep9_vm::Local<'s>,
            args: ep9_vm::Args<'s>,
            _nt: ep9_vm::Local<'s>,
        ) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
            $crate::node::tls::run_steps(cx, this, args, $steps)
        }
    )*};
}
use methods;

#[inline(never)]
fn run_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    steps: Steps,
) -> JsResult<Local<'s>> {
    let t = Rec::of(cx, &args)?;
    steps(cx, t, this, args)
}

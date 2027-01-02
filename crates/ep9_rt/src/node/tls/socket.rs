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
// Ported for ep9 from Node.js lib/internal/tls/wrap.js (v24.22.1).

//! `TLSSocket`: a `net.Socket` whose handle is a `TLSWrap`.
//!
//! | `new TLSSocket(socket, options)` with | The handle below |
//! |---|---|
//! | a `net.Socket` that has a handle | that handle: the records never come to JS |
//! | another Duplex, a socket before its `connect()`, another `TLSSocket` | a stream of the program (`duplex.rs`) |
//! | nothing | a new TCP socket or pipe, for `connect()` |
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use ep9_tls::TlsEngine;
use ep9_vm::{Args, Cx, HostFn, HostTable, JsObject, JsResult, JsStr, Local, PropAttrs};

use super::super::errors::{self, Code, host, validate};
use super::super::net::{self, call_m, emit, is_true, read, text, write};
use super::super::timers;
use super::{
    It, Rec, assign, at, bound, buffer, bytes_of, closure, context, count, duplex, export,
    function, given, identity, is_a, listen, loaded, make_class as class_of, methods, net_of,
    put_at, rt, server, this_of, tick, warn, wrap,
};
use crate::net::sock::Setup;

methods! {
    disable_renegotiation => disable_renegotiation_steps;
    destroy_ssl => destroy_ssl_steps;
    init_method => init_steps;
    renegotiate => renegotiate_steps;
    export_keys => export_keys_steps;
    set_fragment => set_fragment_steps;
    handle_timeout => handle_timeout_steps;
    emit_error => emit_error_steps;
    tls_error => tls_error_steps;
    release_method => release_control_steps;
    finish_method => finish_steps;
    start_method => start_steps;
    set_servername => set_servername_steps;
    set_session => set_session_steps;
    get_session => get_session_steps;
    get_peer => get_peer_steps;
    get_own => get_own_steps;
    get_x509 => get_x509_steps;
    get_peer_x509 => get_peer_x509_steps;
    set_key_cert => set_key_cert_steps;
    // listeners
    keylog_listener => keylog_listener_steps;
    keylog_file => keylog_file_steps;
    session_listener => session_listener_steps;
    on_close => on_close_steps;
    destroy_later => destroy_later_steps;
    init_read => init_read_steps;
}

fn table(t: &mut HostTable) {
    t.file("node:internal/tls/wrap");
    t.function_class("TLSSocket", 2, construct);
    let rows: [(&'static str, u32, HostFn); 29] = [
        ("disableRenegotiation", 0, disable_renegotiation),
        ("_destroySSL", 0, destroy_ssl),
        ("_init", 2, init_method),
        ("renegotiate", 2, renegotiate),
        ("exportKeyingMaterial", 3, export_keys),
        ("setMaxSendFragment", 1, set_fragment),
        ("_handleTimeout", 0, handle_timeout),
        ("_emitTLSError", 1, emit_error),
        ("_tlsError", 1, tls_error),
        ("_releaseControl", 0, release_method),
        ("_finishInit", 0, finish_method),
        ("_start", 0, start_method),
        ("setServername", 1, set_servername),
        ("setSession", 1, set_session),
        ("getSession", 0, get_session),
        ("getPeerCertificate", 1, get_peer),
        ("getCertificate", 0, get_own),
        ("getPeerX509Certificate", 1, get_peer_x509),
        ("getX509Certificate", 0, get_x509),
        ("setKeyCert", 1, set_key_cert),
        ("getCipher", 0, proxy::<0>),
        ("getSharedSigalgs", 0, proxy::<1>),
        ("getEphemeralKeyInfo", 0, proxy::<2>),
        ("getFinished", 0, proxy::<3>),
        ("getPeerFinished", 0, proxy::<4>),
        ("getProtocol", 0, proxy::<5>),
        ("getTLSTicket", 0, proxy::<6>),
        ("isSessionReused", 0, proxy::<7>),
        ("enableTrace", 0, proxy::<8>),
    ];
    for (name, length, f) in rows {
        t.method(name, length, f).attrs(PropAttrs::ALL);
    }
}

pub(super) fn make_class<'s>(cx: &mut Cx<'s>, t: Rec<'s>) -> JsResult<()> {
    class_of(cx, t, table, Some("Socket"), It::Socket)?;
    Ok(())
}

/// A method of the handle; null with no handle.
fn proxy<'s, const WHICH: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let names = [
        "getCipher",
        "getSharedSigalgs",
        "getEphemeralKeyInfo",
        "getFinished",
        "getPeerFinished",
        "getProtocol",
        "getTLSTicket",
        "isSessionReused",
        "enableTrace",
    ];
    let Some(handle) = handle_of(cx, this)? else {
        return Ok(Local::null());
    };
    let f = read(cx, handle, names.get(WHICH).copied().unwrap_or_default())?;
    cx.call_args(f, handle, args.rest(0))
}

/// `this._handle`, if it is there.
pub(super) fn handle_of<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Option<Local<'s>>> {
    let handle = read(cx, this, "_handle")?;
    Ok(given(cx, handle))
}

// ---- new TLSSocket ----------------------------------------------------------------------------------------------

fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Rec::of(cx, &args)?;
    let this = this_of(cx, this, nt)?;
    let options = cx.new_object();
    assign(cx, options.into(), args.get(1))?;
    init(cx, t, this, args.get(0), options)?;
    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        this
    })
}

/// A new `TLSSocket`. `options` is ours.
pub(super) fn create<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    socket: Local<'s>,
    options: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let class = t.object(cx, It::Socket)?;
    let proto = ep9_vm::IntrinsicId::ObjectPrototype;
    let this = cx.ordinary_create_from_constructor(class, proto)?.into();
    init(cx, t, this, socket, options)?;
    Ok(this)
}

fn init<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    socket: Local<'s>,
    options: Local<'s, JsObject>,
) -> JsResult<()> {
    let (yes, no, null) = (Local::boolean(true), Local::boolean(false), Local::null());
    let options: Local<'s> = options.into();
    let trace = read(cx, options, "enableTrace")?;
    if !trace.is_undefined_or_null() {
        validate::boolean(cx, trace, "options.enableTrace".into())?;
    }
    let protocols = read(cx, options, "ALPNProtocols")?;
    if cx.to_boolean(protocols) {
        identity::convert(cx, t, protocols, options)?;
    }
    for (name, v) in [
        ("_tlsOptions", options),
        ("_secureEstablished", no),
        ("_securePending", no),
        ("_newSessionPending", no),
        ("_controlReleased", no),
        ("secureConnecting", yes),
        ("_SNICallback", null),
    ] {
        write(cx, this, name, v)?;
    }
    put_at(cx, t, this, It::KAlpn, null)?;
    for (name, v) in [
        ("servername", null),
        ("alpnProtocol", null),
        ("authorized", no),
        ("authorizationError", null),
    ] {
        write(cx, this, name, v)?;
    }
    for (key, v) in [
        (It::KRes, null),
        (It::KSecureContext, null),
        (It::KVerified, no),
        (It::KPending, null),
    ] {
        put_at(cx, t, this, key, v)?;
    }

    let has_socket = cx.to_boolean(socket);
    let (mut below, mut handle, mut is_held) = (null, null, false);
    if has_socket {
        below = match is_plain_socket(cx, t, socket)? {
            true => socket,
            false => duplex::socket_of(cx, t, socket)?,
        };
        handle = read(cx, below, "_handle")?;
        let waits = read(cx, below, "writableLength")?;
        is_held = waits.as_number().is_some_and(|n| n > 0.0);
    }
    write(cx, this, "encrypted", yes)?;
    let made = wrap_handle(cx, t, this, [below, handle], is_held)?;
    listen_to_close(cx, t, this)?;

    let own = cx.new_object();
    net::define(cx, own, "handle", made)?;
    let half = read(
        cx,
        if has_socket { socket } else { options },
        "allowHalfOpen",
    )?;
    net::define(cx, own, "allowHalfOpen", half)?;
    let pause = read(cx, options, "pauseOnConnect")?;
    net::define(cx, own, "pauseOnCreate", pause)?;
    net::define(cx, own, "manualStart", yes)?;
    let onread = match has_socket {
        true => null,
        false => read(cx, options, "onread")?,
    };
    net::define(cx, own, "onread", onread)?;
    for name in [
        "highWaterMark",
        "signal",
        "noDelay",
        "keepAlive",
        "keepAliveInitialDelay",
    ] {
        let v = read(cx, options, name)?;
        net::define(cx, own, name, v)?;
    }
    let n = net_of(cx, t)?;
    let class = n.item(cx, net::It::Socket);
    cx.call(class, this, &[own.into()])?;

    write(cx, this, "ssl", made)?;
    let on_error = read(cx, this, "_tlsError")?;
    listen(cx, this, "on", "error", on_error)?;
    init_handle(cx, t, this, [socket, below])?;
    if is_held {
        // (an empty write ends behind the older ones: then the records can go)
        let done = closure(cx, t, on_older_done, &[this]);
        let empty = cx.key("").value();
        call_m(cx, below, "write", &[empty, done])?;
    }
    let later = function(cx, t, It::InitRead, ("initRead", 2), init_read)?;
    tick(cx, t, &[later, this, socket])
}

/// Is it a `net.Socket` with a handle that an engine can sit on?
fn is_plain_socket<'s>(cx: &mut Cx<'s>, t: Rec<'s>, socket: Local<'s>) -> JsResult<bool> {
    let n = net_of(cx, t)?;
    if !net::is_a(cx, n, socket, net::It::Socket)? {
        return Ok(false);
    }
    let Some(handle) = handle_of(cx, socket)? else {
        return Ok(false);
    };
    net::takes_engine(cx, n, handle)
}

fn on_older_done<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (t, state) = bound(cx, &args)?;
    let this = state.item(cx, 1u64);
    if cx.to_boolean(args.get(0)) {
        return call_m(cx, this, "destroy", &[args.get(0)]);
    }
    if let Some(handle) = handle_of(cx, this)? {
        wrap::release(cx, t, handle)?;
    }
    Ok(Local::undefined())
}

/// `initRead(tlsSocket, socket)`: what the socket below has read already belongs to the connection.
fn init_read_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (this, socket) = (args.get(0), args.get(1));
    let Some(handle) = handle_of(cx, this)? else {
        return Ok(Local::undefined());
    };
    if cx.to_boolean(socket) && is_true(cx, socket, "readableLength")? {
        loop {
            let bytes = call_m(cx, socket, "read", &[])?;
            if bytes.is_null() {
                break;
            }
            call_m(cx, handle, "receive", &[bytes])?;
        }
    }
    call_m(cx, this, "read", &[Local::int32(0)])
}

/// `this._wrapHandle(wrap, handle, hasActiveWriteFromPrevOwner)`.
fn wrap_handle<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    [below, mut handle]: [Local<'s>; 2],
    is_held: bool,
) -> JsResult<Local<'s>> {
    let options = read(cx, this, "_tlsOptions")?;
    let n = net_of(cx, t)?;
    if !cx.to_boolean(handle) {
        let is_pipe = is_true(cx, options, "pipe")?;
        handle = net::new_client(cx, n, is_pipe)?;
        net::write_at(cx, n, handle, net::It::Owner, this)?;
    }
    let mut secure = read(cx, options, "secureContext")?;
    if !cx.to_boolean(secure) {
        secure = read(cx, options, "credentials")?;
    }
    if !cx.to_boolean(secure) {
        let make = export(cx, t, "createSecureContext")?;
        secure = cx.call(make, Local::undefined(), &[options])?;
    }
    let inner = read(cx, secure, "context")?;
    let Some(rust) = context::native(cx, t, inner)? else {
        return Err(errors::throw_with(
            cx,
            Code::TlsInvalidContext,
            &["context"],
        ));
    };
    let engine = match is_true(cx, options, "isServer")? {
        true => TlsEngine::server(),
        false => TlsEngine::client(),
    };
    let parts = [handle, below, secure];
    let Some(made) = net::secure(cx, n, parts, (engine, Setup::new(rust)), is_held)? else {
        return Err(errors::throw_with(cx, Code::SocketClosed, &[]));
    };
    put_at(cx, t, this, It::KSecureContext, secure)?;
    put_at(cx, t, this, It::KRes, made)?;
    if cx.to_boolean(below) {
        let f = closure(cx, t, on_below_closed, &[this]);
        listen(cx, below, "on", "close", f)?;
    }
    Ok(made)
}

fn listen_to_close<'s>(cx: &mut Cx<'s>, t: Rec<'s>, this: Local<'s>) -> JsResult<()> {
    let name = ("onSocketCloseDestroySSL", 0);
    let f = function(cx, t, It::OnCloseDestroy, name, on_close)?;
    listen(cx, this, "on", "close", f)
}

fn on_below_closed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = bound(cx, &args)?;
    let this = state.item(cx, 1u64);
    call_m(cx, this, "destroy", &[])
}

/// `this[kReinitializeHandle](handle)`: the next try of a `connect()` to more than one address. `true`: `socket` is a
/// `TLSSocket`, and has a new handle above `fresh`.
pub(in crate::node) fn reinitialize<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    socket: Local<'s>,
    fresh: Local<'s>,
) -> JsResult<bool> {
    let Some(t) = loaded(cx, k)? else {
        return Ok(false);
    };
    if !is_a(cx, t, socket, It::Socket)? {
        return Ok(false);
    }
    let old = handle_of(cx, socket)?;
    let (mut name, mut session) = (Local::boolean(false), None);
    if let Some(old) = old {
        name = wrap::servername(cx, t, old)?;
        session = wrap::session(cx, t, old)?;
    }
    let n = net_of(cx, t)?;
    net::write_at(cx, n, fresh, net::It::Owner, socket)?;
    let made = wrap_handle(cx, t, socket, [Local::null(), fresh], false)?;
    if let Some(old) = old {
        call_m(cx, old, "close", &[])?;
    }
    write(cx, socket, "_handle", made)?;
    write(cx, socket, "ssl", made)?;
    init_handle(cx, t, socket, [Local::undefined(); 2])?;
    if cx.to_boolean(name) {
        let name = cx.to_rust_string(name)?;
        wrap::change(cx, t, made, |s| s.name = name)?;
    }
    if session.is_some() {
        wrap::change(cx, t, made, |s| s.session = session)?;
    }
    Ok(true)
}

/// The socket is closed.
fn on_close_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let later = function(cx, t, It::DestroySsl, ("destroySSL", 1), destroy_later)?;
    let n = net_of(cx, t)?;
    net::timer_call(cx, n, timers::set_immediate, &[later, this])?;
    put_at(cx, t, this, It::KRes, Local::null())?;
    Ok(Local::undefined())
}

fn destroy_later_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    call_m(cx, args.get(0), "_destroySSL", &[])
}

/// `_destroySSL()`: the connection of `ssl` ends, and a context that belongs to this connection only goes with it.
fn destroy_ssl_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let ssl = read(cx, this, "ssl")?;
    if cx.to_boolean(ssl) {
        call_m(cx, ssl, "destroySSL", &[])?;
    }
    write(cx, this, "ssl", Local::null())?;
    let secure = at(cx, t, this, It::KSecureContext)?;
    if cx.to_boolean(secure) && is_true(cx, secure, "singleUse")? {
        let inner = read(cx, secure, "context")?;
        if !inner.is_null() {
            call_m(cx, inner, "close", &[])?;
            write(cx, secure, "context", Local::null())?;
        }
    }
    put_at(cx, t, this, It::KSecureContext, Local::null())?;
    put_at(cx, t, this, It::KPending, Local::null())?;
    put_at(cx, t, this, It::KVerified, Local::boolean(false))?;
    Ok(Local::undefined())
}

// ---- _init --------------------------------------------------------------------------------------------------------------

/// `--tls-keylog=<file>`: each line of 'keylog' goes to the file.
fn listen_for_file<'s>(cx: &mut Cx<'s>, t: Rec<'s>, this: Local<'s>) -> JsResult<()> {
    static TOLD: AtomicBool = AtomicBool::new(false);
    let rt = rt(cx)?;
    let Some(file) = rt.node.text("--tls-keylog").filter(|f| !f.is_empty()) else {
        return Ok(());
    };
    if !TOLD.swap(true, Ordering::Relaxed) {
        let line = format!(
            "Using --tls-keylog makes TLS connections insecure by writing secret key material to file {file}"
        );
        warn(cx, t, &line, &[])?;
    }
    let f = function(cx, t, It::OnKeylogFile, ("", 1), keylog_file)?;
    listen(cx, this, "on", "keylog", f)
}

/// The line is in the file before the next step of the handshake. (node appends at a thread of its pool, and lines can
/// change their order there.)
fn keylog_file_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    static TOLD: AtomicBool = AtomicBool::new(false);
    let rt = rt(cx)?;
    let (Some(file), Some(line)) = (rt.node.text("--tls-keylog"), bytes_of(cx, args.get(0))?)
    else {
        return Ok(Local::undefined());
    };
    let mut how = std::fs::OpenOptions::new();
    how.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
    let wrote = how.open(file).and_then(|mut f| f.write_all(&line));
    if let Err(e) = wrote
        && !TOLD.swap(true, Ordering::Relaxed)
    {
        let line = format!("Failed to write TLS keylog (this warning will not be repeated): {e}");
        warn(cx, t, &line, &[])?;
    }
    Ok(Local::undefined())
}

fn keylog_listener_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let keylog = cx.key("keylog").value();
    if cx.is_strictly_equal(args.get(0), keylog)
        && let Some(handle) = handle_of(cx, this)?
    {
        wrap::change(cx, t, handle, |s| s.wants_keylog = true)?;
        let f = t.item(cx, It::KeylogNewListener);
        listen(cx, this, "removeListener", "newListener", f)?;
    }
    Ok(Local::undefined())
}

fn session_listener_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let session = cx.key("session").value();
    if cx.is_strictly_equal(args.get(0), session)
        && let Some(handle) = handle_of(cx, this)?
    {
        wrap::change(cx, t, handle, |s| s.wants_sessions = true)?;
        let f = t.item(cx, It::NewListener);
        listen(cx, this, "removeListener", "newListener", f)?;
    }
    Ok(Local::undefined())
}

fn init_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    init_handle(cx, t, this, [args.get(0), args.get(1)])?;
    Ok(Local::undefined())
}

/// `_init(socket, wrap)`: what the options say for the new handle.
fn init_handle<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    [socket, below]: [Local<'s>; 2],
) -> JsResult<()> {
    let options = read(cx, this, "_tlsOptions")?;
    let Some(handle) = handle_of(cx, this)? else {
        return Ok(());
    };
    let server = read(cx, options, "server")?;
    write(cx, this, "server", server)?;
    let is_server = is_true(cx, options, "isServer")?;
    let asks = is_true(cx, options, "requestCert")? || !is_server;
    let needs = is_true(cx, options, "rejectUnauthorized")?;
    write(cx, this, "_requestCert", Local::boolean(asks))?;
    write(cx, this, "_rejectUnauthorized", Local::boolean(needs))?;
    if asks || needs {
        wrap::set_verify_mode(cx, t, handle, asks, needs)?;
    }
    // (a second handle of the same socket: its listeners are there, or had their event)
    let is_again = at(cx, t, this, It::KConnectOptions)?;
    let is_again = cx.to_boolean(is_again);
    if !is_again {
        let name = ("keylogNewListener", 1);
        let f = function(cx, t, It::KeylogNewListener, name, keylog_listener)?;
        listen(cx, this, "on", "newListener", f)?;
        listen_for_file(cx, t, this)?;
    } else if count(cx, this, "keylog")? > 0.0 {
        wrap::change(cx, t, handle, |s| s.wants_keylog = true)?;
    }

    if is_server {
        init_server(cx, t, this, [options, handle, server])?;
    } else {
        let session = read(cx, options, "session")?;
        if cx.to_boolean(session) {
            call_m(cx, handle, "setSession", &[session])?;
        }
        if !is_again {
            let f = function(cx, t, It::NewListener, ("newListener", 1), session_listener)?;
            listen(cx, this, "on", "newListener", f)?;
        } else if count(cx, this, "session")? > 0.0 {
            wrap::change(cx, t, handle, |s| s.wants_sessions = true)?;
        }
    }

    let protocols = read(cx, options, "ALPNProtocols")?;
    if cx.to_boolean(protocols) {
        let wire = bytes_of(cx, protocols)?.unwrap_or_default();
        wrap::change(cx, t, handle, |s| {
            s.protocols = Some(identity::split(&wire))
        })?;
    }
    let psk = read(cx, options, "pskCallback")?;
    if cx.to_boolean(psk) {
        // (as a node with BoringSSL: the option does nothing, and a handshake with no certificate fails)
        let line = "The option pskCallback has no effect: this build has no pre-shared keys";
        warn(cx, t, line, &[])?;
    }
    if is_again && !is_server {
        let chosen = at(cx, t, this, It::KConnectOptions)?;
        let name = read(cx, chosen, "servername")?;
        if cx.to_boolean(name) {
            call_m(cx, this, "setServername", &[name])?;
        }
    }
    let timeout = read(cx, options, "handshakeTimeout")?;
    if timeout.as_number().is_some_and(|ms| ms > 0.0) {
        let f = read(cx, this, "_handleTimeout")?;
        call_m(cx, this, "setTimeout", &[timeout, f])?;
    }

    let n = net_of(cx, t)?;
    if net::is_a(cx, n, socket, net::It::Socket)? {
        write(cx, this, "_parent", socket)?;
        let connecting = is_true(cx, socket, "connecting")? || handle_of(cx, socket)?.is_none();
        write(cx, this, "connecting", Local::boolean(connecting))?;
        let f = closure(cx, t, on_below_connected, &[this]);
        listen(cx, socket, "once", "connect", f)?;
    }
    if cx.to_boolean(below) {
        let f = closure(cx, t, on_below_error, &[this]);
        listen(cx, below, "on", "error", f)?;
    } else {
        write(cx, this, "connecting", Local::boolean(true))?;
    }
    Ok(())
}

/// The part of `_init` for a server.
fn init_server<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    [options, handle, server]: [Local<'s>; 3],
) -> JsResult<()> {
    let alpn = read(cx, options, "ALPNCallback")?;
    if cx.to_boolean(alpn) {
        validate::function(cx, alpn, "options.ALPNCallback".into())?;
        put_at(cx, t, this, It::KAlpn, alpn)?;
    }
    if cx.to_boolean(server) {
        if count(cx, server, "resumeSession")? > 0.0 || count(cx, server, "newSession")? > 0.0 {
            wrap::change(cx, t, handle, |s| s.wants_sessions = true)?;
        }
        if count(cx, server, "OCSPRequest")? > 0.0 {
            wrap::change(cx, t, handle, |s| s.has_cert_step = true)?;
        }
    }
    let sni = read(cx, options, "SNICallback")?;
    if !cx.to_boolean(sni) {
        return Ok(());
    }
    let default = t.item(cx, It::SniCallback);
    if sni.is_same_bits(&default) {
        // (the contexts of `addContext`)
        let contexts = match cx.to_boolean(server) {
            true => read(cx, server, "_contexts")?,
            false => return Ok(()),
        };
        if super::length(cx, contexts)? == 0 {
            return Ok(());
        }
    }
    validate::function(cx, sni, "options.SNICallback".into())?;
    write(cx, this, "_SNICallback", sni)?;
    wrap::change(cx, t, handle, |s| s.has_cert_step = true)
}

fn on_below_connected<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = bound(cx, &args)?;
    let this = state.item(cx, 1u64);
    write(cx, this, "connecting", Local::boolean(false))?;
    emit(cx, this, "connect", &[])
}

fn on_below_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = bound(cx, &args)?;
    let this = state.item(cx, 1u64);
    call_m(cx, this, "_emitTLSError", &[args.get(0)])
}

// ---- the methods --------------------------------------------------------------------------------------------------------------

fn disable_renegotiation_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    put_at(cx, t, this, It::KDisableReneg, Local::boolean(true))?;
    Ok(Local::undefined())
}

/// `renegotiate(options, callback)`: TLS 1.3 has none, and rustls has none for TLS 1.2.
fn renegotiate_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (options, callback) = (args.get(0), args.get(1));
    validate::object(cx, options, "options".into(), 0)?;
    if !callback.is_undefined() {
        validate::function(cx, callback, "callback".into())?;
    }
    if is_true(cx, this, "destroyed")? {
        return Ok(Local::undefined());
    }
    for (name, own) in [
        ("requestCert", "_requestCert"),
        ("rejectUnauthorized", "_rejectUnauthorized"),
    ] {
        let v = read(cx, options, name)?;
        if !v.is_undefined() {
            let v = Local::boolean(cx.to_boolean(v));
            write(cx, this, own, v)?;
        }
    }
    if cx.to_boolean(callback) {
        let e = host::error_of(cx, Code::TlsRenegotiationUnsupported, &[])?;
        tick(cx, t, &[callback, e])?;
    }
    Ok(Local::boolean(false))
}

fn export_keys_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let limits = (1.0, f64::from(u32::MAX));
    validate::integer(cx, args.get(0), "length".into(), limits)?;
    validate::string(cx, args.get(1), "label".into())?;
    if !args.get(2).is_undefined() {
        validate::buffer(cx, args.get(2), "context".into())?;
    }
    if !is_true(cx, this, "_secureEstablished")? {
        return Err(errors::throw_with(cx, Code::TlsInvalidState, &[]));
    }
    let all: [Local<'s>; 3] = std::array::from_fn(|i| args.get(i));
    let handle = read(cx, this, "_handle")?;
    call_m(cx, handle, "exportKeyingMaterial", &all)
}

fn set_fragment_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    net::int32(cx, args.get(0), "size", i32::MIN, i32::MAX)?;
    let handle = read(cx, this, "_handle")?;
    let done = call_m(cx, handle, "setMaxSendFragment", &[args.get(0)])?;
    Ok(Local::boolean(done.as_number() == Some(1.0)))
}

fn handle_timeout_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let e = host::error_of(cx, Code::TlsHandshakeTimeout, &[])?;
    call_m(cx, this, "_emitTLSError", &[e])
}

fn emit_error_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let e = call_m(cx, this, "_tlsError", &[args.get(0)])?;
    if cx.to_boolean(e) {
        emit(cx, this, "error", &[e])?;
    }
    Ok(Local::undefined())
}

fn tls_error_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    emit(cx, this, "_tlsError", &[args.get(0)])?;
    Ok(match is_true(cx, this, "_controlReleased")? {
        true => args.get(0),
        false => Local::null(),
    })
}

fn release_control_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    release_control(cx, this).map(Local::boolean)
}

/// `_releaseControl()`: from now on the program hears of errors.
pub(super) fn release_control<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<bool> {
    if is_true(cx, this, "_controlReleased")? {
        return Ok(false);
    }
    write(cx, this, "_controlReleased", Local::boolean(true))?;
    let f = read(cx, this, "_tlsError")?;
    listen(cx, this, "removeListener", "error", f)?;
    Ok(true)
}

fn finish_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    finish_init(cx, t, this)?;
    Ok(Local::undefined())
}

/// `_finishInit()`: the handshake is over.
pub(super) fn finish_init<'s>(cx: &mut Cx<'s>, t: Rec<'s>, this: Local<'s>) -> JsResult<()> {
    let Some(handle) = handle_of(cx, this)? else {
        return Ok(());
    };
    let protocol = wrap::alpn(cx, t, handle)?;
    write(cx, this, "alpnProtocol", protocol)?;
    if read(cx, this, "servername")?.is_null() {
        let name = wrap::servername(cx, t, handle)?;
        write(cx, this, "servername", name)?;
    }
    write(cx, this, "_secureEstablished", Local::boolean(true))?;
    let options = read(cx, this, "_tlsOptions")?;
    let timeout = read(cx, options, "handshakeTimeout")?;
    if timeout.as_number().is_some_and(|ms| ms > 0.0) {
        let f = read(cx, this, "_handleTimeout")?;
        call_m(cx, this, "setTimeout", &[Local::int32(0), f])?;
    }
    emit(cx, this, "secure", &[])?;
    Ok(())
}

fn start_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    start(cx, t, this)?;
    Ok(Local::undefined())
}

/// `_start()` of a client.
pub(super) fn start<'s>(cx: &mut Cx<'s>, t: Rec<'s>, this: Local<'s>) -> JsResult<()> {
    if is_true(cx, this, "connecting")? {
        let f = read(cx, this, "_start")?;
        return listen(cx, this, "once", "connect", f);
    }
    let Some(handle) = handle_of(cx, this)? else {
        return Ok(());
    };
    let options = read(cx, this, "_tlsOptions")?;
    if is_true(cx, options, "requestOCSP")? {
        wrap::change(cx, t, handle, |s| s.wants_ocsp = true)?;
    }
    wrap::start_client(cx, t, handle)
}

fn set_servername_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let name = args.get(0);
    validate::string(cx, name, "name".into())?;
    let options = read(cx, this, "_tlsOptions")?;
    if is_true(cx, options, "isServer")? {
        return Err(errors::throw_with(cx, Code::TlsSniFromServer, &[]));
    }
    let name = cx.to_rust_string(name)?;
    let handle = read(cx, this, "_handle")?;
    wrap::change(cx, t, handle, |s| s.name = name)?;
    Ok(Local::undefined())
}

// ---- sessions ------------------------------------------------------------------------------------------------------------------------------

/// What stands before a session that a client gives the program, with the name of the server that it holds for.
const PREFIX: &[u8] = b"\0nodejs:tls:session:1\0";

/// `getSessionServerIdentity(options)`.
pub(super) fn identity_of<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<Local<'s>> {
    if !options.is_undefined_or_null() {
        for name in ["servername", "host"] {
            let v = read(cx, options, name)?;
            if cx.to_boolean(v) {
                return Ok(v);
            }
        }
        let socket = read(cx, options, "socket")?;
        if !socket.is_undefined_or_null() {
            let v = read(cx, socket, "_host")?;
            if cx.to_boolean(v) {
                return Ok(v);
            }
        }
    }
    text(cx, "localhost")
}

/// The options of `connect()`, or those of the constructor.
fn options_of<'s>(cx: &mut Cx<'s>, t: Rec<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let options = at(cx, t, this, It::KConnectOptions)?;
    match cx.to_boolean(options) {
        true => Ok(options),
        false => read(cx, this, "_tlsOptions"),
    }
}

/// `wrapSessionState(session, options)`.
pub(super) fn wrapped_session<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    session: &[u8],
) -> JsResult<Local<'s>> {
    let options = options_of(cx, t, this)?;
    if !options.is_undefined_or_null() && is_true(cx, options, "isServer")? {
        return buffer(cx, t, session);
    }
    let name = identity_of(cx, options)?;
    let name = cx.to_rust_string(name)?;
    let len = u16::try_from(name.len()).unwrap_or(u16::MAX);
    let parts = [PREFIX, &len.to_be_bytes(), name.as_bytes(), session];
    buffer(cx, t, &parts.concat())
}

/// `getSessionForReuse(session, options)`: the bytes for the engine. `None`: a session of another server, or one
/// whose server nobody checked.
pub(super) fn session_for_reuse<'s>(
    cx: &mut Cx<'s>,
    session: Local<'s>,
    options: Local<'s>,
) -> JsResult<Option<Vec<u8>>> {
    let bytes = if let Some(s) = session.as_string() {
        let flat = cx.flatten(s)?;
        match cx.json_units(flat) {
            JsStr::Latin1(units) => units.to_vec(),
            JsStr::Utf16(units) => units.iter().map(|u| *u as u8).collect::<Vec<u8>>(),
        }
    } else {
        match bytes_of(cx, session)? {
            Some(b) => b,
            None => return Ok(None),
        }
    };
    let has_options = !options.is_undefined_or_null();
    if has_options && is_true(cx, options, "isServer")? {
        return Ok(Some(bytes));
    }
    let named = bytes.strip_prefix(PREFIX).and_then(|rest| {
        let (len, rest) = rest.split_first_chunk::<2>()?;
        rest.split_at_checked(usize::from(u16::from_be_bytes(*len)))
    });
    if let Some((name, inner)) = named {
        let wanted = identity_of(cx, options)?;
        let is_same = cx.to_rust_string(wanted)?.as_bytes() == name;
        return Ok(is_same.then(|| inner.to_vec()));
    }
    let checks = !has_options || read(cx, options, "rejectUnauthorized")?.as_bool() != Some(false);
    Ok((!checks).then_some(bytes))
}

fn set_session_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let options = options_of(cx, t, this)?;
    if let Some(session) = session_for_reuse(cx, args.get(0), options)? {
        let handle = read(cx, this, "_handle")?;
        wrap::change(cx, t, handle, |s| s.session = Some(session))?;
    }
    Ok(Local::undefined())
}

fn get_session_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let Some(handle) = handle_of(cx, this)? else {
        return Ok(Local::null());
    };
    match wrap::session(cx, t, handle)? {
        Some(s) => wrapped_session(cx, t, this, &s),
        None => Ok(Local::undefined()),
    }
}

// ---- certificates -----------------------------------------------------------------------------------------------------------------------------

/// The object of a certificate as a program sees it: `{}` for none.
fn shown<'s>(cx: &mut Cx<'s>, cert: Local<'s>) -> JsResult<Local<'s>> {
    Ok(match cert.is_undefined_or_null() {
        true => cx.new_object().into(),
        false => cert,
    })
}

fn get_peer_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let Some(handle) = handle_of(cx, this)? else {
        return Ok(Local::null());
    };
    // (the native code of node looks for `true`)
    let detailed = args.get(0).as_bool() == Some(true);
    let cert = wrap::peer_certificate(cx, t, handle, detailed)?;
    shown(cx, cert)
}

fn get_own_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let Some(handle) = handle_of(cx, this)? else {
        return Ok(Local::null());
    };
    let cert = call_m(cx, handle, "getCertificate", &[])?;
    shown(cx, cert)
}

fn get_peer_x509_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    match handle_of(cx, this)? {
        Some(handle) => call_m(cx, handle, "getPeerX509Certificate", &[]),
        None => Ok(Local::undefined()),
    }
}

fn get_x509_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    match handle_of(cx, this)? {
        Some(handle) => call_m(cx, handle, "getX509Certificate", &[]),
        None => Ok(Local::undefined()),
    }
}

fn set_key_cert_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let Some(handle) = handle_of(cx, this)? else {
        return Ok(Local::undefined());
    };
    let secure = server::secure_context(cx, t, args.get(0))?;
    if let Some(c) = context::of_any(cx, t, secure)? {
        wrap::use_context(cx, t, handle, c)?;
    }
    Ok(Local::undefined())
}

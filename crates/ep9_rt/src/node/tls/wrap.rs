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
// Ported for ep9 from Node.js lib/internal/tls/wrap.js and src/crypto/crypto_tls.cc (v24.22.1).

//! The methods of `tlsSocket._handle`, and what the events of the engine do.
//!
//! ```text
//!  Event::Hello ─► 'resumeSession' ─► SNICallback ─► 'OCSPRequest' ─► ALPN ─► TlsEngine::answer
//!                  each of them only if the program listens; its callback goes on with the next one
//!  Event::Store ─► 'newSession' ─► done() ─► the records of the handshake go out
//!  Event::Secure ─► _finishInit() ─► 'secure'
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::rc::Rc;

use ep9_tls::pki::{self, Cert, Purpose, Verdict};
use ep9_tls::{Answer, Context, Event, TlsEngine, ciphers};
use ep9_vm::{Args, Cx, ErrorKind, HostFn, HostTable, JsObject, JsResult, Local};

use super::super::crypto::seam;
use super::super::errors::{self, Code, host};
use super::super::net::{self, call_m, emit, is_true, read, text, write};
use super::{
    It, Rec, at, bound, buffer, bytes_of, closure, context, count, identity, is_first, list_of,
    loaded, methods, net_of, object_of, put_at, rt, tls_error,
};
use crate::net::sock::{self, Setup};

methods! {
    get_servername => get_servername_steps;
    get_alpn => get_alpn_steps;
    get_cipher => get_cipher_steps;
    get_protocol => get_protocol_steps;
    get_key_info => get_key_info_steps;
    get_sigalgs => get_sigalgs_steps;
    get_session => get_session_steps;
    get_peer => get_peer_steps;
    get_own => get_own_steps;
    get_x509 => get_x509_steps;
    get_peer_x509 => get_peer_x509_steps;
    has_peer => has_peer_steps;
    is_reused => is_reused_steps;
    verify => verify_steps;
    export_keys => export_steps;
    set_fragment => set_fragment_steps;
    set_key_cert => set_key_cert_steps;
    set_protocols => set_protocols_steps;
    set_session => set_session_steps;
    set_servername => set_servername_steps;
    set_verify => set_verify_steps;
    receive => receive_steps;
    start => start_steps;
    go_on => go_on_steps;
    close => close_steps;
    destroy_ssl => destroy_ssl_steps;
    nothing => nothing_steps;
}

pub(super) fn table(t: &mut HostTable) {
    t.file("node:tls");
    let rows: [(&'static str, HostFn); 41] = [
        ("close", close),
        ("destroySSL", destroy_ssl),
        ("enableALPNCb", nothing),
        ("enableCertCb", flag::<CERT>),
        ("enableKeylogCallback", flag::<KEYLOG>),
        ("enableSessionCallbacks", flag::<SESSIONS>),
        ("enableTrace", nothing),
        ("getServername", get_servername),
        ("newSessionDone", go_on),
        ("receive", receive),
        ("requestOCSP", flag::<OCSP>),
        ("setALPNProtocols", set_protocols),
        ("setKeyCert", set_key_cert),
        ("setServername", set_servername),
        ("setSession", set_session),
        ("setVerifyMode", set_verify),
        ("start", start),
        ("exportKeyingMaterial", export_keys),
        ("isSessionReused", is_reused),
        ("getALPNNegotiatedProtocol", get_alpn),
        ("getCertificate", get_own),
        ("getX509Certificate", get_x509),
        ("getCipher", get_cipher),
        ("getEphemeralKeyInfo", get_key_info),
        ("getFinished", nothing),
        ("getPeerCertificate", get_peer),
        ("getPeerX509Certificate", get_peer_x509),
        ("hasPeerCertificate", has_peer),
        ("getPeerFinished", nothing),
        ("getProtocol", get_protocol),
        ("getSession", get_session),
        ("getSharedSigalgs", get_sigalgs),
        ("getTLSTicket", nothing),
        ("verifyError", verify),
        ("setMaxSendFragment", set_fragment),
        ("writesIssuedByPrevListenerDone", go_on),
        ("open", proxy::<0>),
        ("setSimultaneousAccepts", proxy::<1>),
        ("setBlocking", proxy::<2>),
        ("hasPendingRead", proxy::<3>),
        ("setPendingInstances", proxy::<4>),
    ];
    for (name, f) in rows {
        t.method(name, 0, f);
    }
}

// ---- small steps ----------------------------------------------------------------------------------------------------------

fn id_of<'s>(cx: &mut Cx<'s>, t: Rec<'s>, handle: Local<'s>) -> JsResult<Option<u32>> {
    let n = net_of(cx, t)?;
    net::id_of(cx, n, handle)
}

/// Looks at the connection of `handle`: `None` if it is closed.
fn look<'s, R>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    handle: Local<'s>,
    f: impl FnOnce(&TlsEngine, &Setup) -> R,
) -> JsResult<Option<R>> {
    let Some(id) = id_of(cx, t, handle)? else {
        return Ok(None);
    };
    Ok(rt(cx)?.lp.socks(|net| net.sock_look(id, f)))
}

/// Changes what the program set for the connection of `handle`.
pub(super) fn change<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    handle: Local<'s>,
    f: impl FnOnce(&mut Setup),
) -> JsResult<()> {
    if let Some(id) = id_of(cx, t, handle)? {
        rt(cx)?.lp.socks(|net| net.sock_setup(id, f));
    }
    Ok(())
}

fn owner_of<'s>(cx: &mut Cx<'s>, t: Rec<'s>, handle: Local<'s>) -> JsResult<Local<'s>> {
    let n = net_of(cx, t)?;
    net::read_at(cx, n, handle, net::It::Owner)
}

/// `owner.destroy(err)`.
fn destroy<'s>(cx: &mut Cx<'s>, owner: Local<'s>, e: Local<'s>) -> JsResult<()> {
    call_m(cx, owner, "destroy", &[e])?;
    Ok(())
}

fn destroy_with<'s>(cx: &mut Cx<'s>, owner: Local<'s>, code: Code) -> JsResult<()> {
    let e = host::error_of(cx, code, &[])?;
    destroy(cx, owner, e)
}

/// `try { f() } catch (err) { owner.destroy(err) }`; `None` after an error.
fn guarded<'s, R>(
    cx: &mut Cx<'s>,
    owner: Local<'s>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<R>,
) -> JsResult<Option<R>> {
    match f(cx) {
        Ok(r) => Ok(Some(r)),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            destroy(cx, owner, e)?;
            Ok(None)
        }
    }
}

const CERT: usize = 0;
const KEYLOG: usize = 1;
const SESSIONS: usize = 2;
const OCSP: usize = 3;

fn flag<'s, const WHICH: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Rec::of(cx, &args)?;
    change(cx, t, this, |s| match WHICH {
        CERT => s.has_cert_step = true,
        KEYLOG => s.wants_keylog = true,
        SESSIONS => s.wants_sessions = true,
        _ => s.wants_ocsp = true,
    })?;
    Ok(Local::undefined())
}

/// A method of the handle below, if it has one of the name.
fn proxy<'s, const WHICH: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let names = [
        "open",
        "setSimultaneousAccepts",
        "setBlocking",
        "hasPendingRead",
        "setPendingInstances",
    ];
    let parent = read(cx, this, "_parent")?;
    let f = read(cx, parent, names.get(WHICH).copied().unwrap_or_default())?;
    match cx.to_boolean(f) {
        true => cx.call_args(f, parent, args.rest(0)),
        false => Ok(Local::undefined()),
    }
}

fn nothing_steps<'s>(
    _cx: &mut Cx<'s>,
    _t: Rec<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

// ---- what is known of a connection -------------------------------------------------------------------------------------------

/// The name that the client sent, or that this client sends; or false.
pub(super) fn servername<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    handle: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = look(cx, t, handle, |e, s| match e.hello() {
        Some(h) => h.server_name.clone(),
        None => s.name.clone(),
    })?;
    match name {
        Some(name) if !name.is_empty() => text(cx, &name),
        _ => Ok(Local::boolean(false)),
    }
}

fn get_servername_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    servername(cx, t, this)
}

/// The protocol of ALPN, or false.
pub(super) fn alpn<'s>(cx: &mut Cx<'s>, t: Rec<'s>, handle: Local<'s>) -> JsResult<Local<'s>> {
    match look(cx, t, handle, |e, _| e.info().alpn)?.flatten() {
        Some(p) => {
            let p = p.iter().map(|b| char::from(*b)).collect::<String>();
            Ok(cx.key(&p).value())
        }
        None => Ok(Local::boolean(false)),
    }
}

fn get_alpn_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    alpn(cx, t, this)
}

fn get_cipher_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let Some(suite) = look(cx, t, this, |e, _| e.info().suite)?.flatten() else {
        return Ok(Local::undefined());
    };
    let name = text(cx, suite.name)?;
    let standard = text(cx, suite.standard)?;
    let version = text(cx, suite.version)?;
    let fields = [
        ("name", name),
        ("standardName", standard),
        ("version", version),
    ];
    Ok(object_of(cx, &fields)?.into())
}

fn get_protocol_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let known = look(cx, t, this, |e, _| e.info().protocol)?.unwrap_or_default();
    text(cx, if known.is_empty() { "TLSv1.3" } else { known })
}

/// `{ type: 'TLSGroup', name, size }`, as a node with BoringSSL; null on a server.
fn get_key_info_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let Some(group) = look(cx, t, this, |e, _| (!e.is_server()).then(|| e.info().group))? else {
        return Ok(Local::undefined());
    };
    let Some(group) = group else {
        return Ok(Local::null());
    };
    let Some(group) = group else {
        return Ok(cx.new_object().into());
    };
    let kind = text(cx, "TLSGroup")?;
    let name = text(cx, ciphers::group_name(group))?;
    let fields = [("type", kind), ("name", name), ("size", Local::undefined())];
    Ok(object_of(cx, &fields)?.into())
}

fn get_sigalgs_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let shared = look(cx, t, this, |e, s| {
        e.hello().map(|h| s.context.shared_schemes(&h.schemes))
    })?;
    let all = shared.flatten().unwrap_or_default();
    list_of(cx, all.iter().filter_map(|s| ciphers::scheme_name(*s)))
}

/// The session of a client: a name for it, which `setSession` takes. undefined: there is none yet.
pub(super) fn session<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    handle: Local<'s>,
) -> JsResult<Option<Vec<u8>>> {
    let Some(id) = id_of(cx, t, handle)? else {
        return Ok(None);
    };
    let token = rt(cx)?
        .lp
        .socks(|net| net.sock_engine(id, |e, _, _| e.token()))
        .flatten();
    Ok(token.map(|t| t.to_vec()))
}

fn get_session_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    match session(cx, t, this)? {
        Some(s) => buffer(cx, t, &s),
        None => Ok(Local::undefined()),
    }
}

pub(super) fn is_reused_of<'s>(cx: &mut Cx<'s>, t: Rec<'s>, handle: Local<'s>) -> JsResult<bool> {
    Ok(look(cx, t, handle, |e, _| e.info().is_reused)?.unwrap_or(false))
}

fn is_reused_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    is_reused_of(cx, t, this).map(Local::boolean)
}

// ---- certificates -----------------------------------------------------------------------------------------------------------------

pub(super) fn has_certificate<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    handle: Local<'s>,
) -> JsResult<bool> {
    Ok(look(cx, t, handle, |e, _| !e.peer().is_empty())?.unwrap_or(false))
}

fn has_peer_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    has_certificate(cx, t, this).map(Local::boolean)
}

/// The certificates that the peer sent, leaf first.
fn peer<'s>(cx: &mut Cx<'s>, t: Rec<'s>, handle: Local<'s>) -> JsResult<Vec<Cert>> {
    let certs = look(cx, t, handle, |e, _| {
        let all = e
            .peer()
            .into_iter()
            .map_while(|der| Cert::from_der(der).ok());
        all.collect::<Vec<Cert>>()
    })?;
    Ok(certs.unwrap_or_default())
}

/// The check of the certificates of the peer and the chain that it found: made once for a connection. `None`: the
/// peer sent none.
pub(super) fn checked<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    handle: Local<'s>,
) -> JsResult<Option<(Verdict, Vec<Cert>)>> {
    let known = look(cx, t, handle, |e, s| {
        let context = Rc::clone(Context::of_name(&s.context, s.chosen.as_ref()));
        // (how strong the chain must be says the context that the connection started with)
        let level = s.context.look(|s| s.level);
        (s.checked.clone(), context, level, e.is_server())
    })?;
    let Some((known, context, level, is_server)) = known else {
        return Ok(None);
    };
    if known.is_some() {
        return Ok(known);
    }
    let certs = peer(cx, t, handle)?;
    let Some((leaf, rest)) = certs.split_first() else {
        return Ok(None);
    };
    let store = context::store_of(cx, &context)?;
    let purpose = if is_server {
        Purpose::Client
    } else {
        Purpose::Server
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.map_or(0, |d| d.as_secs() as i64);
    let (verdict, chain) = pki::verify(&store, leaf, rest, now, purpose);
    let found = (ep9_tls::weigh(verdict, &chain, level), chain);
    change(cx, t, handle, |s| s.checked = Some(found.clone()))?;
    Ok(Some(found))
}

/// `verifyError()`: null, or why the peer is not to trust.
pub(super) fn verify_error<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    handle: Local<'s>,
) -> JsResult<Local<'s>> {
    let (name, message) = match checked(cx, t, handle)? {
        Some((v, _)) if v.code == 0 => return Ok(Local::null()),
        Some((v, _)) => (v.name, v.message),
        None => {
            // (as OpenSSL: a session of TLS 1.3 without a certificate is no error)
            let is_resumed = look(cx, t, handle, |e, _| {
                let info = e.info();
                e.is_server() && info.is_reused && info.protocol == "TLSv1.3"
            })?;
            if is_resumed == Some(true) {
                return Ok(Local::null());
            }
            (
                "UNABLE_TO_GET_ISSUER_CERT",
                "unable to get issuer certificate",
            )
        }
    };
    let is_local = matches!(
        name,
        "UNABLE_TO_VERIFY_LEAF_SIGNATURE"
            | "DEPTH_ZERO_SELF_SIGNED_CERT"
            | "UNABLE_TO_GET_ISSUER_CERT"
    );
    let hint = "; if the root CA is installed locally, try running Node.js with --use-system-ca";
    let message = format!("{message}{}", if is_local { hint } else { "" });
    let thrown = cx.throw_error(ErrorKind::Error, &message);
    let e = cx.catch_exception(thrown)?;
    let code = text(cx, name)?;
    write(cx, e, "code", code)?;
    Ok(e)
}

fn verify_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    verify_error(cx, t, this)
}

/// `getPeerCertificate(detailed)` of the handle.
pub(super) fn peer_certificate<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    handle: Local<'s>,
    detailed: bool,
) -> JsResult<Local<'s>> {
    if !detailed {
        let certs = peer(cx, t, handle)?;
        return seam::legacy_cert(cx, &certs, false);
    }
    let chain = checked(cx, t, handle)?
        .map(|(_, chain)| chain)
        .unwrap_or_default();
    match chain.is_empty() {
        true => {
            let certs = peer(cx, t, handle)?;
            seam::legacy_cert(cx, &certs, true)
        }
        false => seam::legacy_cert(cx, &chain, true),
    }
}

fn get_peer_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    peer_certificate(cx, t, this, args.get(0).as_bool() == Some(true))
}

/// The certificate of this side.
fn own_leaf<'s>(cx: &mut Cx<'s>, t: Rec<'s>, this: Local<'s>) -> JsResult<Option<Cert>> {
    let leaf = look(cx, t, this, |_, s| {
        let context = Context::of_name(&s.context, s.chosen.as_ref());
        context.look(|s| s.leaf().cloned())
    })?;
    Ok(leaf.flatten())
}

fn get_own_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let own = own_leaf(cx, t, this)?;
    seam::legacy_cert(cx, own.as_slice(), false)
}

/// The certificates that the peer sent, each one as the `issuerCertificate` of the one before it.
fn get_peer_x509_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let certs = peer(cx, t, this)?;
    seam::x509_object(cx, &certs)
}

fn get_x509_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let own = own_leaf(cx, t, this)?;
    seam::x509_object(cx, own.as_slice())
}

// ---- what a program sets ------------------------------------------------------------------------------------------------------------

/// The bytes of a Buffer, or the error of the native code of node.
fn needs_buffer<'s>(cx: &mut Cx<'s>, v: Local<'s>, what: &str) -> JsResult<Vec<u8>> {
    if let Some(bytes) = bytes_of(cx, v)?.filter(|_| !v.is_string()) {
        return Ok(bytes);
    }
    let line = format!("{what} must be a buffer");
    let code = "ERR_INVALID_ARG_TYPE";
    Err(errors::coded_error(cx, ErrorKind::TypeError, &line, code))
}

fn export_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let len = cx.to_uint32(args.get(0))? as usize;
    let label = bytes_of(cx, args.get(1))?.unwrap_or_default();
    let inner = bytes_of(cx, args.get(2))?;
    let res = look(cx, t, this, |e, _| e.export(&label, inner.as_deref(), len))?;
    match res {
        Some(Ok(out)) => buffer(cx, t, &out),
        Some(Err(ep9_tls::ExportError::Ssl(e))) => {
            let err = tls_error(cx, &e)?;
            Err(cx.throw(err))
        }
        Some(Err(ep9_tls::ExportError::NotEstablished)) | None => {
            Err(errors::throw_with(cx, Code::TlsInvalidState, &[]))
        }
    }
}

fn set_fragment_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = cx.to_int32(args.get(0))?;
    let Some(id) = id_of(cx, t, this)? else {
        return Ok(Local::int32(0));
    };
    let n = usize::try_from(n).unwrap_or(0);
    let done = rt(cx)?
        .lp
        .socks(|net| net.sock_engine(id, |e, _, _| e.set_fragment(n)));
    Ok(Local::int32(i32::from(done == Some(true))))
}

fn set_key_cert_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    match context::native(cx, t, args.get(0))? {
        Some(c) => {
            change(cx, t, this, |s| s.chosen = Some(c))?;
            Ok(Local::undefined())
        }
        None => Err(cx.throw_type_error("Must give a SecureContext as first argument")),
    }
}

fn set_protocols_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let wire = needs_buffer(cx, args.get(0), "Protocols")?;
    change(cx, t, this, |s| s.protocols = Some(identity::split(&wire)))?;
    Ok(Local::undefined())
}

fn set_session_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let session = needs_buffer(cx, args.get(0), "Session")?;
    change(cx, t, this, |s| s.session = Some(session))?;
    Ok(Local::undefined())
}

fn set_servername_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let name = cx.to_rust_string(args.get(0))?;
    change(cx, t, this, |s| s.name = name)?;
    Ok(Local::undefined())
}

fn set_verify_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (asks, needs) = (cx.to_boolean(args.get(0)), cx.to_boolean(args.get(1)));
    set_verify_mode(cx, t, this, asks, needs)?;
    Ok(Local::undefined())
}

/// `setVerifyMode(requestCert, rejectUnauthorized)`: a client checks the certificate behind the handshake.
pub(super) fn set_verify_mode<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    handle: Local<'s>,
    asks: bool,
    needs: bool,
) -> JsResult<()> {
    change(cx, t, handle, |s| {
        (s.asks_cert, s.needs_cert) = (asks, asks && needs)
    })
}

/// `receive(buffer)`: bytes that the socket below had read already.
fn receive_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let bytes = needs_buffer(cx, args.get(0), "Data")?;
    if let Some(id) = id_of(cx, t, this)? {
        rt(cx)?.lp.socks(|net| net.sock_feed(id, &bytes));
    }
    Ok(Local::undefined())
}

fn start_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    start_client(cx, t, this)?;
    Ok(Local::undefined())
}

/// `start()`: the ClientHello goes out.
pub(super) fn start_client<'s>(cx: &mut Cx<'s>, t: Rec<'s>, handle: Local<'s>) -> JsResult<()> {
    let Some(id) = id_of(cx, t, handle)? else {
        return Ok(());
    };
    rt(cx)?
        .lp
        .socks(|net| net.sock_engine(id, sock::start_client));
    Ok(())
}

/// The records that wait can go: `newSessionDone`, `writesIssuedByPrevListenerDone`.
fn go_on_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    release(cx, t, this)?;
    Ok(Local::undefined())
}

pub(super) fn release<'s>(cx: &mut Cx<'s>, t: Rec<'s>, handle: Local<'s>) -> JsResult<()> {
    if let Some(id) = id_of(cx, t, handle)? {
        rt(cx)?.lp.socks(|net| net.sock_go(id));
    }
    Ok(())
}

// ---- close ------------------------------------------------------------------------------------------------------------------------------

/// `destroySSL()`: the connection of this handle talks no more. (A socket can be here that the program destroyed before its
/// `connect()`, which is alive again: with its engine it would finish the handshake, and nobody would close it.)
fn destroy_ssl_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if let Some(id) = id_of(cx, t, this)? {
        rt(cx)?.lp.socks(|net| net.sock_end_tls(id));
    }
    Ok(Local::undefined())
}

/// `TLSWrap.prototype.close`: the socket below goes, or the handle if there is no such socket.
fn close_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let owner = owner_of(cx, t, this)?;
    if cx.to_boolean(owner) {
        write(cx, owner, "ssl", Local::null())?;
    }
    let done = closure(cx, t, on_closed, &[args.get(0)]);
    let parent = read(cx, this, "_parent")?;
    let wrap = read(cx, this, "_parentWrap")?;
    if cx.to_boolean(wrap) {
        let handle = read(cx, wrap, "_handle")?;
        if handle.is_null() {
            return cx.call(done, Local::undefined(), &[]);
        }
        if handle.is_same_bits(&parent) {
            super::listen(cx, wrap, "once", "close", done)?;
            call_m(cx, wrap, "destroy", &[])?;
            return Ok(Local::undefined());
        }
    }
    call_m(cx, parent, "close", &[done])
}

fn on_closed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = bound(cx, &args)?;
    let f = state.item(cx, 1u64);
    match f.is_callable() {
        true => cx.call(f, Local::undefined(), &[]),
        false => Ok(Local::undefined()),
    }
}

// ---- events -----------------------------------------------------------------------------------------------------------------------------

/// Runs `_finishInit()`, then releases held handshake records unless the socket was destroyed
/// during verification. Releases even if a user callback (e.g. `'secureConnect'` or `checkServerIdentity`) threw.
fn finish_secure<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    owner: Local<'s>,
    id: u32,
    always_release: bool,
) -> JsResult<()> {
    let res = super::socket::finish_init(cx, t, owner);
    let destroyed = match &res {
        Ok(()) => is_true(cx, owner, "destroyed").unwrap_or(false),
        Err(_) => false,
    };
    if !destroyed {
        rt(cx)?.lp.socks(|net| {
            let needs_go = always_release
                || net.sock_look(id, |engine, s| !engine.is_server() || s.asks_cert) == Some(true);
            if needs_go {
                net.sock_go(id);
            }
        });
    }
    res
}

/// The engine of `handle`, whose socket is `id`, has something to tell.
pub(crate) fn on_event<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    (handle, id): (Local<'s>, u32),
    event: Option<Event>,
) -> JsResult<()> {
    let (Some(event), Some(t)) = (event, loaded(cx, k)?) else {
        return Ok(());
    };
    let owner = owner_of(cx, t, handle)?;
    if !owner.is_object() {
        return Ok(());
    }
    match event {
        // (`net::sock::tls` uses it up)
        Event::Cut => Ok(()),
        Event::Hello => on_hello(cx, t, owner, handle),
        Event::Secure => {
            if is_true(cx, owner, "_newSessionPending")? {
                return write(cx, owner, "_securePending", Local::boolean(true));
            }
            finish_secure(cx, t, owner, id, false)
        }
        Event::Session(token) => {
            let is_wanted = look(cx, t, handle, |_, s| s.wants_sessions)?;
            if is_wanted != Some(true) {
                return Ok(());
            }
            let session = super::socket::wrapped_session(cx, t, owner, &token)?;
            if at(cx, t, owner, It::KVerified)?.as_bool() == Some(true) {
                emit(cx, owner, "session", &[session])?;
                return Ok(());
            }
            put_at(cx, t, owner, It::KPending, session)
        }
        Event::Store(session, data) => on_store(cx, t, (owner, handle, id), &session, &data),
        Event::Ocsp(answer) => {
            let answer = match answer {
                Some(a) => buffer(cx, t, &a)?,
                None => Local::null(),
            };
            emit(cx, owner, "OCSPResponse", &[answer])?;
            Ok(())
        }
        Event::KeyLog(line) => {
            let line = buffer(cx, t, &line)?;
            emit(cx, owner, "keylog", &[line])?;
            Ok(())
        }
        Event::Closed => Ok(()),
        Event::Failed(e) => {
            let is_missing = e.reason.contains("PEER_DID_NOT_RETURN");
            let waits = rt(cx)?.lp.socks(|net| net.sock_plain_counts(id)).2 > 0;
            let e = if waits && !is_true(cx, owner, "_secureEstablished")? {
                // (the write that waits for the handshake fails with the reason in its text, as in node)
                let made = host::errno_error(cx, net::errno("EPROTO"), "write")?;
                let line = text(cx, &format!("write EPROTO {}", e.message()))?;
                write(cx, made, "message", line)?;
                made
            } else {
                tls_error(cx, &e)?
            };
            on_error(cx, owner, e, is_missing)
        }
    }
}

/// The `onerror` of node.
fn on_error<'s>(cx: &mut Cx<'s>, owner: Local<'s>, e: Local<'s>, is_missing: bool) -> JsResult<()> {
    if is_true(cx, owner, "_hadError")? {
        return Ok(());
    }
    write(cx, owner, "_hadError", Local::boolean(true))?;
    if !is_true(cx, owner, "_secureEstablished")? {
        // (the listeners of 'tlsClientError' still see the socket)
        write(cx, owner, "_closeAfterHandlingError", Local::boolean(true))?;
        return destroy(cx, owner, e);
    }
    let options = read(cx, owner, "_tlsOptions")?;
    if is_missing && is_true(cx, options, "isServer")? && is_true(cx, owner, "_rejectUnauthorized")?
    {
        call_m(cx, owner, "destroy", &[])?;
        return Ok(());
    }
    call_m(cx, owner, "_emitTLSError", &[e])?;
    Ok(())
}

// ---- a ClientHello --------------------------------------------------------------------------------------------------------------------------

/// The server has a ClientHello: first the session that the program keeps.
fn on_hello<'s>(cx: &mut Cx<'s>, t: Rec<'s>, owner: Local<'s>, handle: Local<'s>) -> JsResult<()> {
    let known = look(cx, t, handle, |e, s| {
        let h = e.hello();
        let name = h.map(|h| h.server_name.clone()).unwrap_or_default();
        let asks = h.filter(|h| s.wants_sessions && !h.session_id.is_empty() && !h.has_ticket);
        (name, asks.map(|h| h.session_id.clone()))
    })?;
    let Some((name, session)) = known else {
        return Ok(());
    };
    if !name.is_empty() {
        let name = text(cx, &name)?;
        write(cx, owner, "servername", name)?;
    }
    let server = read(cx, owner, "server")?;
    if let Some(session) = session
        && cx.to_boolean(server)
    {
        let session = buffer(cx, t, &session)?;
        let found = closure(cx, t, on_session, &[owner, handle, Local::undefined()]);
        let heard = match emit(cx, server, "resumeSession", &[session, found]) {
            Ok(heard) => cx.to_boolean(heard),
            Err(thrown) => {
                let e = cx.catch_exception(thrown)?;
                cx.call(found, Local::undefined(), &[e])?;
                true
            }
        };
        if heard {
            return Ok(());
        }
    }
    choose(cx, t, owner, handle)
}

/// What the callbacks of a server start with: false if it must not go on. `err` is the first argument, and the
/// items of the state are the owner, the handle and the mark of [`is_first`].
fn goes_on<'s>(
    cx: &mut Cx<'s>,
    state: super::Data<'s>,
    e: Local<'s>,
) -> JsResult<Option<[Local<'s>; 2]>> {
    let (owner, handle) = (state.item(cx, 1u64), state.item(cx, 2u64));
    if !is_first(cx, state, 3)? {
        destroy_with(cx, owner, Code::MultipleCallback)?;
        return Ok(None);
    }
    if cx.to_boolean(e) {
        destroy(cx, owner, e)?;
        return Ok(None);
    }
    if read(cx, owner, "_handle")?.is_null() {
        destroy_with(cx, owner, Code::SocketClosed)?;
        return Ok(None);
    }
    Ok(Some([owner, handle]))
}

/// The callback of 'resumeSession'.
fn on_session<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (t, state) = bound(cx, &args)?;
    if let Some([owner, handle]) = goes_on(cx, state, args.get(0))? {
        let session = args.get(1);
        if let Some(bytes) = bytes_of(cx, session)?.filter(|_| !session.is_string()) {
            change(cx, t, handle, |s| s.loaded = Some(bytes))?;
        }
        choose(cx, t, owner, handle)?;
    }
    Ok(Local::undefined())
}

/// Then the context for the name of the client.
fn choose<'s>(cx: &mut Cx<'s>, t: Rec<'s>, owner: Local<'s>, handle: Local<'s>) -> JsResult<()> {
    let name = look(cx, t, handle, |e, s| {
        let name = e.hello().map(|h| h.server_name.clone());
        s.has_cert_step.then_some(name.unwrap_or_default())
    })?;
    let Some(name) = name else {
        return Ok(());
    };
    let Some(name) = name else {
        return answer(cx, t, owner, handle);
    };
    let f = read(cx, owner, "_SNICallback")?;
    if name.is_empty() || !cx.to_boolean(f) {
        return ask_ocsp(cx, t, owner, handle);
    }
    let name = text(cx, &name)?;
    let found = closure(cx, t, on_context, &[owner, handle, Local::undefined()]);
    guarded(cx, owner, |cx| cx.call(f, owner, &[name, found]))?;
    Ok(())
}

/// The callback of `SNICallback`.
fn on_context<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (t, state) = bound(cx, &args)?;
    let Some([owner, handle]) = goes_on(cx, state, args.get(0))? else {
        return Ok(Local::undefined());
    };
    let given = args.get(1);
    if cx.to_boolean(given) {
        match context::of_any(cx, t, given)? {
            Some(c) => change(cx, t, handle, |s| s.chosen = Some(c))?,
            None => {
                let thrown = cx.throw_type_error("Invalid SNI context");
                let e = cx.catch_exception(thrown)?;
                on_error(cx, owner, e, false)?;
                return Ok(Local::undefined());
            }
        }
    }
    ask_ocsp(cx, t, owner, handle)?;
    Ok(Local::undefined())
}

/// Then the OCSP answer, if the client asks for one and the program listens.
fn ask_ocsp<'s>(cx: &mut Cx<'s>, t: Rec<'s>, owner: Local<'s>, handle: Local<'s>) -> JsResult<()> {
    let server = read(cx, owner, "server")?;
    let context = look(cx, t, handle, |e, s| {
        let asks = e.hello().is_some_and(|h| h.asks_ocsp);
        asks.then(|| Rc::clone(s.chosen.as_ref().unwrap_or(&s.context)))
    })?;
    let Some(context) = context.flatten().filter(|_| cx.to_boolean(server)) else {
        return answer(cx, t, owner, handle);
    };
    if count(cx, server, "OCSPRequest")? == 0.0 {
        return answer(cx, t, owner, handle);
    }
    let found = context.leaf_and_issuer();
    let (leaf, issuer) = found.map_or((None, None), |(leaf, issuer)| (Some(leaf), issuer));
    let leaf = context::certificate(cx, t, leaf)?;
    let issuer = context::certificate(cx, t, issuer)?;
    let done = closure(cx, t, on_ocsp, &[owner, handle, Local::undefined()]);
    guarded(cx, owner, |cx| {
        emit(cx, server, "OCSPRequest", &[leaf, issuer, done])
    })?;
    Ok(())
}

/// The callback of 'OCSPRequest'.
fn on_ocsp<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (t, state) = bound(cx, &args)?;
    if let Some([owner, handle]) = goes_on(cx, state, args.get(0))? {
        if cx.to_boolean(args.get(1)) {
            let bytes = needs_buffer(cx, args.get(1), "OCSP response")?;
            change(cx, t, handle, |s| s.ocsp = Some(bytes))?;
        }
        answer(cx, t, owner, handle)?;
    }
    Ok(Local::undefined())
}

/// The protocol for the client: `Some(None)` refuses it. `Err(())`: the callback failed, and the socket is gone.
type Protocol = Result<Option<Option<Vec<u8>>>, ()>;

fn protocol_of<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    owner: Local<'s>,
    handle: Local<'s>,
) -> JsResult<Protocol> {
    let known = look(cx, t, handle, |e, s| {
        let offered = e.hello().map(|h| h.protocols.clone()).unwrap_or_default();
        (offered, s.protocols.clone().unwrap_or_default())
    })?;
    let Some((offered, own)) = known.filter(|(offered, _)| !offered.is_empty()) else {
        return Ok(Ok(None));
    };
    let f = at(cx, t, owner, It::KAlpn)?;
    if !cx.to_boolean(f) {
        if own.is_empty() {
            return Ok(Ok(None));
        }
        return Ok(Ok(Some(own.into_iter().find(|p| offered.contains(p)))));
    }
    let chosen = guarded(cx, owner, |cx| {
        let names = offered.iter().map(|p| {
            let p = p.iter().map(|b| char::from(*b & 0x7f));
            p.collect::<String>()
        });
        let names = names.collect::<Vec<String>>();
        let name = servername(cx, t, handle)?;
        let list = list_of(cx, &names)?;
        let info = object_of(cx, &[("servername", name), ("protocols", list)])?;
        let v = cx.call(f, owner, &[info.into()])?;
        if v.is_undefined() {
            return Ok(None);
        }
        let shown = cx.to_rust_string(v)?;
        let at = names.iter().position(|n| v.is_string() && *n == shown);
        match at.and_then(|i| offered.get(i)) {
            Some(p) => Ok(Some(p.clone())),
            None => {
                let words = [shown.as_str(), &names.join(", ")];
                Err(errors::throw_with(
                    cx,
                    Code::TlsAlpnCallbackInvalidResult,
                    &words,
                ))
            }
        }
    })?;
    Ok(chosen.map(Some).ok_or(()))
}

/// The handshake goes on with what the program said.
fn answer<'s>(cx: &mut Cx<'s>, t: Rec<'s>, owner: Local<'s>, handle: Local<'s>) -> JsResult<()> {
    let Ok(protocol) = protocol_of(cx, t, owner, handle)? else {
        return Ok(());
    };
    let Some(id) = id_of(cx, t, handle)? else {
        return Ok(());
    };
    rt(cx)?.lp.socks(|net| {
        net.sock_engine(id, |engine, s, sink| {
            let a = Answer {
                first: &s.context,
                context: s.chosen.as_ref().unwrap_or(&s.context),
                protocol,
                session: s.loaded.take(),
                keeps_sessions: s.wants_sessions,
                ocsp: s.ocsp.take(),
                asks_cert: s.asks_cert,
                needs_cert: s.needs_cert,
                wants_keylog: s.wants_keylog,
            };
            engine.answer(a, sink);
        })
    });
    Ok(())
}

// ---- a new session --------------------------------------------------------------------------------------------------------------------------------

/// The server made a session: 'newSession', and its records wait for the callback.
fn on_store<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    (owner, handle, id): (Local<'s>, Local<'s>, u32),
    session: &[u8],
    data: &[u8],
) -> JsResult<()> {
    let server = read(cx, owner, "server")?;
    if !cx.to_boolean(server) {
        rt(cx)?.lp.socks(|net| net.sock_go(id));
        return Ok(());
    }
    let done = closure(cx, t, on_stored, &[owner, handle, Local::undefined()]);
    write(cx, owner, "_newSessionPending", Local::boolean(true))?;
    let session = buffer(cx, t, session)?;
    let data = buffer(cx, t, data)?;
    let (heard, err) = match emit(cx, server, "newSession", &[session, data, done]) {
        Ok(heard) => (cx.to_boolean(heard), None),
        Err(thrown) => {
            let e = cx.catch_exception(thrown)?;
            match emit(cx, server, "error", &[e]) {
                Ok(_) => (false, None),
                Err(thrown) => (false, Some(cx.catch_exception(thrown)?)),
            }
        }
    };
    if !heard {
        let done_res = cx.call(done, Local::undefined(), &[]);
        if let Some(e) = err {
            return Err(cx.throw(e));
        }
        done_res?;
    } else if let Some(e) = err {
        return Err(cx.throw(e));
    }
    Ok(())
}

fn on_stored<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (t, state) = bound(cx, &args)?;
    if !is_first(cx, state, 3)? {
        return Ok(Local::undefined());
    }
    let (owner, handle) = (state.item(cx, 1u64), state.item(cx, 2u64));
    if read(cx, owner, "_handle")?.is_null() {
        destroy_with(cx, owner, Code::SocketClosed)?;
        return Ok(Local::undefined());
    }
    let id = id_of(cx, t, handle)?;
    write(cx, owner, "_newSessionPending", Local::boolean(false))?;
    let secure_pending = is_true(cx, owner, "_securePending")?;
    write(cx, owner, "_securePending", Local::boolean(false))?;
    if secure_pending {
        if let Some(id) = id {
            finish_secure(cx, t, owner, id, true)?;
        } else {
            super::socket::finish_init(cx, t, owner)?;
        }
    } else {
        release(cx, t, handle)?;
    }
    Ok(Local::undefined())
}

/// `setKeyCert` of a server.
pub(super) fn use_context<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    handle: Local<'s>,
    c: Rc<Context>,
) -> JsResult<()> {
    let is_server = look(cx, t, handle, |e, _| e.is_server())?;
    if is_server == Some(true) {
        change(cx, t, handle, |s| s.chosen = Some(c))?;
    }
    Ok(())
}

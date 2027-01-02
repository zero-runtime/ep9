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
// Ported for ep9 from Node.js lib/internal/tls/{common,secure-context}.js and src/crypto/crypto_context.cc (v24.22.1).

//! `SecureContext`, `createSecureContext`, and the class of `secureContext.context`, whose state is an
//! [`ep9_tls::Context`].
//!
//! ```text
//!  createSecureContext(options) ─► SecureContext { context } ─► configure(): one step for each option
//!                                      │ #context = id                    the steps are the methods of `.context` too
//!                                      ▼
//!  State.contexts[id] ─► Rc<ep9_tls::Context> ─► the configs of rustls, made at the first handshake
//! ```
//!
//! What a program does not get from rustls says so: versions below TLS 1.2 fail in the handshake, as do suites with a
//! static RSA key; engines and compressed certificates throw here.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use ep9_tls::pki::{self, Cert, Store};
use ep9_tls::{Context, Spec, TlsError, Versions, ciphers};
use ep9_vm::{Args, Cx, ErrorKind, HostFn, HostTable, JsResult, Local, Throw, WeakId};

use super::super::crypto::seam;
use super::super::errors::{self, Code, validate};
use super::super::net::{read, text, write};
use super::{
    It, Rec, buffer, bytes_of, each, export, given, is_a, list_of, make_class, methods, nth, rt,
    this_of, tls_error, trust, warn,
};

/// The contexts of a runtime, and what it trusts. Rust data only.
#[derive(Default)]
pub(crate) struct State {
    contexts: RefCell<Table>,
    /// The certificates of `setDefaultCACertificates`, and the store of them.
    pub(super) own_roots: RefCell<Option<(Vec<Cert>, Arc<Store>)>>,
}

/// The contexts by the ids that their objects have.
#[derive(Default)]
struct Table {
    all: HashMap<u32, (Rc<Context>, WeakId)>,
    last: u32,
    /// With so many of them the ones whose objects died go.
    most: usize,
}

const LEAST: usize = 64;

// ---- the class of `.context` ----------------------------------------------------------------------------------

fn native_table(t: &mut HostTable) {
    t.file("node:tls");
    t.function_class("SecureContext", 0, no_constructor);
    let rows: [(&'static str, HostFn); 25] = [
        ("setKey", set_key),
        ("setCert", set_cert),
        ("addCACert", add_ca),
        ("setAllowPartialTrustChain", set_partial),
        ("addCRL", add_crl),
        ("addRootCerts", add_roots),
        ("setCipherSuites", set_suites),
        ("setCiphers", set_ciphers),
        ("setSigalgs", set_sigalgs),
        ("setECDHCurve", set_curve),
        ("setDHParam", set_dh),
        ("setMaxProto", set_version::<true>),
        ("setMinProto", set_version::<false>),
        ("getMaxProto", get_version::<true>),
        ("getMinProto", get_version::<false>),
        ("setOptions", set_options),
        ("setSessionIdContext", set_session_context),
        ("setSessionTimeout", set_timeout),
        ("close", close),
        ("loadPKCS12", load_pfx),
        ("setTicketKeys", set_ticket_keys),
        ("enableTicketKeyCallback", nothing),
        ("getTicketKeys", get_ticket_keys),
        ("getCertificate", get_certificate::<false>),
        ("getIssuer", get_certificate::<true>),
    ];
    for (name, f) in rows {
        t.method(name, 0, f);
    }
    t.getter("_external", external);
}

fn class_table(t: &mut HostTable) {
    t.file("node:internal/tls/common");
    t.function_class("SecureContext", 4, construct);
}

pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, t: Rec<'s>) -> JsResult<()> {
    let class = make_class(cx, t, native_table, None, It::Native)?;
    let proto = read(cx, class, "prototype")?;
    if let Some(proto) = proto.as_object() {
        let fields = [(t.key(cx, It::PContext)?, Local::int32(0))];
        let like = cx.new_template(proto, &fields);
        t.put(cx, It::NativeModel, like)?;
    }
    make_class(cx, t, class_table, None, It::SecureContext)?;
    Ok(())
}

fn no_constructor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(errors::throw_with(cx, Code::IllegalConstructor, &[]))
}

/// The object for `context`.
fn adopt<'s>(cx: &mut Cx<'s>, t: Rec<'s>, context: Rc<Context>) -> JsResult<Local<'s>> {
    let rt = rt(cx)?;
    let id = {
        let mut table = rt.tls.contexts.borrow_mut();
        table.last += 1;
        table.last
    };
    let like = t.object(cx, It::NativeModel)?;
    let Some(made) = cx.new_object_from(like, &[Local::int32(id as i32)]) else {
        return Err(cx.throw_type_error("ep9_rt: the model of a context is missing"));
    };
    let weak = cx.new_weak(made, 0);
    let mut table = rt.tls.contexts.borrow_mut();
    table.all.insert(id, (context, weak));
    if table.all.len() > table.most.max(LEAST) {
        table.all.retain(|_, (_, weak)| {
            let lives = cx.weak_value(*weak).is_some();
            if !lives {
                cx.drop_weak(*weak);
            }
            lives
        });
        table.most = table.all.len() * 2;
    }
    Ok(made.into())
}

/// The context behind the object `native`: `None` for another object, and for one that is closed.
pub(super) fn native<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    native: Local<'s>,
) -> JsResult<Option<Rc<Context>>> {
    let key = t.key(cx, It::PContext)?;
    let Some(id) = cx.private_get(native, key).and_then(|v| v.as_int32()) else {
        return Ok(None);
    };
    let rt = rt(cx)?;
    let table = rt.tls.contexts.borrow();
    Ok(table.all.get(&(id as u32)).map(|(c, _)| Rc::clone(c)))
}

fn of_this<'s>(cx: &mut Cx<'s>, t: Rec<'s>, this: Local<'s>) -> JsResult<Rc<Context>> {
    match native(cx, t, this)? {
        Some(c) => Ok(c),
        None => Err(cx.throw_type_error("Illegal invocation")),
    }
}

/// The context of a `SecureContext`, or of an object that a program took from `.context`.
pub(super) fn of_any<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    v: Local<'s>,
) -> JsResult<Option<Rc<Context>>> {
    if !v.is_object() {
        return Ok(None);
    }
    let inner = read(cx, v, "context")?;
    native(cx, t, if cx.to_boolean(inner) { inner } else { v })
}

// ---- the steps ----------------------------------------------------------------------------------------------

fn failed(cx: &mut Cx<'_>, e: &TlsError) -> Throw {
    match tls_error(cx, e) {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

/// `ERR_CRYPTO_OPERATION_FAILED`.
fn operation(cx: &mut Cx<'_>, line: &str) -> Throw {
    errors::throw_with(cx, Code::CryptoOperationFailed, &[line])
}

/// The bytes of an argument that the caller has looked at.
fn bytes<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<u8>> {
    Ok(bytes_of(cx, v)?.unwrap_or_default())
}

fn string<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    match v.is_string() {
        true => cx.to_rust_string(v),
        false => Ok(String::new()),
    }
}

fn give_key<'s>(
    cx: &mut Cx<'s>,
    c: &Context,
    key: Local<'s>,
    passphrase: Local<'s>,
) -> JsResult<()> {
    let key = pki::Wiped::from(bytes(cx, key)?);
    let passphrase = match passphrase.is_string() {
        true => bytes_of(cx, passphrase)?,
        false => None,
    };
    // (without one: the empty one, as in node)
    let passphrase = pki::Wiped::from(passphrase.unwrap_or_default());
    let done = pki::private_key_pkcs8(&key, Some(&passphrase))
        .and_then(|key| c.change(|s| s.add_key(key)));
    done.map_err(|e| seam::ossl_error(cx, &e))
}

fn give_cert<'s>(cx: &mut Cx<'s>, c: &Context, cert: Local<'s>) -> JsResult<()> {
    let cert = bytes(cx, cert)?;
    c.change(|s| s.add_cert(&cert))
        .map_err(|e| seam::ossl_error(cx, &e))
}

fn give_ca<'s>(cx: &mut Cx<'s>, c: &Context, ca: Local<'s>) -> JsResult<()> {
    let ca = bytes(cx, ca)?;
    // (as in node: a text with no certificate adds none)
    if let Ok(certs) = pki::certs_from_pem(&ca) {
        c.change(|s| s.add_cas(certs));
    }
    Ok(())
}

fn give_crl<'s>(cx: &mut Cx<'s>, c: &Context, crl: Local<'s>) -> JsResult<()> {
    let crl = bytes(cx, crl)?;
    match pki::crls_from_pem(&crl) {
        Ok(crls) => {
            c.change(|s| s.add_crls(crls));
            Ok(())
        }
        Err(_) => Err(operation(cx, "Failed to parse CRL")),
    }
}

fn give_suites(cx: &mut Cx<'_>, c: &Context, list: &str) -> JsResult<()> {
    match ciphers::parse_13(list) {
        Ok(all) => {
            c.change(|s| s.suites_13 = all);
            Ok(())
        }
        Err(e) => Err(failed(cx, &e)),
    }
}

fn give_ciphers(cx: &mut Cx<'_>, c: &Context, list: &str) -> JsResult<()> {
    let all = match ciphers::parse(list) {
        Ok(all) => all,
        // (no suites of TLS 1.2: that is what the program wants)
        Err(_) if list.is_empty() => Vec::new(),
        Err(e) => return Err(failed(cx, &e)),
    };
    c.change(|s| {
        s.suites_12 = all;
        s.level = ciphers::level(list).unwrap_or(s.level);
    });
    Ok(())
}

fn give_sigalgs(cx: &mut Cx<'_>, c: &Context, list: &str) -> JsResult<()> {
    match c.change(|s| s.set_schemes(list)) {
        true => Ok(()),
        false => Err(failed(cx, &TlsError::of("INVALID_SIGNATURE_ALGORITHM"))),
    }
}

fn give_curve(cx: &mut Cx<'_>, c: &Context, list: &str) -> JsResult<()> {
    match list == "auto" || c.change(|s| s.set_groups(list)) {
        true => Ok(()),
        false => Err(operation(cx, "Failed to set ECDH curve")),
    }
}

/// The text of a warning, if there is one. The parameters count for the check only: no suite of ours uses them.
fn give_dh<'s>(cx: &mut Cx<'s>, dh: Local<'s>) -> JsResult<Option<&'static str>> {
    let dh = bytes(cx, dh)?;
    match pki::dh_bits(&dh) {
        Some(..1024) => Err(errors::coded_error(
            cx,
            ErrorKind::TypeError,
            "DH parameter is less than 1024 bits",
            "ERR_INVALID_ARG_VALUE",
        )),
        Some(..2048) => Ok(Some("DH parameter is less than 2048 bits")),
        _ => Ok(None),
    }
}

const NO_TICKET: i64 = 0x4000;
const SERVER_PREFERENCE: i64 = 0x0040_0000;
const NO_TLS_1_2: i64 = 0x0800_0000;
const NO_TLS_1_3: i64 = 0x2000_0000;
const TLS_1_1: u16 = 0x0302;
const TLS_1_2: u16 = 0x0303;
const TLS_1_3: u16 = 0x0304;

fn give_options(s: &mut Spec, options: i64) {
    let has = |flag: i64| options & flag != 0;
    s.has_tickets &= !has(NO_TICKET);
    s.own_order |= has(SERVER_PREFERENCE);
    if has(NO_TLS_1_3) && (s.versions.max == 0 || s.versions.max > TLS_1_2) {
        s.versions.max = TLS_1_2;
    }
    if has(NO_TLS_1_2) {
        if s.versions.max == TLS_1_2 {
            s.versions.max = TLS_1_1;
        } else {
            s.versions.min = s.versions.min.max(TLS_1_3);
        }
    }
}

fn give_session_context<'s>(cx: &mut Cx<'s>, c: &Context, v: Local<'s>) -> JsResult<()> {
    let id = bytes(cx, v)?;
    if id.len() > 32 {
        let e = TlsError::of("SSL_SESSION_ID_CONTEXT_TOO_LONG");
        return Err(cx.throw_type_error(&format!("{}\n", e.message())));
    }
    c.change(|s| s.session_context = id);
    Ok(())
}

fn give_pfx<'s>(
    cx: &mut Cx<'s>,
    c: &Context,
    pfx: Local<'s>,
    passphrase: Option<Local<'s>>,
) -> JsResult<()> {
    let Some(pfx) = bytes_of(cx, pfx)? else {
        return Err(operation(cx, "Unable to load PFX certificate"));
    };
    let pfx = pki::Wiped::from(pfx);
    let passphrase = match passphrase {
        Some(p) => bytes_of(cx, p)?.map(pki::Wiped::from),
        None => None,
    };
    let p12 = pki::pkcs12(&pfx, passphrase.as_deref()).map_err(|e| {
        // (`ThrowPFXError`: the reason alone, and no code)
        let why = if e.reason.is_empty() {
            "Unknown error"
        } else {
            &e.reason
        };
        cx.throw_error(ErrorKind::Error, why)
    })?;
    let Some(key) = p12.key else {
        return Err(operation(cx, "Unable to load private key from PFX data"));
    };
    let Some(cert) = p12.cert else {
        return Err(operation(cx, "Unable to load certificate from PFX data"));
    };
    let done = c.change(|s| {
        let certs = std::iter::once(cert).chain(p12.chain.iter().cloned());
        s.add_certs(certs.collect::<Vec<Cert>>())?;
        s.add_key(key)?;
        s.add_cas(p12.chain);
        Ok(())
    });
    done.map_err(|e| seam::ossl_error(cx, &e))
}

fn give_ticket_keys<'s>(cx: &mut Cx<'s>, c: &Context, v: Local<'s>) -> JsResult<bool> {
    let keys = pki::Wiped::from(bytes(cx, v)?);
    if keys.len() == 48 {
        c.change(|s| s.ticket_keys = keys);
        return Ok(true);
    }
    Ok(false)
}

// ---- the methods of `.context` ----------------------------------------------------------------------------------

macro_rules! steps {
    ($($name:ident = $steps:ident |$cx:ident, $c:ident, $a:ident| $body:expr;)*) => {
        methods! { $($name => $steps;)* }
        $(fn $steps<'s>(
            $cx: &mut Cx<'s>,
            t: Rec<'s>,
            this: Local<'s>,
            $a: Args<'s>,
        ) -> JsResult<Local<'s>> {
            let $c = of_this($cx, t, this)?;
            $body;
            Ok(Local::undefined())
        })*
    };
}

steps! {
    set_key = set_key_steps |cx, c, a| give_key(cx, &c, a.get(0), a.get(1))?;
    set_cert = set_cert_steps |cx, c, a| give_cert(cx, &c, a.get(0))?;
    add_ca = add_ca_steps |cx, c, a| give_ca(cx, &c, a.get(0))?;
    set_partial = set_partial_steps |cx, c, _a| c.change(|s| s.has_partial = true);
    add_crl = add_crl_steps |cx, c, a| give_crl(cx, &c, a.get(0))?;
    add_roots = add_roots_steps |cx, c, _a| c.change(|s| s.wants_roots = true);
    set_suites = set_suites_steps |cx, c, a| {
        let list = string(cx, a.get(0))?;
        give_suites(cx, &c, &list)?
    };
    set_ciphers = set_ciphers_steps |cx, c, a| {
        let list = string(cx, a.get(0))?;
        give_ciphers(cx, &c, &list)?
    };
    set_sigalgs = set_sigalgs_steps |cx, c, a| {
        let list = string(cx, a.get(0))?;
        give_sigalgs(cx, &c, &list)?
    };
    set_curve = set_curve_steps |cx, c, a| {
        let list = string(cx, a.get(0))?;
        give_curve(cx, &c, &list)?
    };
    set_options = set_options_steps |cx, c, a| {
        let options = cx.to_number(a.get(0))? as i64;
        c.change(|s| give_options(s, options))
    };
    set_session_context = set_session_context_steps |cx, c, a| give_session_context(cx, &c, a.get(0))?;
    set_timeout = set_timeout_steps |cx, c, a| {
        let n = cx.to_uint32(a.get(0))?;
        c.change(|s| s.session_timeout = n)
    };
    load_pfx = load_pfx_steps |cx, c, a| {
        let passphrase = (a.len() > 1).then(|| a.get(1));
        give_pfx(cx, &c, a.get(0), passphrase)?
    };
    nothing = nothing_steps |cx, c, _a| drop(c);
}

methods! {
    set_dh => set_dh_steps;
    close => close_steps;
    set_ticket_keys => set_ticket_keys_steps;
    get_ticket_keys => get_ticket_keys_steps;
    external => external_steps;
    get_ciphers => get_ciphers_steps;
    get_compression => get_compression_steps;
    create => create_steps;
}

fn set_dh_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    match give_dh(cx, args.get(0))? {
        Some(warning) => text(cx, warning),
        None => Ok(Local::undefined()),
    }
}

/// `context.close()`: a context of one connection goes with it.
fn close_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let key = t.key(cx, It::PContext)?;
    let id = cx.private_get(this, key).and_then(|v| v.as_int32());
    if let Some(id) = id {
        let rt = rt(cx)?;
        let gone = rt.tls.contexts.borrow_mut().all.remove(&(id as u32));
        if let Some((_, weak)) = gone {
            cx.drop_weak(weak);
        }
    }
    Ok(Local::undefined())
}

/// `_external`: a pointer for native addons in node. Nothing of ours could use one.
fn external_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    of_this(cx, t, this)?;
    Ok(Local::undefined())
}

fn set_ticket_keys_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let c = of_this(cx, t, this)?;
    let ok = give_ticket_keys(cx, &c, args.get(0))?;
    Ok(Local::boolean(ok))
}

fn get_ticket_keys_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let keys = of_this(cx, t, this)?.look(|s| s.ticket_keys.clone());
    buffer(cx, t, &keys)
}

fn set_version<'s, const MAX: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Rec::of(cx, &args)?;
    let c = of_this(cx, t, this)?;
    let v = cx.to_uint32(args.get(0))? as u16;
    c.change(|s| match MAX {
        true => s.versions.max = v,
        false => s.versions.min = v,
    });
    Ok(Local::undefined())
}

fn get_version<'s, const MAX: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Rec::of(cx, &args)?;
    let v = of_this(cx, t, this)?.look(|s| s.versions);
    Ok(Local::int32(i32::from(if MAX { v.max } else { v.min })))
}

/// `getCertificate()` and `getIssuer()`: the DER of our certificate, and of the one that signed it.
fn get_certificate<'s, const ISSUER: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Rec::of(cx, &args)?;
    let found = of_this(cx, t, this)?.leaf_and_issuer();
    certificate(
        cx,
        t,
        found.and_then(|(leaf, issuer)| if ISSUER { issuer } else { Some(leaf) }),
    )
}

/// The DER of a certificate as a Buffer, or null.
pub(super) fn certificate<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    cert: Option<Cert>,
) -> JsResult<Local<'s>> {
    match cert {
        Some(c) => buffer(cx, t, c.der()),
        None => Ok(Local::null()),
    }
}

// ---- getCiphers ---------------------------------------------------------------------------------------------------

/// A copy of the list `made`.
fn copy<'s>(cx: &mut Cx<'s>, made: Local<'s>) -> JsResult<Local<'s>> {
    let mut all: Vec<String> = Vec::new();
    for i in 0..cx.array_length(made).unwrap_or(0) {
        let one = nth(cx, made, i)?;
        all.push(cx.to_rust_string(one)?);
    }
    list_of(cx, all)
}

fn get_ciphers_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if !t.item(cx, It::Ciphers).is_object() {
        let names = ciphers::SUITES.iter().map(|s| s.name.to_ascii_lowercase());
        let mut names = names.collect::<Vec<String>>();
        names.sort_unstable();
        let made = list_of(cx, names)?;
        t.put(cx, It::Ciphers, made)?;
    }
    let made = t.item(cx, It::Ciphers);
    copy(cx, made)
}

/// `getCertificateCompressionAlgorithms()`: none.
fn get_compression_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.new_array().into())
}

// ---- new SecureContext ----------------------------------------------------------------------------------------------

/// `%j` of a text of an error.
fn shown<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    let s = cx.to_rust_string(v)?;
    Ok(if v.is_string() { format!("{s:?}") } else { s })
}

/// `toV(which, v, def)`.
fn version_of<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    which: &str,
    mut v: Local<'s>,
    default: &str,
) -> JsResult<u16> {
    if v.is_undefined_or_null() {
        v = export(cx, t, default)?;
    }
    if v.is_string() {
        match cx.to_rust_string(v)?.as_str() {
            "TLSv1" => return Ok(0x0301),
            "TLSv1.1" => return Ok(TLS_1_1),
            "TLSv1.2" => return Ok(TLS_1_2),
            "TLSv1.3" => return Ok(TLS_1_3),
            _ => {}
        }
    }
    let v = shown(cx, v)?;
    Err(errors::throw_with(
        cx,
        Code::TlsInvalidProtocolVersion,
        &[&v, which],
    ))
}

/// The versions of `secureProtocol`.
fn versions_of(cx: &mut Cx<'_>, method: &str, mut v: Versions) -> JsResult<Versions> {
    let base = method
        .strip_suffix("_method")
        .map(|m| m.trim_end_matches("_server").trim_end_matches("_client"));
    let only = |n: u16| Versions { min: n, max: n };
    let why = match base {
        Some("SSLv2") => "SSLv2 methods disabled".to_owned(),
        Some("SSLv3") => "SSLv3 methods disabled".to_owned(),
        Some("SSLv23") => {
            v.max = TLS_1_2;
            return Ok(v);
        }
        Some("TLS") => {
            return Ok(Versions {
                min: 0,
                max: TLS_1_3,
            });
        }
        Some("TLSv1") => return Ok(only(0x0301)),
        Some("TLSv1_1") => return Ok(only(TLS_1_1)),
        Some("TLSv1_2") => return Ok(only(TLS_1_2)),
        _ => format!("Unknown method: {method}"),
    };
    Err(errors::throw_with(
        cx,
        Code::TlsInvalidProtocolMethod,
        &[&why],
    ))
}

/// The steps of `new SecureContext(secureProtocol, secureOptions, minVersion, maxVersion)` on `this`.
fn init<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    [protocol, options, min, max]: [Local<'s>; 4],
) -> JsResult<Rc<Context>> {
    if cx.to_boolean(protocol) {
        for v in [min, max] {
            if !v.is_undefined_or_null() {
                let words = [shown(cx, v)?, shown(cx, protocol)?];
                let [v, protocol] = &words;
                let code = Code::TlsProtocolVersionConflict;
                return Err(errors::throw_with(cx, code, &[v, protocol]));
            }
        }
    }
    let mut versions = Versions {
        min: version_of(cx, t, "minimum", min, "DEFAULT_MIN_VERSION")?,
        max: version_of(cx, t, "maximum", max, "DEFAULT_MAX_VERSION")?,
    };
    if protocol.is_string() {
        let method = cx.to_rust_string(protocol)?;
        versions = versions_of(cx, &method, versions)?;
    }
    let mut spec = Spec::default();
    spec.versions = versions;
    if cx.to_boolean(options) {
        let limits = (-9_007_199_254_740_991.0, 9_007_199_254_740_991.0);
        let n = validate::integer(cx, options, "secureOptions".into(), limits)?;
        give_options(&mut spec, n as i64);
    }
    let context = Context::new(spec);
    let native = adopt(cx, t, Rc::clone(&context))?;
    write(cx, this, "context", native)?;
    Ok(context)
}

fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Rec::of(cx, &args)?;
    let all: [Local<'s>; 4] = std::array::from_fn(|i| args.get(i));
    let this = this_of(cx, this, nt)?;
    if nt.is_undefined() && !is_a(cx, t, this, It::SecureContext)? {
        let class = t.item(cx, It::SecureContext);
        return Ok(cx.construct(class, &all, class)?.into());
    }
    init(cx, t, this, all)?;
    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        this
    })
}

// ---- createSecureContext ----------------------------------------------------------------------------------------------

fn create_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let mut options = args.get(0);
    if !cx.to_boolean(options) {
        options = cx.new_object_with_proto(Local::null()).into();
    }
    let own_order = read(cx, options, "honorCipherOrder")?;
    let mut all = [Local::undefined(); 4];
    for (to, name) in all.iter_mut().zip([
        "secureProtocol",
        "secureOptions",
        "minVersion",
        "maxVersion",
    ]) {
        *to = read(cx, options, name)?;
    }
    let is_single = read(cx, options, "singleUse")?;
    if cx.to_boolean(own_order)
        && let [_, flags, ..] = &mut all
    {
        *flags = Local::int32(cx.to_int32(*flags)? | SERVER_PREFERENCE as i32);
    }
    let class = t.object(cx, It::SecureContext)?;
    let proto = read(cx, class.into(), "prototype")?;
    let made: Local<'s> = match proto.as_object() {
        Some(proto) => cx.new_object_with_proto(proto).into(),
        None => cx.new_object().into(),
    };
    let context = init(cx, t, made, all)?;
    configure(cx, t, &context, options)?;
    if cx.to_boolean(is_single) {
        write(cx, made, "singleUse", Local::boolean(true))?;
    }
    Ok(made)
}

/// `validateKeyOrCertOption(name, v)`.
fn check<'s>(cx: &mut Cx<'s>, name: &str, v: Local<'s>) -> JsResult<()> {
    if v.is_string() || super::super::process::is_view(cx, v) {
        return Ok(());
    }
    let expected = ["string", "Buffer", "TypedArray", "DataView"].map(Into::into);
    Err(errors::invalid_arg_type(cx, &name.into(), &expected, v))
}

fn bad_value<'s>(cx: &mut Cx<'s>, name: &str, v: Local<'s>, why: &str) -> Throw {
    errors::invalid_arg_value(cx, &name.into(), v, &why.into())
}

const INVALID: &str = "is invalid";

/// `processCiphers(ciphers, name)`: the suites of TLS 1.3 stand behind `setCipherSuites`, the others behind
/// `setCiphers`.
fn set_all_ciphers<'s>(cx: &mut Cx<'s>, c: &Context, list: Local<'s>) -> JsResult<()> {
    let all = cx.to_rust_string(list)?;
    let is_13 = |name: &&str| name.starts_with("TLS_") || name.starts_with("!TLS_");
    let names = || all.split(':').filter(|n| !n.is_empty());
    let new = names().filter(is_13).collect::<Vec<&str>>().join(":");
    let old = names()
        .filter(|n| !is_13(n))
        .collect::<Vec<&str>>()
        .join(":");
    if new.is_empty() && old.is_empty() {
        let list = list_of(cx, all.split(':'))?;
        return Err(bad_value(cx, "options.ciphers", list, INVALID));
    }
    if !new.is_empty() {
        give_suites(cx, c, &new)?;
    }
    give_ciphers(cx, c, &old)?;
    c.change(|s| {
        let v = &mut s.versions;
        if old.is_empty() && v.min < TLS_1_3 && (v.max == 0 || v.max > TLS_1_2) {
            v.min = TLS_1_3;
        }
    });
    Ok(())
}

/// `configSecureContext(context, options)`.
fn configure<'s>(cx: &mut Cx<'s>, t: Rec<'s>, c: &Context, options: Local<'s>) -> JsResult<()> {
    validate::object(cx, options, "options".into(), 0)?;
    let option = |cx: &mut Cx<'s>, name: &str| read(cx, options, name);
    let there = |v: Local<'s>| (!v.is_undefined_or_null()).then_some(v);

    let mut list = option(cx, "ciphers")?;
    if there(list).is_some() {
        validate::string(cx, list, "options.ciphers".into())?;
    }
    if !cx.to_boolean(list) {
        list = export(cx, t, "DEFAULT_CIPHERS")?;
        validate::string(cx, list, "options.ciphers".into())?;
    }
    set_all_ciphers(cx, c, list)?;

    let passphrase = option(cx, "passphrase")?;
    let ca = option(cx, "ca")?;
    if cx.to_boolean(ca) {
        each(cx, ca, |cx, ca| {
            check(cx, "options.ca", ca)?;
            give_ca(cx, c, ca)
        })?;
    } else {
        c.change(|s| s.wants_roots = true);
    }
    let partial = option(cx, "allowPartialTrustChain")?;
    if cx.to_boolean(partial) {
        c.change(|s| s.has_partial = true);
    }
    let cert = option(cx, "cert")?;
    if cx.to_boolean(cert) {
        each(cx, cert, |cx, cert| {
            check(cx, "options.cert", cert)?;
            give_cert(cx, c, cert)
        })?;
    }
    let key = option(cx, "key")?;
    if cx.to_boolean(key) {
        let is_list = cx.is_array_or_throw(key)?;
        each(cx, key, |cx, one| {
            let (mut pem, mut pass) = (one, passphrase);
            if is_list && one.is_object() {
                let inner = read(cx, one, "pem")?;
                if !inner.is_undefined() {
                    pem = inner;
                }
                let inner = read(cx, one, "passphrase")?;
                if !inner.is_undefined() {
                    pass = inner;
                }
            }
            check(cx, "options.key", pem)?;
            if there(pass).is_some() {
                validate::string(cx, pass, "options.passphrase".into())?;
            }
            give_key(cx, c, pem, pass)
        })?;
    }
    let compression = option(cx, "certificateCompression")?;
    if let Some(list) = there(compression) {
        check_compression(cx, c, list)?;
    }
    let schemes = option(cx, "sigalgs")?;
    if let Some(list) = there(schemes) {
        validate::string(cx, list, "options.sigalgs".into())?;
        let names = cx.to_rust_string(list)?;
        if names.is_empty() {
            return Err(bad_value(cx, "options.sigalgs", list, INVALID));
        }
        give_sigalgs(cx, c, &names)?;
    }
    let id = option(cx, "privateKeyIdentifier")?;
    let engine = option(cx, "privateKeyEngine")?;
    if there(id).is_some() {
        return Err(engine_key(cx, id, engine, given(cx, key).is_some()));
    }

    let mut curve = option(cx, "ecdhCurve")?;
    if curve.is_undefined() {
        curve = export(cx, t, "DEFAULT_ECDH_CURVE")?;
        if !cx.to_boolean(curve) {
            curve = cx.key("auto").value();
        }
    }
    validate::string(cx, curve, "options.ecdhCurve".into())?;
    let curve = cx.to_rust_string(curve)?;
    give_curve(cx, c, &curve)?;

    let dh = option(cx, "dhparam")?;
    if let Some(dh) = there(dh) {
        check(cx, "options.dhparam", dh)?;
        if let Some(warning) = give_dh(cx, dh)? {
            warn(cx, t, warning, &["SecurityWarning"])?;
        }
    }
    let crl = option(cx, "crl")?;
    if let Some(crl) = there(crl) {
        each(cx, crl, |cx, crl| {
            check(cx, "options.crl", crl)?;
            give_crl(cx, c, crl)
        })?;
    }
    let id = option(cx, "sessionIdContext")?;
    if let Some(id) = there(id) {
        validate::string(cx, id, "options.sessionIdContext".into())?;
        give_session_context(cx, c, id)?;
    }
    let pfx = option(cx, "pfx")?;
    if let Some(pfx) = there(pfx) {
        let is_list = cx.is_array_or_throw(pfx)?;
        each(cx, pfx, |cx, one| {
            let (mut raw, mut pass) = (one, passphrase);
            if is_list && one.is_object() {
                let inner = read(cx, one, "buf")?;
                raw = given(cx, inner).unwrap_or(raw);
                let inner = read(cx, one, "passphrase")?;
                pass = given(cx, inner).unwrap_or(pass);
            }
            let pass = there(pass).filter(|p| is_list || cx.to_boolean(*p));
            give_pfx(cx, c, raw, pass)
        })?;
    }
    let engine = option(cx, "clientCertEngine")?;
    if engine.is_string() {
        return Err(errors::throw_with(cx, Code::CryptoCustomEngine, &[]));
    }
    if there(engine).is_some() {
        return Err(not_a_name(cx, "options.clientCertEngine", engine));
    }
    let keys = option(cx, "ticketKeys")?;
    if let Some(keys) = there(keys) {
        validate::buffer(cx, keys, "options.ticketKeys".into())?;
        let raw = pki::Wiped::from(bytes(cx, keys)?);
        let n = raw.len();
        if n != 48 {
            let n = Local::number(n as f64);
            return Err(bad_value(
                cx,
                "options.ticketKeys",
                n,
                "must be exactly 48 bytes",
            ));
        }
        c.change(|s| s.ticket_keys = raw);
    }
    let timeout = option(cx, "sessionTimeout")?;
    if let Some(timeout) = there(timeout) {
        let limits = (0.0, f64::from(i32::MAX));
        let n = validate::integer(cx, timeout, "options.sessionTimeout".into(), limits)?;
        c.change(|s| s.session_timeout = n as u32);
    }
    Ok(())
}

fn not_a_name<'s>(cx: &mut Cx<'s>, name: &str, v: Local<'s>) -> Throw {
    let expected = ["string", "null", "undefined"].map(Into::into);
    errors::invalid_arg_type(cx, &name.into(), &expected, v)
}

/// The error for a key that lies in an engine of OpenSSL: there are none.
fn engine_key<'s>(cx: &mut Cx<'s>, id: Local<'s>, engine: Local<'s>, has_key: bool) -> Throw {
    if engine.is_undefined_or_null() {
        return bad_value(cx, "options.privateKeyEngine", engine, INVALID);
    }
    if has_key {
        return bad_value(cx, "options.privateKeyIdentifier", id, INVALID);
    }
    if !id.is_string() {
        return not_a_name(cx, "options.privateKeyIdentifier", id);
    }
    if !engine.is_string() {
        return not_a_name(cx, "options.privateKeyEngine", engine);
    }
    errors::throw_with(cx, Code::CryptoCustomEngine, &[])
}

/// `certificateCompression`: the checks of node, and then the error of a build without it.
fn check_compression<'s>(cx: &mut Cx<'s>, c: &Context, list: Local<'s>) -> JsResult<()> {
    let name = "options.certificateCompression";
    validate::array(cx, list, name.into())?;
    let n = cx.array_length(list).unwrap_or(0);
    if n == 0 {
        return Ok(());
    }
    if n > 3 {
        return Err(bad_value(
            cx,
            name,
            list,
            "can specify at most 3 algorithms",
        ));
    }
    for i in 0..n {
        let one = nth(cx, list, i)?;
        let is_known = one.is_string()
            && matches!(cx.to_rust_string(one)?.as_str(), "zlib" | "brotli" | "zstd");
        if !is_known {
            let name = format!("{name}[{i}]");
            return Err(bad_value(
                cx,
                &name,
                one,
                "must be 'zlib', 'brotli', or 'zstd'",
            ));
        }
    }
    let max = c.look(|s| s.versions.max);
    let (line, code, kind) = if max != 0 && max < TLS_1_3 {
        (
            "certificateCompression requires a TLS protocol range that includes TLSv1.3",
            "ERR_INVALID_ARG_VALUE",
            ErrorKind::TypeError,
        )
    } else {
        (
            "Certificate compression is not supported by this OpenSSL build",
            "ERR_CRYPTO_UNSUPPORTED_OPERATION",
            ErrorKind::Error,
        )
    };
    Err(errors::coded_error(cx, kind, line, code))
}

/// The store that the certificates of the peer are checked with.
pub(super) fn store_of(cx: &mut Cx<'_>, c: &Context) -> JsResult<Arc<Store>> {
    let rt = rt(cx)?;
    Ok(c.trust(|| trust::default_store(&rt)))
}

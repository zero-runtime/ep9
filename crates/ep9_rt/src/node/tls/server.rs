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

//! `tls.Server`: a `net.Server` that puts a `TLSSocket` above each connection.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, HostKey, HostTable, JsResult, Local, PropAttrs};

use super::super::errors::{self, Code, validate};
use super::super::net::{self, call_m, emit, is_true, read, text, write};
use super::{
    It, Rec, at, buffer, bytes_of, connect, count, define, export, function, identity, is_a,
    length, listen, make_class as class_of, methods, net_of, nth, put_at, socket, this_of, wrap,
};

methods! {
    create_server => create_server_steps;
    set_context => set_context_steps;
    get_server_data => get_server_data_steps;
    set_server_data => set_server_data_steps;
    get_ticket_keys => get_ticket_keys_steps;
    set_ticket_keys => set_ticket_keys_steps;
    add_context => add_context_steps;
    on_rejection => on_rejection_steps;
    // listeners
    on_connection => on_connection_steps;
    on_secure => on_secure_steps;
    on_error => on_error_steps;
    on_close => on_close_steps;
    on_keylog => on_keylog_steps;
    sni_callback => sni_callback_steps;
}

fn table(t: &mut HostTable) {
    t.file("node:internal/tls/wrap");
    t.function_class("Server", 2, construct);
    let rows: [(&'static str, u32, HostFn); 6] = [
        ("setSecureContext", 1, set_context),
        ("_getServerData", 0, get_server_data),
        ("_setServerData", 1, set_server_data),
        ("getTicketKeys", 0, get_ticket_keys),
        ("setTicketKeys", 1, set_ticket_keys),
        ("addContext", 2, add_context),
    ];
    for (name, length, f) in rows {
        t.method(name, length, f).attrs(PropAttrs::ALL);
    }
    t.method(HostKey::For("nodejs.rejection"), 3, on_rejection)
        .attrs(PropAttrs::ALL);
}

pub(super) fn make_class<'s>(cx: &mut Cx<'s>, t: Rec<'s>) -> JsResult<()> {
    class_of(cx, t, table, Some("Server"), It::Server)?;
    // (a socket compares with it: [`socket`])
    function(cx, t, It::SniCallback, ("SNICallback", 2), sni_callback)?;
    Ok(())
}

/// `tls.createSecureContext(options)`, as a program may have replaced it.
pub(super) fn made_context<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let make = export(cx, t, "createSecureContext")?;
    cx.call(make, Local::undefined(), &[options])
}

/// A `SecureContext`, or one that is made of these options.
pub(super) fn secure_context<'s>(cx: &mut Cx<'s>, t: Rec<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    match is_a(cx, t, v, It::SecureContext)? {
        true => Ok(v),
        false => made_context(cx, t, v),
    }
}

// ---- new Server -------------------------------------------------------------------------------------------------------

fn create_server_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let class = t.item(cx, It::Server);
    let made = cx.construct(class, &[args.get(0), args.get(1)], class)?;
    Ok(made.into())
}

fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = Rec::of(cx, &args)?;
    let this = this_of(cx, this, nt)?;
    if !is_a(cx, t, this, It::Server)? {
        return create_server_steps(cx, t, this, args);
    }
    init(cx, t, this, args.get(0), args.get(1))?;
    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        this
    })
}

fn init<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    mut options: Local<'s>,
    mut listener: Local<'s>,
) -> JsResult<()> {
    if options.is_callable() {
        listener = options;
        options = Local::undefined();
    }
    if options.is_undefined_or_null() {
        options = cx.new_object_with_proto(Local::null()).into();
    } else if !options.is_object() {
        let expected = ["Object".into()];
        return Err(errors::invalid_arg_type(
            cx,
            &"options".into(),
            &expected,
            options,
        ));
    }
    let contexts = cx.new_array();
    write(cx, this, "_contexts", contexts)?;
    let asks = read(cx, options, "requestCert")?.as_bool() == Some(true);
    write(cx, this, "requestCert", Local::boolean(asks))?;
    let rejects = read(cx, options, "rejectUnauthorized")?.as_bool() != Some(false);
    write(cx, this, "rejectUnauthorized", Local::boolean(rejects))?;
    let alpn = read(cx, options, "ALPNCallback")?;
    write(cx, this, "ALPNCallback", alpn)?;
    let protocols = read(cx, options, "ALPNProtocols")?;
    if cx.to_boolean(alpn) && cx.to_boolean(protocols) {
        return Err(errors::throw_with(
            cx,
            Code::TlsAlpnCallbackWithProtocols,
            &[],
        ));
    }
    for name in ["sessionTimeout", "ticketKeys"] {
        let v = read(cx, options, name)?;
        if cx.to_boolean(v) {
            write(cx, this, name, v)?;
        }
    }
    if cx.to_boolean(protocols) {
        identity::convert(cx, t, protocols, this)?;
    }
    call_m(cx, this, "setSecureContext", &[options])?;

    let mut timeout = read(cx, options, "handshakeTimeout")?;
    if !cx.to_boolean(timeout) {
        timeout = Local::int32(120_000);
    }
    put_at(cx, t, this, It::KHandshakeTimeout, timeout)?;
    let sni = read(cx, options, "SNICallback")?;
    put_at(cx, t, this, It::KSni, sni)?;
    let psk = read(cx, options, "pskCallback")?;
    put_at(cx, t, this, It::KPsk, psk)?;
    let hint = read(cx, options, "pskIdentityHint")?;
    put_at(cx, t, this, It::KPskHint, hint)?;
    validate::number(cx, timeout, "options.handshakeTimeout".into(), None, None)?;
    if cx.to_boolean(sni) {
        validate::function(cx, sni, "options.SNICallback".into())?;
    }
    if cx.to_boolean(psk) {
        validate::function(cx, psk, "options.pskCallback".into())?;
    }
    if cx.to_boolean(hint) {
        validate::string(cx, hint, "options.pskIdentityHint".into())?;
    }
    let n = net_of(cx, t)?;
    let above = n.item(cx, net::It::Server);
    let f = function(
        cx,
        t,
        It::OnConnection,
        ("tlsConnectionListener", 1),
        on_connection,
    )?;
    cx.call(above, this, &[options, f])?;
    if cx.to_boolean(listener) {
        listen(cx, this, "on", "secureConnection", listener)?;
    }
    let trace = read(cx, options, "enableTrace")?;
    put_at(cx, t, this, It::KEnableTrace, trace)
}

/// The options of a context that a server keeps as properties: each one or undefined.
const KEPT: [&str; 13] = [
    "pfx",
    "key",
    "passphrase",
    "cert",
    "clientCertEngine",
    "ca",
    "minVersion",
    "maxVersion",
    "secureProtocol",
    "crl",
    "ciphers",
    "dhparam",
    "secureOptions",
];
/// Those that it keeps as they are.
const PLAIN: [&str; 5] = [
    "sigalgs",
    "ecdhCurve",
    "privateKeyIdentifier",
    "privateKeyEngine",
    "certificateCompression",
];

/// `setSecureContext(options)`: the connections from now on use the new certificates.
fn set_context_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let options = args.get(0);
    validate::object(cx, options, "options".into(), 0)?;
    for name in KEPT {
        let v = read(cx, options, name)?;
        let v = if cx.to_boolean(v) {
            v
        } else {
            Local::undefined()
        };
        write(cx, this, name, v)?;
    }
    for name in PLAIN {
        let v = read(cx, options, name)?;
        write(cx, this, name, v)?;
    }
    let order = read(cx, options, "honorCipherOrder")?;
    let order = order.is_undefined() || cx.to_boolean(order);
    write(cx, this, "honorCipherOrder", Local::boolean(order))?;
    let mut id = read(cx, options, "sessionIdContext")?;
    if !cx.to_boolean(id) {
        let process = t.item(cx, It::Process);
        let argv = read(cx, process, "argv")?;
        let space = text(cx, " ")?;
        let argv = call_m(cx, argv, "join", &[space])?;
        let argv = cx.to_rust_string(argv)?;
        id = text(cx, &ep9_tls::context_id(argv.as_bytes()))?;
    }
    write(cx, this, "sessionIdContext", id)?;
    for name in ["sessionTimeout", "ticketKeys"] {
        let v = read(cx, options, name)?;
        if cx.to_boolean(v) {
            write(cx, this, name, v)?;
        }
    }
    let own = cx.new_object();
    let rest = [
        "honorCipherOrder",
        "sessionIdContext",
        "ticketKeys",
        "sessionTimeout",
    ];
    for name in KEPT.iter().chain(&PLAIN).chain(&rest) {
        let v = read(cx, this, name)?;
        define(cx, own, name, v)?;
    }
    let made = made_context(cx, t, own.into())?;
    write(cx, this, "_sharedCreds", made)?;
    Ok(Local::undefined())
}

// ---- tickets ----------------------------------------------------------------------------------------------------------------

/// `this._sharedCreds.context`.
fn shared<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let secure = read(cx, this, "_sharedCreds")?;
    read(cx, secure, "context")
}

fn get_ticket_keys_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let context = shared(cx, this)?;
    call_m(cx, context, "getTicketKeys", &[])
}

fn set_ticket_keys_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let keys = args.get(0);
    validate::buffer(cx, keys, "buffer".into())?;
    let n = bytes_of(cx, keys)?.map_or(0, |b| ep9_tls::pki::Wiped::from(b).len());
    if n != 48 {
        let line = "Session ticket keys must be a 48-byte buffer";
        let kind = ep9_vm::ErrorKind::Error;
        return Err(errors::coded_error(
            cx,
            kind,
            line,
            "ERR_INTERNAL_ASSERTION",
        ));
    }
    let context = shared(cx, this)?;
    call_m(cx, context, "setTicketKeys", &[keys])?;
    Ok(Local::undefined())
}

fn get_server_data_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let keys = call_m(cx, this, "getTicketKeys", &[])?;
    let keys = ep9_tls::pki::Wiped::from(bytes_of(cx, keys)?.unwrap_or_default());
    let keys = keys.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let keys = text(cx, &keys)?;
    let o = cx.new_object();
    define(cx, o, "ticketKeys", keys)?;
    Ok(o.into())
}

fn set_server_data_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let keys = read(cx, args.get(0), "ticketKeys")?;
    let keys = cx.to_rust_string(keys)?;
    let (pairs, _) = keys.as_bytes().as_chunks::<2>();
    let bytes = pairs.iter().map_while(|[a, b]| {
        let digit = |b: u8| char::from(b).to_digit(16);
        Some((digit(*a)? << 4 | digit(*b)?) as u8)
    });
    let raw = ep9_tls::pki::Wiped::from(bytes.collect::<Vec<u8>>());
    let keys = buffer(cx, t, &raw)?;
    call_m(cx, this, "setTicketKeys", &[keys])?;
    Ok(Local::undefined())
}

// ---- contexts for names --------------------------------------------------------------------------------------------------------

/// `addContext(servername, context)`: `*` in the name stands for one part of it.
fn add_context_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let name = args.get(0);
    if !cx.to_boolean(name) {
        return Err(errors::throw_with(cx, Code::TlsRequiredServerName, &[]));
    }
    let name = cx.to_rust_string(name)?;
    let mut pattern = String::from("^");
    for c in name.chars() {
        match c {
            '*' => pattern.push_str("[^.]*"),
            '.' | '^' | '$' | '+' | '?' | '-' | '\\' | '[' | ']' | '{' | '}' => {
                pattern.push('\\');
                pattern.push(c);
            }
            c => pattern.push(c),
        }
    }
    pattern.push('$');
    let global = cx.global();
    let class = cx.get(global, "RegExp")?;
    let pattern = text(cx, &pattern)?;
    let flags = text(cx, "i")?;
    let re = cx.construct(class, &[pattern, flags], class)?;
    let secure = secure_context(cx, t, args.get(1))?;
    let inner = read(cx, secure, "context")?;
    let entry = cx.create_array_from_list(&[re.into(), inner])?;
    let contexts = read(cx, this, "_contexts")?;
    call_m(cx, contexts, "push", &[entry.into()])?;
    Ok(Local::undefined())
}

/// The `SNICallback` of a server with none of its own: the last context whose name holds.
fn sni_callback_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (name, callback) = (args.get(0), args.get(1));
    let server = read(cx, this, "server")?;
    let contexts = read(cx, server, "_contexts")?;
    for i in (0..length(cx, contexts)?).rev() {
        let entry = nth(cx, contexts, i)?;
        let re = nth(cx, entry, 0)?;
        let fits = call_m(cx, re, "test", &[name])?;
        if cx.to_boolean(fits) {
            let context = nth(cx, entry, 1)?;
            cx.call(callback, Local::undefined(), &[Local::null(), context])?;
            return Ok(Local::undefined());
        }
    }
    let nothing = [Local::null(), Local::undefined()];
    cx.call(callback, Local::undefined(), &nothing)?;
    Ok(Local::undefined())
}

fn on_rejection_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (e, event, sock) = (args.get(0), args.get(1), args.get(2));
    if event.is_string() && cx.to_rust_string(event)? == "secureConnection" {
        return call_m(cx, sock, "destroy", &[e]);
    }
    let n = net_of(cx, t)?;
    let above = n.item(cx, net::It::Server);
    let proto = read(cx, above, "prototype")?;
    let key = text(cx, "nodejs.rejection")?;
    let Some(key) = key.as_string() else {
        return Ok(Local::undefined());
    };
    let key = cx.symbol_for(key)?;
    let f = cx.get_v(proto, key)?;
    cx.call_args(f, this, args.rest(0))
}

// ---- a connection ------------------------------------------------------------------------------------------------------------------

/// `tlsConnectionListener(rawSocket)`.
fn on_connection_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let own = cx.new_object();
    let secure = read(cx, this, "_sharedCreds")?;
    define(cx, own, "secureContext", secure)?;
    define(cx, own, "isServer", Local::boolean(true))?;
    define(cx, own, "server", this)?;
    for name in ["requestCert", "rejectUnauthorized"] {
        let v = read(cx, this, name)?;
        define(cx, own, name, v)?;
    }
    let timeout = at(cx, t, this, It::KHandshakeTimeout)?;
    define(cx, own, "handshakeTimeout", timeout)?;
    for name in ["ALPNProtocols", "ALPNCallback", "pauseOnConnect"] {
        let v = read(cx, this, name)?;
        define(cx, own, name, v)?;
    }
    let mut sni = at(cx, t, this, It::KSni)?;
    if !cx.to_boolean(sni) {
        sni = t.item(cx, It::SniCallback);
    }
    define(cx, own, "SNICallback", sni)?;
    for (name, key) in [
        ("enableTrace", It::KEnableTrace),
        ("pskCallback", It::KPsk),
        ("pskIdentityHint", It::KPskHint),
    ] {
        let v = at(cx, t, this, key)?;
        define(cx, own, name, v)?;
    }
    let socket = socket::create(cx, t, args.get(0), own)?;
    let f = function(
        cx,
        t,
        It::OnServerSecure,
        ("onServerSocketSecure", 0),
        on_secure,
    )?;
    listen(cx, socket, "on", "secure", f)?;
    if count(cx, this, "keylog")? > 0.0 {
        let f = function(cx, t, It::OnSocketKeylog, ("onSocketKeylog", 1), on_keylog)?;
        listen(cx, socket, "on", "keylog", f)?;
    }
    put_at(cx, t, socket, It::KErrorEmitted, Local::boolean(false))?;
    let f = function(cx, t, It::OnSocketClose, ("onSocketClose", 1), on_close)?;
    listen(cx, socket, "on", "close", f)?;
    let f = function(cx, t, It::OnSocketError, ("onSocketTLSError", 1), on_error)?;
    listen(cx, socket, "on", "_tlsError", f)?;
    listen(cx, socket, "on", "error", f)?;
    Ok(Local::undefined())
}

/// `this._tlsOptions.server`.
fn server_of<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let options = read(cx, this, "_tlsOptions")?;
    read(cx, options, "server")
}

/// The handshake is over: 'secureConnection', if the client may come in.
fn on_secure_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if is_true(cx, this, "_requestCert")? {
        let handle = read(cx, this, "_handle")?;
        let e = wrap::verify_error(cx, t, handle)?;
        let why = if cx.to_boolean(e) {
            read(cx, e, "code")?
        } else if !wrap::has_certificate(cx, t, handle)? {
            // (a session of TLS 1.3 without a certificate is no error, and does not authorize the client)
            text(cx, "UNABLE_TO_GET_ISSUER_CERT")?
        } else {
            Local::undefined()
        };
        if why.is_undefined() {
            write(cx, this, "authorized", Local::boolean(true))?;
        } else {
            write(cx, this, "authorizationError", why)?;
            if is_true(cx, this, "_rejectUnauthorized")? {
                call_m(cx, this, "destroy", &[])?;
            }
        }
    }
    if !is_true(cx, this, "destroyed")? && socket::release_control(cx, this)? {
        write(cx, this, "secureConnecting", Local::boolean(false))?;
        let server = server_of(cx, this)?;
        emit(cx, server, "secureConnection", &[this])?;
    }
    Ok(Local::undefined())
}

/// 'tlsClientError', once for a socket that is not secure yet.
fn tell<'s>(cx: &mut Cx<'s>, t: Rec<'s>, this: Local<'s>, e: Option<Local<'s>>) -> JsResult<()> {
    let is_told = at(cx, t, this, It::KErrorEmitted)?;
    if is_true(cx, this, "_controlReleased")? || cx.to_boolean(is_told) {
        return Ok(());
    }
    put_at(cx, t, this, It::KErrorEmitted, Local::boolean(true))?;
    let e = match e {
        Some(e) => e,
        None => connect::reset(cx, "socket hang up")?,
    };
    let server = server_of(cx, this)?;
    emit(cx, server, "tlsClientError", &[e, this])?;
    Ok(())
}

fn on_error_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    tell(cx, t, this, Some(args.get(0)))?;
    Ok(Local::undefined())
}

fn on_close_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    // (closed because of an error: it is told)
    if !cx.to_boolean(args.get(0)) {
        tell(cx, t, this, None)?;
    }
    Ok(Local::undefined())
}

fn on_keylog_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let server = server_of(cx, this)?;
    emit(cx, server, "keylog", &[args.get(0), this])
}

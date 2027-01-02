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

//! `tls.connect`, and the check of the server behind the handshake.
//!
//! ```text
//!  connect(options) ─► TLSSocket ─► net connect ─► _start ─► handshake ─► 'secure'
//!     ─► verifyError() ─► checkServerIdentity(host, certificate) ─► 'secureConnect', or destroy(error)
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, JsObject, JsResult, Local};

use super::super::errors::validate;
use super::super::net::{call_m, emit, is_true, read, text, write};
use super::{
    It, Rec, assign, at, buffer, define, export, function, identity, listen, methods, nth, put_at,
    record, server, socket, warn, wrap,
};

methods! {
    connect_call => connect_steps;
    on_secure => on_secure_steps;
    on_end => on_end_steps;
}

fn connect_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    connect_with(
        cx,
        t,
        [args.get(0), args.get(1), args.get(2), args.get(3)],
        args.len(),
    )
}

/// `tls.connect(...args)` for `node:https`.
pub(in crate::node) fn connect<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    args: [Local<'s>; 4],
    count: usize,
) -> JsResult<Local<'s>> {
    let t = record(cx, k)?;
    connect_with(cx, t, args, count)
}

/// `normalizeConnectArgs(listArgs)`: new options, and the callback.
fn normalize<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    args: [Local<'s>; 4],
    count: usize,
) -> JsResult<[Local<'s>; 2]> {
    let list = cx.create_array_from_list(args.get(..count.min(4)).unwrap_or(&args))?;
    let module = t.item(cx, It::Net);
    let normal = call_m(cx, module, "_normalizeArgs", &[list.into()])?;
    let (given, callback) = (nth(cx, normal, 0)?, nth(cx, normal, 1)?);
    let options: Local<'s> = cx.new_object().into();
    assign(cx, options, given)?;
    let [_, second, third, _] = args;
    let more = if second.is_object() && !second.is_callable() {
        second
    } else {
        third
    };
    assign(cx, options, more)?;
    Ok([options, callback])
}

/// `getAllowUnauthorized()`: `NODE_TLS_REJECT_UNAUTHORIZED=0`, with a warning the first time.
fn allows_all<'s>(cx: &mut Cx<'s>, t: Rec<'s>) -> JsResult<bool> {
    let process = t.item(cx, It::Process);
    let env = read(cx, process, "env")?;
    let v = read(cx, env, "NODE_TLS_REJECT_UNAUTHORIZED")?;
    let allows = v.is_string() && cx.to_rust_string(v)? == "0";
    if allows && t.item(cx, It::IsAllWarned).is_undefined() {
        t.put(cx, It::IsAllWarned, Local::boolean(true))?;
        let line = "Setting the NODE_TLS_REJECT_UNAUTHORIZED environment variable to '0' makes TLS \
                    connections and HTTPS requests insecure by disabling certificate verification.";
        warn(cx, t, line, &[])?;
    }
    Ok(allows)
}

fn connect_with<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    args: [Local<'s>; 4],
    count: usize,
) -> JsResult<Local<'s>> {
    let [given, callback] = normalize(cx, t, args, count)?;
    let allows_all = allows_all(cx, t)?;
    let made = cx.new_object();
    let options: Local<'s> = made.into();
    define(cx, made, "rejectUnauthorized", Local::boolean(!allows_all))?;
    let list = export(cx, t, "DEFAULT_CIPHERS")?;
    define(cx, made, "ciphers", list)?;
    let check = export(cx, t, "checkServerIdentity")?;
    define(cx, made, "checkServerIdentity", check)?;
    define(cx, made, "minDHSize", Local::int32(1024))?;
    assign(cx, options, given)?;
    if !is_true(cx, options, "keepAlive")? {
        write(cx, options, "singleUse", Local::boolean(true))?;
    }
    let check = read(cx, options, "checkServerIdentity")?;
    validate::function(cx, check, "options.checkServerIdentity".into())?;
    let size = read(cx, options, "minDHSize")?;
    validate::number(cx, size, "options.minDHSize".into(), Some(1.0), None)?;

    let mut secure = read(cx, options, "secureContext")?;
    if !cx.to_boolean(secure) {
        secure = server::made_context(cx, t, options)?;
    }
    let session = read(cx, options, "session")?;
    let session = match socket::session_for_reuse(cx, session, options)? {
        Some(s) => buffer(cx, t, &s)?,
        None => Local::undefined(),
    };
    write(cx, options, "session", session)?;

    let own = cx.new_object();
    let has_path = is_true(cx, options, "path")?;
    let rejects = read(cx, options, "rejectUnauthorized")?.as_bool() != Some(false);
    let (yes, no) = (Local::boolean(true), Local::boolean(false));
    for (name, v) in [
        ("pipe", Local::boolean(has_path)),
        ("secureContext", secure),
        ("isServer", no),
        ("requestCert", yes),
        ("rejectUnauthorized", Local::boolean(rejects)),
    ] {
        define(cx, own, name, v)?;
    }
    for name in [
        "allowHalfOpen",
        "session",
        "ALPNProtocols",
        "requestOCSP",
        "enableTrace",
        "pskCallback",
        "highWaterMark",
        "onread",
        "signal",
        "noDelay",
        "keepAlive",
        "keepAliveInitialDelay",
    ] {
        let v = read(cx, options, name)?;
        define(cx, own, name, v)?;
    }
    let below = read(cx, options, "socket")?;
    let this = socket::create(cx, t, below, own)?;
    write(cx, options, "rejectUnauthorized", Local::boolean(rejects))?;
    put_at(cx, t, this, It::KConnectOptions, options)?;
    if cx.to_boolean(callback) {
        listen(cx, this, "once", "secureConnect", callback)?;
    }
    let has_socket = cx.to_boolean(below);
    if !has_socket {
        let timeout = read(cx, options, "timeout")?;
        if cx.to_boolean(timeout) {
            call_m(cx, this, "setTimeout", &[timeout])?;
        }
        let start = read(cx, this, "_start")?;
        call_m(cx, this, "connect", &[options, start])?;
    }
    socket::release_control(cx, this)?;
    let name = read(cx, options, "servername")?;
    if cx.to_boolean(name) {
        if t.item(cx, It::IsIpWarned).is_undefined() {
            let module = t.item(cx, It::Net);
            let version = call_m(cx, module, "isIP", &[name])?;
            if cx.to_boolean(version) {
                let line = "Setting the TLS ServerName to an IP address is not permitted by RFC 6066. \
                            This will be ignored in a future version.";
                warn(cx, t, line, &["DeprecationWarning", "DEP0123"])?;
                t.put(cx, It::IsIpWarned, yes)?;
            }
        }
        call_m(cx, this, "setServername", &[name])?;
    }
    if has_socket {
        socket::start(cx, t, this)?;
    }
    let f = function(
        cx,
        t,
        It::OnConnectSecure,
        ("onConnectSecure", 0),
        on_secure,
    )?;
    listen(cx, this, "on", "secure", f)?;
    let f = function(cx, t, It::OnConnectEnd, ("onConnectEnd", 0), on_end)?;
    listen(cx, this, "prependListener", "end", f)?;
    Ok(this)
}

/// Does the certificate of the server hold for its host? undefined, or an error.
fn identity_error<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    handle: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let host = socket::identity_of(cx, options)?;
    let f = read(cx, options, "checkServerIdentity")?;
    if cx.runs_host(f, identity::check_server_identity)
        && let Some((_, chain)) = wrap::checked(cx, t, handle)?
        && let Some(leaf) = chain.first()
        && let Some(names) = leaf.name_parts(false)
    {
        // (our own check reads two fields: only a program, or an error, needs the whole object)
        let mut names = names.iter().filter(|(key, _)| key == "CN");
        let subject = cx.new_object();
        if let Some((_, name)) = names.next() {
            let name = text(cx, &String::from_utf8_lossy(name))?;
            define(cx, subject, "CN", name)?;
        }
        let alt = match leaf.subject_alt_name() {
            Some(Some(alt)) => text(cx, &String::from_utf8_lossy(&alt))?,
            // (a list that nobody can read is a name that fits no host)
            Some(None) => text(cx, "DNS:")?,
            None => Local::undefined(),
        };
        let cert = cx.new_object();
        define(cx, cert, "subject", subject)?;
        define(cx, cert, "subjectaltname", alt)?;
        let is_one = names.next().is_none();
        if is_one && identity::check_identity(cx, host, cert.into())?.is_undefined() {
            return Ok(Local::undefined());
        }
    }
    let cert = call_m(cx, this, "getPeerCertificate", &[Local::boolean(true)])?;
    cx.call(f, options, &[host, cert])
}

/// The handshake of a client is over.
fn on_secure_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let options = at(cx, t, this, It::KConnectOptions)?;
    let Some(handle) = socket::handle_of(cx, this)? else {
        return Ok(Local::undefined());
    };
    let mut e = wrap::verify_error(cx, t, handle)?;
    if !cx.to_boolean(e) && !wrap::is_reused_of(cx, t, handle)? {
        e = identity_error(cx, t, this, handle, options)?;
    }
    if cx.to_boolean(e) {
        write(cx, this, "authorized", Local::boolean(false))?;
        let mut why = read(cx, e, "code")?;
        if !cx.to_boolean(why) {
            why = read(cx, e, "message")?;
        }
        write(cx, this, "authorizationError", why)?;
        if read(cx, options, "rejectUnauthorized")?.as_bool() != Some(false) {
            return call_m(cx, this, "destroy", &[e]);
        }
    } else {
        write(cx, this, "authorized", Local::boolean(true))?;
    }
    write(cx, this, "secureConnecting", Local::boolean(false))?;
    emit(cx, this, "secureConnect", &[])?;
    put_at(cx, t, this, It::KVerified, Local::boolean(true))?;
    let session = at(cx, t, this, It::KPending)?;
    put_at(cx, t, this, It::KPending, Local::null())?;
    if cx.to_boolean(session) {
        emit(cx, this, "session", &[session])?;
    }
    let f = t.item(cx, It::OnConnectEnd);
    listen(cx, this, "removeListener", "end", f)?;
    Ok(Local::undefined())
}

/// `onConnectEnd`: the server went away in the handshake.
fn on_end_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if is_true(cx, this, "_hadError")? {
        return Ok(Local::undefined());
    }
    let options = at(cx, t, this, It::KConnectOptions)?;
    write(cx, this, "_hadError", Local::boolean(true))?;
    let e = not_established(cx, options)?;
    call_m(cx, this, "destroy", &[e])
}

/// The error for a connection that ended in its handshake.
fn not_established<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<Local<'s>> {
    let line = "Client network socket disconnected before secure TLS connection was established";
    let e = reset(cx, line)?;
    for name in ["path", "host", "port", "localAddress"] {
        let v = read(cx, options, name)?;
        write(cx, e, name, v)?;
    }
    Ok(e)
}

/// `new ConnResetException(message)`.
pub(super) fn reset<'s>(cx: &mut Cx<'s>, message: &str) -> JsResult<Local<'s>> {
    let thrown = cx.throw_error(ep9_vm::ErrorKind::Error, message);
    let e = cx.catch_exception(thrown)?;
    let code = text(cx, "ECONNRESET")?;
    write(cx, e, "code", code)?;
    Ok(e)
}

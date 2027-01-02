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
// Ported for ep9 from Node.js lib/https.js (v24.22.1).

//! The agent of `node:https`: the pool of `node:http` with a name for all options that make one connection unlike
//! another, and the last session of each name.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, HostTable, JsResult, Local, PropAttrs};

use super::super::super::tls;
use super::super::client::{copy_into, length, on, once};
use super::super::incoming::nth;
use super::super::{
    Data, H, It, Nm, agent as of_http, at, bound, closure, define, is_on, keep_of, make_class,
    methods, put, read, send, this_of,
};
use super::tunnel;

methods! {
    create_connection => create_connection_steps;
    keep_socket_alive => keep_socket_alive_steps;
    get_name => get_name_steps;
    get_session => get_session_steps;
    cache_session => cache_session_steps;
    evict_session => evict_session_steps;
}

fn table(t: &mut HostTable) {
    t.file("node:https");
    t.function_class("Agent", 1, construct);
    let rows: [(&'static str, u32, HostFn); 6] = [
        ("createConnection", 0, create_connection),
        ("keepSocketAlive", 1, keep_socket_alive),
        ("getName", 0, get_name),
        ("_getSession", 1, get_session),
        ("_cacheSession", 2, cache_session),
        ("_evictSession", 1, evict_session),
    ];
    for (name, length, f) in rows {
        t.method(name, length, f).attrs(PropAttrs::ALL).constructs();
    }
}

pub(super) fn make_class_of<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    make_class(cx, h, table, Some(It::Agent), (It::HttpsAgent, None))?;
    Ok(())
}

/// `getGlobalAgent(undefined, Agent)`.
pub(super) fn global<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<Local<'s>> {
    let class = h.item(cx, It::HttpsAgent);
    let options = of_http::global_options(cx)?;
    Ok(cx.construct(class, &[options.into()], class)?.into())
}

fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let class = h.item(cx, It::HttpsAgent);
    let this = this_of(cx, this, nt)?;
    if !cx.instance_of(this, class)? {
        return Ok(cx.construct(class, &[args.get(0)], class)?.into());
    }
    let own = cx.new_object_with_proto(Local::null());
    copy_into(cx, own, args.get(0))?;
    let options: Local<'s> = own.into();
    if at(cx, h, options, Nm::DefaultPort)?.is_undefined_or_null() {
        put(cx, h, options, Nm::DefaultPort, Local::int32(443))?;
    }
    if at(cx, h, options, Nm::Protocol)?.is_undefined_or_null() {
        let https = cx.key("https:").value();
        put(cx, h, options, Nm::Protocol, https)?;
    }
    of_http::init(cx, h, this, options)?;
    let options = at(cx, h, this, Nm::Options)?;
    let mut most = read(cx, options, "maxCachedSessions")?;
    if most.is_undefined() {
        most = Local::int32(100);
    }
    cx.put(this, "maxCachedSessions", most)?;
    let cache = cx.new_object();
    let map = cx.new_object();
    define(cx, cache, "map", map)?;
    let list = cx.new_array();
    define(cx, cache, "list", list)?;
    cx.put(this, "_sessionCache", cache)?;
    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        this
    })
}

// ---- a connection -------------------------------------------------------------------------------------------------

/// The options and the callback of `createConnection(options, cb)`, or of the form `(port, host, options, cb)`.
fn options_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(Local<'s>, Local<'s>)> {
    let is_options = |v: Local<'s>| v.is_object() && !v.is_callable();
    let options = if is_options(args.get(0)) {
        args.get(0)
    } else {
        let given = [args.get(1), args.get(2)]
            .into_iter()
            .find(|v| is_options(*v));
        let own = cx.new_object();
        copy_into(cx, own, given.unwrap_or(Local::undefined()))?;
        own.into()
    };
    if args.get(0).is_number() {
        cx.put(options, "port", args.get(0))?;
    }
    if args.get(1).is_string() {
        cx.put(options, "host", args.get(1))?;
    }
    let last = args.get(args.len().saturating_sub(1));
    let cb = if last.is_callable() {
        last
    } else {
        Local::undefined()
    };
    Ok((options, cb))
}

fn create_connection_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (mut options, cb) = options_of(cx, &args)?;
    let name = at(cx, h, options, Nm::AgentKey_)?;
    let is_checked = is_on(cx, h, options, It::KCheckIdentity)?;
    let reuses = cx.to_boolean(name) && !is_checked;
    if reuses {
        let f = read(cx, this, "_getSession")?;
        let session = cx.call(f, this, &[name])?;
        if cx.to_boolean(session) {
            let own = cx.new_object();
            define(cx, own, "session", session)?;
            copy_into(cx, own, options)?;
            options = own.into();
        }
    }
    let socket = match tunnel::of(cx, h, this, options)? {
        Some(plan) => tunnel::open(cx, h, this, (options, cb), plan)?,
        None => {
            let k = keep_of(cx, h)?;
            let none = Local::undefined();
            tls::connect(cx, k, [options, none, none, none], 1)?
        }
    };
    if is_checked {
        put(cx, h, socket, It::KCheckIdentity, Local::boolean(true))?;
    }
    if reuses {
        let f = closure(cx, h, on_session, ("", 1), &[this, name]);
        on(cx, h, socket, Nm::Session, f)?;
        let f = closure(cx, h, on_close, ("", 1), &[this, name]);
        once(cx, h, socket, Nm::Close, f)?;
    }
    Ok(socket)
}

fn on_session<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = bound(cx, &args)?;
    let (agent, name) = (state.item(cx, 1u64), state.item(cx, 2u64));
    let f = read(cx, agent, "_cacheSession")?;
    cx.call(f, agent, &[name, args.get(0)])
}

/// A connection that ended with an error: its session may be the cause.
fn on_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = bound(cx, &args)?;
    if cx.to_boolean(args.get(0)) {
        let (agent, name) = (state.item(cx, 1u64), state.item(cx, 2u64));
        let f = read(cx, agent, "_evictSession")?;
        cx.call(f, agent, &[name])?;
    }
    Ok(Local::undefined())
}

fn keep_socket_alive_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    if is_on(cx, h, args.get(0), It::KCheckIdentity)? {
        return Ok(Local::boolean(false));
    }
    of_http::keep_socket_alive_steps(cx, h, this, args)
}

// ---- the name of a pool ----------------------------------------------------------------------------------------------

/// When an option is a part of the name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum If {
    True,
    Given,
}

/// The options that make the name, in the order of node.
const PARTS: [(&str, If); 20] = [
    ("ca", If::True),
    ("cert", If::True),
    ("clientCertEngine", If::True),
    ("ciphers", If::True),
    ("key", If::True),
    ("pfx", If::True),
    ("rejectUnauthorized", If::Given),
    ("servername", If::True),
    ("minVersion", If::True),
    ("maxVersion", If::True),
    ("secureProtocol", If::True),
    ("crl", If::True),
    ("honorCipherOrder", If::Given),
    ("ecdhCurve", If::True),
    ("dhparam", If::True),
    ("secureOptions", If::Given),
    ("sessionIdContext", If::True),
    ("sigalgs", If::True),
    ("privateKeyIdentifier", If::True),
    ("privateKeyEngine", If::True),
];

/// `getPfxAgentKey(pfx, passphrase)`.
fn name_of_pfx<'s>(cx: &mut Cx<'s>, options: Local<'s>, pfx: Local<'s>) -> JsResult<Local<'s>> {
    if !cx.is_array_or_throw(pfx)? {
        return Ok(pfx);
    }
    let outer = read(cx, options, "passphrase")?;
    let mut all = cx.new_string("")?;
    for i in 0..length(cx, pfx)? {
        let one = nth(cx, pfx, i)?;
        let (mut raw, mut pass) = (one, outer);
        if !one.is_undefined_or_null() {
            let buf = read(cx, one, "buf")?;
            if cx.to_boolean(buf) {
                raw = buf;
            }
            let own = read(cx, one, "passphrase")?;
            if cx.to_boolean(own) {
                pass = own;
            }
        }
        for v in [raw, pass] {
            let (colon, v) = (cx.new_string(":")?, cx.to_string(v)?);
            all = cx.concat_all(&[all, colon, v])?;
        }
    }
    Ok(all.into())
}

fn get_name_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let mut options = args.get(0);
    if options.is_undefined() {
        options = cx.new_object().into();
    }
    let first = of_http::pool_name(cx, h, options)?;
    let count = at(cx, h, options, It::KCheckIdentity)?;
    // (the values stay on the stack: the GC looks for them there)
    let mut values = [Local::undefined(); PARTS.len()];
    let mut is_plain = !cx.to_boolean(count);
    for (to, (name, when)) in values.iter_mut().zip(PARTS) {
        let mut v = read(cx, options, name)?;
        let counts = match when {
            If::True => cx.to_boolean(v),
            If::Given => !v.is_undefined(),
        };
        if !counts {
            continue;
        }
        match name {
            "servername" => {
                let host = at(cx, h, options, Nm::Host)?;
                if cx.is_strictly_equal(v, host) {
                    continue;
                }
            }
            "pfx" => v = name_of_pfx(cx, options, v)?,
            "sigalgs" => {
                let global = cx.global();
                let json = cx.get(global, "JSON")?;
                let f = read(cx, json, "stringify")?;
                v = cx.call(f, json, &[v])?;
            }
            _ => {}
        }
        *to = v;
        is_plain = false;
    }
    // Most requests have none of them, and go to the place of the one before.
    let last = Data::from(h.item(cx, It::HttpsPoolName));
    if is_plain
        && let Some(last) = last
        && last.item(cx, 0u64).is_same_bits(&first)
    {
        return Ok(last.item(cx, 1u64));
    }
    let (empty, colon) = (cx.new_string("")?, cx.new_string(":")?);
    let mut name = cx.to_string(first)?;
    for v in values {
        let text = if v.is_undefined() {
            Local::from(empty)
        } else {
            v
        };
        let text = cx.to_string(text)?;
        name = cx.concat_all(&[name, colon, text])?;
    }
    if cx.to_boolean(count) {
        let count = cx.to_string(count)?;
        name = cx.concat_all(&[name, colon, count])?;
    }
    // (as a key of an object: one string for each name)
    let name = cx.to_property_key(name)?.value();
    if is_plain {
        let record = cx.new_record(&[first, name]);
        h.put(cx, It::HttpsPoolName, record)?;
    }
    Ok(name)
}

// ---- the sessions --------------------------------------------------------------------------------------------------------

/// `this._sessionCache`: its map and its list.
fn cache_of<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<[Local<'s>; 2]> {
    let cache = read(cx, this, "_sessionCache")?;
    Ok([read(cx, cache, "map")?, read(cx, cache, "list")?])
}

fn get_session_steps<'s>(
    cx: &mut Cx<'s>,
    _h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let [map, _] = cache_of(cx, this)?;
    let key = cx.to_property_key(args.get(0))?;
    cx.get_v(map, key)
}

fn cache_session_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let most = read(cx, this, "maxCachedSessions")?;
    if most.as_number() == Some(0.0) {
        return Ok(Local::undefined());
    }
    let (name, session) = (args.get(0), args.get(1));
    let [map, list] = cache_of(cx, this)?;
    let key = cx.to_property_key(name)?;
    let known = cx.get_v(map, key)?;
    if !cx.to_boolean(known) {
        let most = cx.to_number(most)?;
        if length(cx, list)? as f64 >= most {
            let old = send(cx, h, list, Nm::Shift, &[])?;
            drop_session(cx, map, old)?;
        }
        send(cx, h, list, Nm::Push, &[name])?;
    }
    cx.put(map, key, session)?;
    Ok(Local::undefined())
}

fn drop_session<'s>(cx: &mut Cx<'s>, map: Local<'s>, name: Local<'s>) -> JsResult<()> {
    let key = cx.to_property_key(name)?;
    if let Some(map) = map.as_object() {
        cx.delete(map, key)?;
    }
    Ok(())
}

fn evict_session_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let name = args.get(0);
    let [map, list] = cache_of(cx, this)?;
    for i in 0..length(cx, list)? {
        let one = nth(cx, list, i)?;
        if cx.is_strictly_equal(one, name) {
            let at = Local::number(i as f64);
            send(cx, h, list, Nm::Splice, &[at, Local::int32(1)])?;
            drop_session(cx, map, name)?;
            break;
        }
    }
    Ok(Local::undefined())
}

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
// Ported for ep9 from Node.js lib/internal/dns/{utils,callback_resolver,promises}.js and src/cares_wrap.cc
// (v24.22.1).

//! The class `Resolver` of `node:dns` and that of `node:dns/promises`, and the functions of the two modules that
//! ask the default one.
//!
//! ```text
//!  Resolver ─► ResolverBase       { _handle }
//!      │ _handle.queryA(req, name)
//!      ▼
//!  ChannelWrap                    the id of a channel
//!      │ Net::dns_ask(channel, operation, question)
//!      ▼
//!  crate::net::dns                sockets, messages, times: Rust only
//!      │ Task::Completion(operation)
//!      ▼
//!  finish() ─► req.oncomplete(code, value, times) ─► the callback, or the promise
//! ```
//!
//! A question holds its handle, so a `Resolver` that nobody has lives until its answers came. Then a
//! FinalizationRegistry tells the id of the channel, which is free from then on.
//!
//! The default resolver is made at the first question, not with the module: to read the settings of the system costs
//! more than the rest of `require('dns')`.

use std::net::{IpAddr, SocketAddr};

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, PropAttrs};

use super::records;
use super::{BOUND, It, no_nulls};
use crate::keep;
use crate::net::dns::message::Kind;
use crate::net::dns::{Ask, PORT, Waits};
use crate::node::async_hooks::scope;
use crate::node::buffer::check::old_kind;
use crate::node::crypto::calls::own_name;
use crate::node::crypto::data::Data;
use crate::node::errors::{self, Code, host, validate};
use crate::node::net::{self, call, call_m, define, port_of, read, text};
use crate::node::perf_hooks::{self, Type};
use crate::node::{inspect, shared, uv};

/// A kind of question: the method of the handle, the method of the class, its name for `resolve`, and the records.
struct Row {
    binding: &'static str,
    method: &'static str,
    short: &'static str,
    /// `None`: the names of an address.
    kind: Option<Kind>,
}

const fn row(
    binding: &'static str,
    method: &'static str,
    short: &'static str,
    kind: Option<Kind>,
) -> Row {
    Row {
        binding,
        method,
        short,
        kind,
    }
}

/// In the order of the methods of the class.
static ROWS: [Row; 14] = [
    row("queryAny", "resolveAny", "ANY", Some(Kind::Any)),
    row("queryA", "resolve4", "A", Some(Kind::A)),
    row("queryAaaa", "resolve6", "AAAA", Some(Kind::Aaaa)),
    row("queryCaa", "resolveCaa", "CAA", Some(Kind::Caa)),
    row("queryCname", "resolveCname", "CNAME", Some(Kind::Cname)),
    row("queryMx", "resolveMx", "MX", Some(Kind::Mx)),
    row("queryNs", "resolveNs", "NS", Some(Kind::Ns)),
    row("queryTlsa", "resolveTlsa", "TLSA", Some(Kind::Tlsa)),
    row("queryTxt", "resolveTxt", "TXT", Some(Kind::Txt)),
    row("querySrv", "resolveSrv", "SRV", Some(Kind::Srv)),
    row("queryPtr", "resolvePtr", "PTR", Some(Kind::Ptr)),
    row("queryNaptr", "resolveNaptr", "NAPTR", Some(Kind::Naptr)),
    row("querySoa", "resolveSoa", "SOA", Some(Kind::Soa)),
    row("getHostByAddr", "reverse", "", None),
];

/// The codes that a handle gives for a list of servers, and their texts: `DNS_ESETSRVPENDING`, `ARES_EBADSTR`.
const PENDING: i32 = -1000;
const BAD_TEXT: i32 = 17;

/// The closure data of the functions that ask the default resolver.
#[derive(Clone, Copy)]
#[repr(u64)]
enum Bound {
    /// The record of the module.
    Module,
    /// The resolver; undefined until the first question.
    Resolver,
    Last,
}

impl From<Bound> for u64 {
    fn from(i: Bound) -> u64 {
        i as u64
    }
}

old_kind! {
    query => query_steps;
    resolve => resolve_steps;
    promises_query => promises_query_steps;
    promises_resolve => promises_resolve_steps;
    set_default_servers => set_default_servers_steps;
    set_promises_servers => set_promises_servers_steps;
}

// ---- the tables ------------------------------------------------------------------------------------------------------

pub(super) fn base_class(t: &mut HostTable) {
    t.file("node:internal/dns/utils");
    t.class("ResolverBase", 0, construct);
    t.method("cancel", 0, cancel);
    t.method("getServers", 0, get_servers);
    t.method("setServers", 1, set_servers);
    t.method("setLocalAddress", 2, set_local_address);
}

pub(super) fn callback_class(t: &mut HostTable) {
    t.file("node:internal/dns/callback_resolver");
    t.class("Resolver", 0, construct);
    for row in &ROWS {
        let m = t.method(row.method, 2, query).named(row.binding);
        m.attrs(PropAttrs::ALL).constructs();
    }
    let m = t.method("resolve", 3, resolve);
    m.attrs(PropAttrs::ALL).constructs();
}

pub(super) fn promises_class(t: &mut HostTable) {
    t.file("node:internal/dns/promises");
    t.class("Resolver", 0, construct);
    for row in &ROWS {
        let m = t.method(row.method, 2, promises_query).named(row.binding);
        m.attrs(PropAttrs::ALL).constructs();
    }
    let m = t.method("resolve", 2, promises_resolve);
    m.attrs(PropAttrs::ALL).constructs();
}

pub(super) fn handle_class(t: &mut HostTable) {
    t.file("node:internal/dns/utils");
    t.function_class("ChannelWrap", 0, super::request);
    for row in &ROWS {
        t.method(row.binding, 0, ask).enumerable();
    }
    t.method("getServers", 0, handle_get_servers).enumerable();
    t.method("setServers", 0, handle_set_servers).enumerable();
    t.method("setLocalAddress", 0, handle_set_local)
        .enumerable();
    t.method("cancel", 0, handle_cancel).enumerable();
}

fn bound_callbacks(t: &mut HostTable) {
    t.file("node:internal/dns/callback_resolver");
    for (name, shown, length) in BOUND {
        let m = t.method(name, length, bound_query).named(shown);
        m.attrs(PropAttrs::ALL);
    }
}

fn bound_promises(t: &mut HostTable) {
    t.file("node:internal/dns/promises");
    for (name, shown, length) in BOUND {
        let length = if name == "resolve" { 2 } else { length };
        let m = t.method(name, length, bound_promises_query).named(shown);
        m.attrs(PropAttrs::ALL);
    }
}

/// Puts the functions that ask the default resolver on `to`, the exports of a module: new functions each time, as in
/// node (`bindDefaultResolver`), so one that a program has keeps its resolver.
pub(super) fn bind<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    to: Local<'s, JsObject>,
    is_promises: bool,
) -> JsResult<()> {
    let data = match Data::from(d.item(cx, It::Default)) {
        Some(data) => data,
        None => set_default(cx, d, Local::undefined())?,
    };
    let fresh = cx.new_object();
    let table = match is_promises {
        true => bound_promises,
        false => bound_callbacks,
    };
    cx.define_host_members(fresh, table, data.value())?;
    for (name, ..) in BOUND {
        let f = cx.get(fresh, name)?;
        cx.put(to, name, f)?;
    }
    Ok(())
}

/// Makes `resolver` the default one.
fn set_default<'s>(cx: &mut Cx<'s>, d: Data<'s>, resolver: Local<'s>) -> JsResult<Data<'s>> {
    let data = Data::new::<{ Bound::Last as usize }>(cx);
    data.put(cx, Bound::Module, d.value())?;
    data.put(cx, Bound::Resolver, resolver)?;
    d.put(cx, It::Default, data.value())?;
    Ok(data)
}

/// The record of the module and the resolver of a function that [`bind`] made.
fn default_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(Data<'s>, Local<'s>)> {
    let data = Data::of(cx, args)?;
    let Some(d) = Data::from(data.item(cx, Bound::Module)) else {
        return Err(cx.throw_type_error("ep9_rt: a function with no module"));
    };
    let known = data.item(cx, Bound::Resolver);
    if known.is_object() {
        return Ok((d, known));
    }
    let base = d.item(cx, It::Base);
    let proto = read(cx, base, "prototype")?;
    let resolver = cx.new_object_with_proto(proto);
    let handle = new_handle(cx, d, Waits::DEFAULT)?;
    define(cx, resolver, "_handle", handle)?;
    data.put(cx, Bound::Resolver, resolver)?;
    Ok((d, resolver.into()))
}

// ---- class ResolverBase ------------------------------------------------------------------------------------------------

impl Waits {
    /// Those of `new Resolver()`.
    const DEFAULT: Waits = Waits {
        timeout: -1,
        tries: 4,
        max_timeout: 0,
    };
}

fn construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(nt) = nt.as_object() else {
        let name = own_name(cx, &args)?;
        let why = format!("Class constructor {name} cannot be invoked without 'new'");
        return Err(cx.throw_type_error(&why));
    };
    let d = Data::of(cx, &args)?;
    let this = cx.ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
    let mut options = Waits::DEFAULT;
    let given = args.get(0);
    if given.is_object() {
        let given = net::copy_of(cx, given)?;
        for (name, to, limits) in [
            ("timeout", &mut options.timeout, (-1.0, validate::INT32.1)),
            ("tries", &mut options.tries, (1.0, validate::INT32.1)),
            ("maxTimeout", &mut options.max_timeout, validate::UINT32),
        ] {
            let v = cx.get(given, name)?;
            if !v.is_undefined() {
                let name = format!("options.{name}");
                let n = validate::integer(cx, v, (&*name).into(), limits)?;
                // (a time of 25 days or more: c-ares has it as int, and so no limit)
                *to = cx.to_int32(Local::number(n))?;
            }
        }
    }
    let handle = new_handle(cx, d, options)?;
    define(cx, this, "_handle", handle)?;
    Ok(this.into())
}

/// `new ChannelWrap(..)`.
fn new_handle<'s>(cx: &mut Cx<'s>, d: Data<'s>, options: Waits) -> JsResult<Local<'s, JsObject>> {
    if d.item(cx, It::Registry).is_undefined() {
        let proto = cx.intrinsic(IntrinsicId::FinalizationRegistryPrototype);
        let free = cx.new_builtin_closure(free, "", 1, Local::undefined());
        let registry = cx.new_finalization_registry(proto, free);
        d.put(cx, It::Registry, registry)?;
    }
    let proto = d.object(cx, It::HandleProto)?;
    let key = d.key(cx, It::HandleKey)?;
    let id = shared(cx)?.lp.socks(|net| net.dns_new(options));
    let id = Local::number(f64::from(id));
    let handle = cx.new_private_object(proto, key, id);
    // (for the hooks of `node:async_hooks`: it ends when nobody has the handle)
    let kept = scope::keep_of(cx, "DNSCHANNEL", handle.into(), false)?;
    let held = match kept.is_undefined() {
        true => id,
        false => cx.new_record(&[id, kept]).into(),
    };
    let registry = d.item(cx, It::Registry);
    cx.finalization_registry_register(registry, handle, held, Local::undefined())?;
    Ok(handle)
}

/// The callback of the registry: the handle of a channel is gone. `args.get(0)`: its id, or that and what its async
/// resource kept.
fn free<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut id = args.get(0);
    if let Some(held) = id.as_array() {
        let [of, kept] = [0, 1].map(|i| cx.dense_element(held, i).unwrap_or(Local::undefined()));
        scope::over(cx, kept);
        id = of;
    }
    let id = cx.to_uint32(id)?;
    shared(cx)?.lp.socks(|net| net.dns_free(id));
    Ok(Local::undefined())
}

fn cancel<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let handle = read(cx, this, "_handle")?;
    call_m(cx, handle, "cancel", &[])?;
    Ok(Local::undefined())
}

fn get_servers<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    servers_of(cx, this)
}

/// `['1.2.3.4', '[::1]:5300']`.
fn servers_of<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let handle = read(cx, this, "_handle")?;
    let rows = call_m(cx, handle, "getServers", &[])?;
    let out = cx.new_array();
    let Some(rows) = rows.as_object() else {
        return Ok(out.into());
    };
    let count = cx.get(rows, "length")?;
    for i in 0..cx.to_length(count)? {
        let row = cx.get_index(rows, i)?;
        let (ip, port) = (read(cx, row, "0")?, read(cx, row, "1")?);
        let is_plain = !cx.to_boolean(port) || port.as_number() == Some(f64::from(PORT));
        let shown = if is_plain {
            ip
        } else {
            let is_v6 = net::version_of(cx, ip)? == 6;
            let (ip, port) = (cx.to_rust_string(ip)?, cx.to_rust_string(port)?);
            match is_v6 {
                true => text(cx, &format!("[{ip}]:{port}"))?,
                false => text(cx, &format!("{ip}:{port}"))?,
            }
        };
        cx.create_data_property_index_or_throw(out, i, shown)?;
    }
    Ok(out.into())
}

fn set_servers<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_servers_of(cx, this, args.get(0))?;
    Ok(Local::undefined())
}

fn set_servers_of<'s>(cx: &mut Cx<'s>, this: Local<'s>, servers: Local<'s>) -> JsResult<()> {
    validate::array(cx, servers, "servers".into())?;
    let fresh = cx.new_array();
    let mut count = 0;
    if let Some(list) = servers.as_object() {
        let length = cx.get(list, "length")?;
        for i in 0..cx.to_length(length)? {
            if !cx.has_index(list, i)? {
                continue;
            }
            let one = cx.get_index(list, i)?;
            let (version, ip, port) = server_of(cx, one, i)?;
            let port = Local::int32(i32::from(port));
            let row = cx.create_array_from_list(&[Local::int32(version), ip, port])?;
            cx.create_data_property_index_or_throw(fresh, count, row)?;
            count += 1;
        }
    }
    let handle = read(cx, this, "_handle")?;
    let code = call_m(cx, handle, "setServers", &[fresh.into()])?;
    let why = match uv::int(code) {
        0 => return Ok(()),
        PENDING => "There are pending queries.",
        _ => "Misformatted string",
    };
    let shown = inspect::inspect(cx, servers, 0)?;
    Err(errors::throw_with(
        cx,
        Code::DnsSetServersFailed,
        &[why, &shown],
    ))
}

/// The version, the address and the port of a server that a program gives: `1.2.3.4`, `1.2.3.4:53`, `::1`, `[::1]`,
/// `[::1]:53`.
fn server_of<'s>(cx: &mut Cx<'s>, v: Local<'s>, i: u64) -> JsResult<(i32, Local<'s>, u16)> {
    let name = format!("servers[{i}]");
    validate::string(cx, v, (&*name).into())?;
    let version = net::version_of(cx, v)?;
    if version != 0 {
        return Ok((version, v, PORT));
    }
    let shown = cx.to_rust_string(v)?;
    // `addrSplitRE`: the digits after the last colon.
    let is_number = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    let (host, port) = match shown.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && is_number(port) => (host, Some(port)),
        _ => (shown.as_str(), None),
    };
    // `IPv6RE`: what is between the first brackets, whatever comes after them.
    let inner = shown
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'));
    let inner = inner.map(|(ip, _)| ip).filter(|ip| !ip.contains('['));
    for ip in [inner, Some(host)].into_iter().flatten() {
        let ip = text(cx, ip)?;
        let version = net::version_of(cx, ip)?;
        if version != 0 {
            let port = port.and_then(|p| p.parse::<f64>().ok()).unwrap_or(0.0);
            let port = match port {
                0.0 => PORT,
                port => port_of(cx, Local::number(port), "Port")?,
            };
            return Ok((version, ip, port));
        }
    }
    Err(errors::throw_with(cx, Code::InvalidIpAddress, &[&shown]))
}

fn set_local_address<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (v4, v6) = (args.get(0), args.get(1));
    no_nulls(cx, v4, "ipv4")?;
    if !v6.is_undefined() {
        no_nulls(cx, v6, "ipv6")?;
    }
    let handle = read(cx, this, "_handle")?;
    call_m(cx, handle, "setLocalAddress", &[v4, v6])?;
    Ok(Local::undefined())
}

// ---- the questions ------------------------------------------------------------------------------------------------------

/// `resolver.resolve4(name, options, callback)`, and the others: the name of the function says which.
fn query_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let binding = own_name(cx, &args)?;
    query_with(cx, d, this, &binding, &args)
}

fn query_with<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    binding: &str,
    args: &Args<'s>,
) -> JsResult<Local<'s>> {
    let (options, callback) = match args.len() > 2 {
        true => (args.get(1), args.get(2)),
        false => (Local::undefined(), args.get(1)),
    };
    start(cx, d, this, binding, args.get(0), options, callback)
}

fn start<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    binding: &str,
    name: Local<'s>,
    options: Local<'s>,
    callback: Local<'s>,
) -> JsResult<Local<'s>> {
    no_nulls(cx, name, "name")?;
    validate::function(cx, callback, "callback".into())?;
    let proto = d.item(cx, It::QueryReq);
    let req = cx.new_object_with_proto(proto);
    let shown = text(cx, binding)?;
    define(cx, req, "bindingName", shown)?;
    define(cx, req, "callback", callback)?;
    define(cx, req, "hostname", name)?;
    let done = d.item(cx, It::OnResolve);
    define(cx, req, "oncomplete", done)?;
    let ttl = wants_ttl(cx, options)?;
    define(cx, req, "ttl", Local::boolean(ttl))?;
    let handle = read(cx, this, "_handle")?;
    let errno = call_m(cx, handle, binding, &[req.into(), name])?;
    if cx.to_boolean(errno) {
        let e = host::dns_error(cx, uv::int(errno), binding, name)?;
        return Err(cx.throw(e));
    }
    time_question(cx, req.into(), binding, name, ttl)?;
    Ok(req.into())
}

/// For an observer of 'dns'.
fn time_question<'s>(
    cx: &mut Cx<'s>,
    req: Local<'s>,
    binding: &str,
    name: Local<'s>,
    ttl: bool,
) -> JsResult<()> {
    perf_hooks::start(cx, req, (binding, Type::Dns), |cx| {
        let o = cx.new_object();
        define(cx, o, "host", name)?;
        define(cx, o, "ttl", Local::boolean(ttl))?;
        Ok(o)
    })
}

fn timed_question<'s>(cx: &mut Cx<'s>, req: Local<'s>, result: Local<'s>) -> JsResult<()> {
    perf_hooks::stop(cx, req, Type::Dns, |cx, o| define(cx, o, "result", result))
}

/// `!!(options?.ttl)`.
fn wants_ttl<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<bool> {
    if options.is_undefined_or_null() {
        return Ok(false);
    }
    let ttl = read(cx, options, "ttl")?;
    Ok(cx.to_boolean(ttl))
}

/// The method of the handle for the type `short` (`MX`).
fn binding_of<'s>(cx: &mut Cx<'s>, short: Local<'s>) -> JsResult<&'static str> {
    let name = cx.to_rust_string(short)?;
    let row = ROWS.iter().find(|r| r.short == name && !name.is_empty());
    row.map(|r| r.binding)
        .ok_or_else(|| errors::invalid_arg_value(cx, &"rrtype".into(), short, &"is invalid".into()))
}

/// `resolver.resolve(name, type, callback)`.
fn resolve_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    resolve_with(cx, d, this, &args)
}

fn resolve_with<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<Local<'s>> {
    let (name, short, mut callback) = (args.get(0), args.get(1), args.get(2));
    let binding = if short.is_string() {
        binding_of(cx, short)?
    } else if short.is_callable() {
        callback = short;
        "queryA"
    } else {
        let want = ["string".into()];
        return Err(errors::invalid_arg_type(cx, &"rrtype".into(), &want, short));
    };
    start(cx, d, this, binding, name, Local::undefined(), callback)
}

/// `dns.resolve4(..)` and the others.
fn bound_query<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, resolver) = default_of(cx, &args)?;
    let name = own_name(cx, &args)?;
    match name.strip_prefix("bound ").unwrap_or(&name) {
        "getServers" => servers_of(cx, resolver),
        "resolve" => resolve_with(cx, d, resolver, &args),
        binding => query_with(cx, d, resolver, binding, &args),
    }
}

/// `onresolve(err, result, ttls)`, with the request as `this`.
pub(super) fn on_resolve<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let result = with_ttls(cx, this, args.get(1), args.get(2))?;
    match failure(cx, this, args.get(0))? {
        Some(e) => {
            call_m(cx, this, "callback", &[e])?;
        }
        None => {
            call_m(cx, this, "callback", &[Local::null(), result])?;
            timed_question(cx, this, result)?;
        }
    }
    Ok(Local::undefined())
}

/// The error of the request `req` with the code `code`, if it has one.
fn failure<'s>(cx: &mut Cx<'s>, req: Local<'s>, code: Local<'s>) -> JsResult<Option<Local<'s>>> {
    if !cx.to_boolean(code) {
        return Ok(None);
    }
    let (binding, name) = (read(cx, req, "bindingName")?, read(cx, req, "hostname")?);
    let binding = cx.to_rust_string(binding)?;
    let e = match code.as_string() {
        Some(code) => {
            let code = cx.to_rust_string(code)?;
            host::resolver_error(cx, &code, &binding, name)?
        }
        None => host::dns_error(cx, uv::int(code), &binding, name)?,
    };
    Ok(Some(e))
}

/// `result`, or with the times `ttls` and the option `ttl` of the request `req`: `[{ address, ttl }]`.
fn with_ttls<'s>(
    cx: &mut Cx<'s>,
    req: Local<'s>,
    result: Local<'s>,
    ttls: Local<'s>,
) -> JsResult<Local<'s>> {
    let (Some(list), Some(ttls)) = (result.as_object(), ttls.as_object()) else {
        return Ok(result);
    };
    let ttl = read(cx, req, "ttl")?;
    if !cx.to_boolean(ttl) {
        return Ok(result);
    }
    let out = cx.new_array();
    let count = cx.get(list, "length")?;
    for i in 0..cx.to_length(count)? {
        let one = cx.new_object();
        let (address, ttl) = (cx.get_index(list, i)?, cx.get_index(ttls, i)?);
        define(cx, one, "address", address)?;
        define(cx, one, "ttl", ttl)?;
        cx.create_data_property_index_or_throw(out, i, one)?;
    }
    Ok(out.into())
}

// ---- promises ----------------------------------------------------------------------------------------------------------

fn promises_query_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let binding = own_name(cx, &args)?;
    promise(cx, d, this, &binding, args.get(0), args.get(1))
}

/// A promise for the answer to the question `binding` for `name`.
fn promise<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    binding: &str,
    name: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    no_nulls(cx, name, "name")?;
    let ttl = wants_ttl(cx, options)?;
    let class = cx.intrinsic(IntrinsicId::Promise);
    let promise = cx.new_promise_capability(class)?;
    let proto = d.item(cx, It::QueryReq);
    let req = cx.new_object_with_proto(proto);
    let shown = text(cx, binding)?;
    define(cx, req, "bindingName", shown)?;
    define(cx, req, "hostname", name)?;
    let done = d.item(cx, It::OnPromise);
    define(cx, req, "oncomplete", done)?;
    define(cx, req, "resolve", promise.resolve)?;
    define(cx, req, "reject", promise.reject)?;
    define(cx, req, "ttl", Local::boolean(ttl))?;
    let handle = read(cx, this, "_handle")?;
    let errno = call_m(cx, handle, binding, &[req.into(), name])?;
    if cx.to_boolean(errno) {
        let e = host::dns_error(cx, uv::int(errno), binding, name)?;
        call(cx, promise.reject, &[e])?;
    } else {
        time_question(cx, req.into(), binding, name, ttl)?;
    }
    Ok(promise.promise.into())
}

fn promises_resolve_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    promises_resolve_with(cx, d, this, &args)
}

fn promises_resolve_with<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<Local<'s>> {
    let short = args.get(1);
    let binding = if short.is_undefined() {
        "queryA"
    } else {
        validate::string(cx, short, "rrtype".into())?;
        binding_of(cx, short)?
    };
    promise(cx, d, this, binding, args.get(0), Local::undefined())
}

/// `dns.promises.resolve4(..)` and the others.
fn bound_promises_query<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, resolver) = default_of(cx, &args)?;
    let name = own_name(cx, &args)?;
    match name.strip_prefix("bound ").unwrap_or(&name) {
        "getServers" => servers_of(cx, resolver),
        "resolve" => promises_resolve_with(cx, d, resolver, &args),
        binding => promise(cx, d, resolver, binding, args.get(0), args.get(1)),
    }
}

/// The `onresolve` of a promise.
pub(super) fn on_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(e) = failure(cx, this, args.get(0))? {
        call_m(cx, this, "reject", &[e])?;
        return Ok(Local::undefined());
    }
    let result = with_ttls(cx, this, args.get(1), args.get(2))?;
    call_m(cx, this, "resolve", &[result])?;
    timed_question(cx, this, result)?;
    Ok(Local::undefined())
}

// ---- dns.setServers ------------------------------------------------------------------------------------------------------

/// `dns.setServers(servers)`: a new default resolver, for both modules.
fn set_default_servers_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    new_default(cx, d, It::Resolver, args.get(0))?;
    for (exports, is_promises) in [(It::Exports, false), (It::Promises, true)] {
        if let Some(to) = d.item(cx, exports).as_object() {
            bind(cx, d, to, is_promises)?;
        }
    }
    Ok(Local::undefined())
}

/// `dns.promises.setServers(servers)`: for its own module only, as in node.
fn set_promises_servers_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    new_default(cx, d, It::PromisesResolver, args.get(0))?;
    if let Some(to) = d.item(cx, It::Promises).as_object() {
        bind(cx, d, to, true)?;
    }
    Ok(Local::undefined())
}

fn new_default<'s>(cx: &mut Cx<'s>, d: Data<'s>, class: It, servers: Local<'s>) -> JsResult<()> {
    let class = d.item(cx, class);
    let proto = read(cx, class, "prototype")?;
    let resolver = cx.new_object_with_proto(proto);
    let handle = new_handle(cx, d, Waits::DEFAULT)?;
    define(cx, resolver, "_handle", handle)?;
    set_servers_of(cx, resolver.into(), servers)?;
    set_default(cx, d, resolver.into())?;
    Ok(())
}

// ---- class ChannelWrap -----------------------------------------------------------------------------------------------------

/// The channel of the handle `this`.
fn channel_of<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<u32> {
    let key = d.key(cx, It::HandleKey)?;
    match cx.private_get(this, key).and_then(|v| v.as_number()) {
        Some(id) => cx.to_uint32(Local::number(id)),
        None => Err(cx.throw_type_error("Illegal invocation")),
    }
}

/// `handle.queryA(req, name)` and the others: 0, or the number of the error for an address that is none.
fn ask<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let binding = own_name(cx, &args)?;
    let channel = channel_of(cx, d, this)?;
    let (req, name) = (args.get(0), args.get(1));
    let Some((at, row)) = (0..).zip(&ROWS).find(|(_, r)| r.binding == binding) else {
        return Err(cx.throw_type_error("Illegal invocation"));
    };
    let mut name = cx.to_rust_string(name)?;
    let question = match row.kind {
        Some(kind) => {
            match name.is_ascii() {
                true => name.make_ascii_lowercase(),
                false => name = crate::web::domain_to_ascii(&name),
            }
            Ask::Records(&name, kind)
        }
        None => match net::parse_ip(&name) {
            Some((ip, _)) => Ask::Names(ip),
            None => return Ok(Local::int32(net::errno("EINVAL"))),
        },
    };
    let rt = shared(cx)?;
    let op = rt.lp.next_id();
    let asked = rt.lp.socks_at(|net, io| {
        net.dns_ask(channel, op, question, io);
        Ok(())
    });
    if let Err(e) = asked {
        return Ok(Local::int32(uv::of(&e).1));
    }
    rt.lp.begin_op(op);
    let op_value = Local::number(f64::from(op));
    let kept: Local<'s, JsArray> = cx.new_record(&[op_value, req, Local::int32(at), this]);
    let finish = d.item(cx, It::FinishQuery);
    let entry = cx.new_record(&[finish, kept.into()]);
    let k = d.object(cx, It::Keep)?;
    keep::store(cx, k, op, "QUERYWRAP", entry)?;
    Ok(Local::int32(0))
}

/// The answer for the entry `args.get(0)` came. With `args.get(1)` the program ends: nobody gets it.
pub(super) fn finish<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let Some(kept) = args.get(0).as_array() else {
        return Ok(none);
    };
    let [op, req, at] = [0, 1, 2].map(|i| cx.dense_element(kept, i).unwrap_or(none));
    let op = cx.to_uint32(op)?;
    let end = shared(cx)?.lp.socks(|net| net.dns_take(op));
    let Some(end) = end.filter(|_| args.get(1).as_bool() != Some(true)) else {
        return Ok(none);
    };
    let at = usize::try_from(uv::int(at)).unwrap_or(usize::MAX);
    let kind = ROWS.get(at).and_then(|r| r.kind);
    let value = match end {
        Ok(answer) => records::value(cx, kind, answer)?,
        Err(status) => Err(status),
    };
    match value {
        Ok((v, None)) => call_m(cx, req, "oncomplete", &[Local::int32(0), v])?,
        Ok((v, Some(ttls))) => call_m(cx, req, "oncomplete", &[Local::int32(0), v, ttls])?,
        Err(status) => {
            let code = text(cx, status.code())?;
            call_m(cx, req, "oncomplete", &[code])?
        }
    };
    Ok(none)
}

/// `[[ip, port], ..]`.
fn handle_get_servers<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let id = channel_of(cx, d, this)?;
    let servers = shared(cx)?.lp.socks(|net| net.dns_servers(id));
    let out = cx.new_array();
    for (i, server) in (0..).zip(servers) {
        let ip = text(cx, &net::text_of_ip(&server.ip()))?;
        let port = Local::int32(i32::from(server.port()));
        let row = cx.create_array_from_list(&[ip, port])?;
        cx.create_data_property_index_or_throw(out, i, row)?;
    }
    Ok(out.into())
}

/// Takes `[[version, ip, port], ..]`: 0, or [`PENDING`], or [`BAD_TEXT`].
fn handle_set_servers<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let id = channel_of(cx, d, this)?;
    let mut servers: Vec<SocketAddr> = Vec::new();
    if let Some(rows) = args.get(0).as_object() {
        let count = cx.get(rows, "length")?;
        for i in 0..cx.to_length(count)? {
            let row = cx.get_index(rows, i)?;
            let (ip, port) = (read(cx, row, "1")?, read(cx, row, "2")?);
            let ip = cx.to_rust_string(ip)?;
            let Some((ip, _)) = net::parse_ip(&ip) else {
                return Ok(Local::int32(BAD_TEXT));
            };
            let port = u16::try_from(uv::int(port)).ok().filter(|p| *p > 0);
            servers.push((ip, port.unwrap_or(PORT)).into());
        }
    }
    let is_set = shared(cx)?
        .lp
        .socks(|net| net.dns_set_servers(id, &servers));
    Ok(Local::int32(if is_set { 0 } else { PENDING }))
}

fn handle_set_local<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let id = channel_of(cx, d, this)?;
    let (mut v4, mut v6) = (None, None);
    for v in [args.get(0), args.get(1)] {
        if v.is_undefined() {
            continue;
        }
        let shown = cx.to_rust_string(v)?;
        let why = match net::parse_ip(&shown) {
            Some((IpAddr::V4(ip), _)) if v4.is_none() => {
                v4 = Some(ip);
                continue;
            }
            Some((IpAddr::V6(ip), _)) if v6.is_none() => {
                v6 = Some(ip);
                continue;
            }
            Some((IpAddr::V4(_), _)) => "Cannot specify two IPv4 addresses.",
            Some((IpAddr::V6(_), _)) => "Cannot specify two IPv6 addresses.",
            None => "Invalid IP address.",
        };
        let kind = ep9_vm::ErrorKind::TypeError;
        return Err(errors::throw_code(cx, kind, why, "ERR_INVALID_ARG_VALUE"));
    }
    shared(cx)?.lp.socks(|net| net.dns_set_local(id, v4, v6));
    Ok(Local::undefined())
}

fn handle_cancel<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let id = channel_of(cx, d, this)?;
    shared(cx)?.lp.socks(|net| net.dns_cancel(id));
    Ok(Local::undefined())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_question_has_a_function_of_the_module() {
        for row in &ROWS {
            let bound = BOUND.iter().find(|b| b.0 == row.method);
            let shown = format!("bound {}", row.binding);
            assert_eq!(bound.map(|b| b.1), Some(&*shown));
        }
        // (and `getServers` and `resolve`)
        assert_eq!(BOUND.len(), ROWS.len() + 2);
    }
}

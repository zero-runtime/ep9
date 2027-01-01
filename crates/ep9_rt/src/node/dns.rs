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
// Ported for ep9 from Node.js lib/dns.js and lib/internal/dns/{utils,promises}.js (v24.22.1).

//! `node:dns` and `node:dns/promises`: what asks the system for a name (`lib/dns.js`,
//! `lib/internal/dns/{utils,promises}.js` of node v24.22.1, MIT: `THIRD-PARTY-LICENSE`).
//!
//! ```text
//!  lookup(name, options, cb) ─► an address: cb in the next tick
//!                            └► a name ─► a thread: getaddrinfo ─► Task::Completion ─► finish ─► req.oncomplete ─► cb
//!  lookupService(ip, port, cb) ─► a thread: getnameinfo ─► the same way
//! ```
//!
//! At most 2 questions run at a time, each on a thread of `pool.rs`, as in libuv: a name server that does not answer
//! holds no timer, no socket and no packer of `node:zlib` up. A thread knows no JS value: its answer waits in
//! [`State`] under the id of the operation, and what the program gave waits in `K.cb`.
//!
//! Not built: the questions to a name server itself (`Resolver`, `resolve*`, `reverse`, `getServers`,
//! `setServers`). Their names are there, and a call throws.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};

use ep9_os::socket::{self, Family, NameError};
use ep9_vm::{
    Args, Cx, HostTable, HostTableFn, IntrinsicId, JsArray, JsObject, JsResult, Local, PropAttrs,
    PropertyDescriptor,
};

use super::buffer::check::old_kind;
use super::crypto::calls::own_name;
use super::crypto::data::Data;
use super::crypto::lists::words;
use super::errors::{self, host, validate};
use super::net::{self, call, call_m, define, port_of, read, text};
use super::{get, pool, shared, uv};
use crate::keep;

/// The record of this module among the modules: no id of a module.
const RECORD: &str = "ep9:dns";

/// The places of the record.
#[derive(Clone, Copy)]
#[repr(u64)]
enum It {
    Keep,
    /// The order of the addresses that `setDefaultResultOrder` set: a string.
    Order,
    /// The program got the warning about a name that is no name.
    Warned,
    /// The prototypes of the requests.
    InfoReq,
    NameReq,
    OnLookup,
    OnLookupAll,
    OnService,
    Finish,
    Resolver,
    Promises,
    GetOrder,
    SetOrder,
    SetServers,
    Last,
}

impl From<It> for u64 {
    fn from(i: It) -> u64 {
        i as u64
    }
}

/// An answer of a thread.
enum Answer {
    Addresses(Result<Vec<std::net::IpAddr>, NameError>),
    Name(Result<(String, String), NameError>),
}

type Place = Arc<Mutex<Option<Answer>>>;

/// The questions whose answers did not come yet, by the id of their operation.
#[derive(Default)]
pub(crate) struct State {
    waiting: RefCell<BTreeMap<u32, (Place, &'static str)>>,
}

impl State {
    /// The names of the requests that wait (`process.getActiveResourcesInfo`).
    pub(super) fn names(&self) -> Vec<&'static str> {
        self.waiting.borrow().values().map(|w| w.1).collect()
    }
}

const INFO_REQ: &str = "GetAddrInfoReqWrap";
const NAME_REQ: &str = "GetNameInfoReqWrap";

/// The codes of a name server: each value is the name with an `E` before it, but for `EOF`.
const CODES: &str = "NODATA FORMERR SERVFAIL NOTFOUND NOTIMP REFUSED BADQUERY BADNAME BADFAMILY BADRESP CONNREFUSED \
     TIMEOUT EOF FILE NOMEM DESTRUCTION BADSTR BADFLAGS NONAME BADHINTS NOTINITIALIZED LOADIPHLPAPI \
     ADDRGETNETWORKPARAMS CANCELLED";

/// The methods of the default `Resolver`: the name of the export, the name that the function shows, its length.
const BOUND: [(&str, &str, u32); 16] = [
    ("getServers", "bound getServers", 0),
    ("resolve", "bound resolve", 3),
    ("resolve4", "bound queryA", 2),
    ("resolve6", "bound queryAaaa", 2),
    ("resolveAny", "bound queryAny", 2),
    ("resolveCaa", "bound queryCaa", 2),
    ("resolveCname", "bound queryCname", 2),
    ("resolveMx", "bound queryMx", 2),
    ("resolveNaptr", "bound queryNaptr", 2),
    ("resolveNs", "bound queryNs", 2),
    ("resolvePtr", "bound queryPtr", 2),
    ("resolveSoa", "bound querySoa", 2),
    ("resolveSrv", "bound querySrv", 2),
    ("resolveTlsa", "bound queryTlsa", 2),
    ("resolveTxt", "bound queryTxt", 2),
    ("reverse", "bound getHostByAddr", 2),
];

/// The flags of `getaddrinfo` of this system: `AI_ADDRCONFIG`, `AI_ALL`, `AI_V4MAPPED`.
const FLAGS: [(&str, i32); 3] = if cfg!(target_os = "linux") {
    [("ADDRCONFIG", 32), ("ALL", 16), ("V4MAPPED", 8)]
} else {
    [("ADDRCONFIG", 1024), ("ALL", 256), ("V4MAPPED", 2048)]
};

/// The names that a program can import from `node:dns`.
pub(super) const NAMES: &[&str] = &[
    "lookup",
    "lookupService",
    "Resolver",
    "getDefaultResultOrder",
    "setDefaultResultOrder",
    "setServers",
    "ADDRCONFIG",
    "ALL",
    "V4MAPPED",
    "NODATA",
    "FORMERR",
    "SERVFAIL",
    "NOTFOUND",
    "NOTIMP",
    "REFUSED",
    "BADQUERY",
    "BADNAME",
    "BADFAMILY",
    "BADRESP",
    "CONNREFUSED",
    "TIMEOUT",
    "EOF",
    "FILE",
    "NOMEM",
    "DESTRUCTION",
    "BADSTR",
    "BADFLAGS",
    "NONAME",
    "BADHINTS",
    "NOTINITIALIZED",
    "LOADIPHLPAPI",
    "ADDRGETNETWORKPARAMS",
    "CANCELLED",
    "getServers",
    "resolve",
    "resolve4",
    "resolve6",
    "resolveAny",
    "resolveCaa",
    "resolveCname",
    "resolveMx",
    "resolveNaptr",
    "resolveNs",
    "resolvePtr",
    "resolveSoa",
    "resolveSrv",
    "resolveTlsa",
    "resolveTxt",
    "reverse",
    "promises",
];

/// The names of `node:dns/promises`: those of `node:dns` but for the flags and `promises`.
pub(super) const PROMISES_NAMES: &[&str] = &[
    "lookup",
    "lookupService",
    "Resolver",
    "getDefaultResultOrder",
    "setDefaultResultOrder",
    "setServers",
    "NODATA",
    "FORMERR",
    "SERVFAIL",
    "NOTFOUND",
    "NOTIMP",
    "REFUSED",
    "BADQUERY",
    "BADNAME",
    "BADFAMILY",
    "BADRESP",
    "CONNREFUSED",
    "TIMEOUT",
    "EOF",
    "FILE",
    "NOMEM",
    "DESTRUCTION",
    "BADSTR",
    "BADFLAGS",
    "NONAME",
    "BADHINTS",
    "NOTINITIALIZED",
    "LOADIPHLPAPI",
    "ADDRGETNETWORKPARAMS",
    "CANCELLED",
    "getServers",
    "resolve",
    "resolve4",
    "resolve6",
    "resolveAny",
    "resolveCaa",
    "resolveCname",
    "resolveMx",
    "resolveNaptr",
    "resolveNs",
    "resolvePtr",
    "resolveSoa",
    "resolveSrv",
    "resolveTlsa",
    "resolveTxt",
    "reverse",
];

old_kind! {
    lookup => lookup_steps;
    lookup_service => lookup_service_steps;
    get_order => get_order_steps;
    set_order => set_order_steps;
    promises_lookup => promises_lookup_steps;
    promises_service => promises_service_steps;
}

fn exports(t: &mut HostTable) {
    t.file("node:dns");
    let mut old = |name: &'static str, length, f| {
        t.method(name, length, f).attrs(PropAttrs::ALL).constructs();
    };
    old("lookup", 3, lookup);
    old("lookupService", 3, lookup_service);
    t.item("Resolver", It::Resolver as u32)
        .attrs(PropAttrs::ALL);
    let mut old = |name: &'static str, length, f| {
        t.method(name, length, f).attrs(PropAttrs::ALL).constructs();
    };
    old("getDefaultResultOrder", 0, get_order);
    old("setDefaultResultOrder", 1, set_order);
    t.method("setServers", 1, not_built)
        .named("defaultResolverSetServers")
        .attrs(PropAttrs::ALL)
        .constructs();
    for (name, n) in FLAGS {
        t.number(name, f64::from(n)).attrs(PropAttrs::ALL);
    }
    codes_and_bound(t, 3);
    t.getter("promises", get_promises).named("get").enumerable();
}

fn promises_exports(t: &mut HostTable) {
    t.file("node:internal/dns/promises");
    let mut old = |name: &'static str, length, f| {
        t.method(name, length, f).attrs(PropAttrs::ALL).constructs();
    };
    old("lookup", 2, promises_lookup);
    old("lookupService", 2, promises_service);
    for (name, i) in [
        ("Resolver", It::Resolver),
        ("getDefaultResultOrder", It::GetOrder),
        ("setDefaultResultOrder", It::SetOrder),
        ("setServers", It::SetServers),
    ] {
        t.item(name, i as u32).attrs(PropAttrs::ALL);
    }
    codes_and_bound(t, 2);
}

/// The codes, and the methods of the default resolver (`resolve` has the length `resolve_length`).
fn codes_and_bound(t: &mut HostTable, resolve_length: u32) {
    for (name, value) in words(CODES).zip(words(CODE_VALUES)) {
        t.text(name, value).attrs(PropAttrs::ALL);
    }
    for (name, shown, length) in BOUND {
        let length = if name == "resolve" {
            resolve_length
        } else {
            length
        };
        t.method(name, length, not_built)
            .named(shown)
            .attrs(PropAttrs::ALL);
    }
}

/// The values of [`CODES`], in their order.
const CODE_VALUES: &str = "ENODATA EFORMERR ESERVFAIL ENOTFOUND ENOTIMP EREFUSED EBADQUERY EBADNAME EBADFAMILY EBADRESP \
     ECONNREFUSED ETIMEOUT EOF EFILE ENOMEM EDESTRUCTION EBADSTR EBADFLAGS ENONAME EBADHINTS ENOTINITIALIZED \
     ELOADIPHLPAPI EADDRGETNETWORKPARAMS ECANCELLED";

/// Makes the exports of `node:dns`, or of `node:dns/promises`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, id: &str) -> JsResult<Local<'s>> {
    if id == "node:dns/promises" {
        // (not through the property `promises`: a program can have put its own there)
        get(cx, k, "node:dns")?;
        let d = keep::mods_get(cx, k, RECORD)?.and_then(Data::from);
        return match d {
            Some(d) => promises_of(cx, d),
            None => Err(errors::throw_not_built(cx, "node:dns/promises")),
        };
    }
    let d = Data::new::<{ It::Last as usize }>(cx);
    d.put(cx, It::Keep, k)?;
    let order = cx.key("verbatim").value();
    d.put(cx, It::Order, order)?;
    for (i, table) in [
        (It::InfoReq, info_req as HostTableFn),
        (It::NameReq, name_req),
        (It::Resolver, resolver),
    ] {
        let class = cx.new_host_class(table, d.value(), None)?;
        let v = match i {
            It::Resolver => class.into(),
            _ => read(cx, class.into(), "prototype")?,
        };
        d.put(cx, i, v)?;
    }
    let o = cx.new_object();
    cx.define_host_members(o, exports, d.value())?;
    let mark = cx.new_string("nodejs.util.promisify.args")?;
    let mark = cx.symbol_for(mark)?;
    for (name, parts) in [
        ("lookup", ["address", "family"]),
        ("lookupService", ["hostname", "service"]),
    ] {
        let parts = parts.map(|p| cx.key(p).value());
        let list = cx.create_array_from_list(&parts)?;
        if let Some(f) = read(cx, o.into(), name)?.as_object() {
            let fixed = PropertyDescriptor::data(list.into(), false, false, false);
            cx.define_property_or_throw(f, mark, fixed)?;
        }
    }
    for (i, name) in [
        (It::GetOrder, "getDefaultResultOrder"),
        (It::SetOrder, "setDefaultResultOrder"),
        (It::SetServers, "setServers"),
    ] {
        let f = read(cx, o.into(), name)?;
        d.put(cx, i, f)?;
    }
    for (i, f, name, length) in [
        (It::OnLookup, on_lookup as ep9_vm::HostFn, "onlookup", 2),
        (It::OnLookupAll, on_lookup_all, "onlookupall", 2),
        (It::OnService, on_service, "onlookupservice", 3),
        (It::Finish, finish, "", 0),
    ] {
        let f = cx.new_builtin_closure(f, name, length, d.value());
        d.put(cx, i, f)?;
    }
    keep::mods_set(cx, k, RECORD, d.value())?;
    Ok(o.into())
}

fn info_req(t: &mut HostTable) {
    t.file("node:dns");
    t.function_class(INFO_REQ, 0, request);
}

fn name_req(t: &mut HostTable) {
    t.file("node:dns");
    t.function_class(NAME_REQ, 0, request);
}

fn resolver(t: &mut HostTable) {
    t.file("node:dns");
    t.class("Resolver", 0, not_built);
}

fn request<'s>(
    _cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(this)
}

/// A function that has only its name.
fn not_built<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = own_name(cx, &args)?;
    let name = match &*name {
        "defaultResolverSetServers" => "setServers",
        name => BOUND.iter().find(|b| b.1 == name).map_or(name, |b| b.0),
    };
    Err(errors::throw_not_built(cx, &format!("dns.{name}")))
}

fn get_promises<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    promises_of(cx, d)
}

/// `dns.promises`: made once.
fn promises_of<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
    let made = d.item(cx, It::Promises);
    if made.is_object() {
        return Ok(made);
    }
    let o = cx.new_object();
    cx.define_host_members(o, promises_exports, d.value())?;
    d.put(cx, It::Promises, o)?;
    Ok(o.into())
}

// ---- the arguments --------------------------------------------------------------------------------------------------

/// How the addresses of a name are sorted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Verbatim,
    V4First,
    V6First,
}

const ORDERS: [&str; 3] = ["verbatim", "ipv4first", "ipv6first"];

/// The order with the name `v`; throws `ERR_INVALID_ARG_VALUE` for the argument `name`.
fn order_of<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<Order> {
    let allowed = ORDERS.map(|o| cx.key(o).value());
    for (order, one) in [Order::Verbatim, Order::V4First, Order::V6First]
        .into_iter()
        .zip(allowed)
    {
        if cx.is_strictly_equal(one, v) {
            return Ok(order);
        }
    }
    let allowed = cx.create_array_from_list(&allowed)?;
    validate::one_of(cx, v, name.into(), allowed)?;
    Ok(Order::Verbatim)
}

/// `validateOneOf(v, name, [0, 4, 6])`.
fn family_of<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<i32> {
    match v.as_number() {
        Some(4.0) => Ok(4),
        Some(6.0) => Ok(6),
        Some(0.0) => Ok(0),
        _ => {
            let allowed = [0, 4, 6].map(Local::int32);
            let allowed = cx.create_array_from_list(&allowed)?;
            validate::one_of(cx, v, name.into(), allowed)?;
            Ok(0)
        }
    }
}

/// What a lookup asks for.
#[derive(Clone, Copy)]
struct Ask {
    hints: i32,
    family: i32,
    all: bool,
    order: Order,
}

impl Ask {
    fn new<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Ask> {
        let order = d.item(cx, It::Order);
        Ok(Ask {
            hints: 0,
            family: 0,
            all: false,
            order: order_of(cx, order, "order")?,
        })
    }

    /// Reads the options object `o` (or null, or undefined).
    fn read<'s>(&mut self, cx: &mut Cx<'s>, o: Local<'s>, with_names: bool) -> JsResult<()> {
        if o.is_undefined_or_null() {
            return Ok(());
        }
        let hints = read(cx, o, "hints")?;
        if !hints.is_undefined_or_null() {
            let n = validate::number(cx, hints, "options.hints".into(), None, None)?;
            let bits = cx.to_uint32(Local::number(n))?;
            let known = FLAGS.iter().fold(0, |all, f| all | f.1);
            if bits & !known.cast_unsigned() != 0 {
                let shown = Local::number(f64::from(bits));
                let why = "is invalid".into();
                return Err(errors::invalid_arg_value(cx, &"hints".into(), shown, &why));
            }
            self.hints = bits.cast_signed();
        }
        let family = read(cx, o, "family")?;
        if !family.is_undefined_or_null() {
            let named = match family.as_string() {
                Some(s) if with_names => match &*cx.to_rust_string(s)? {
                    "IPv4" => Some(4),
                    "IPv6" => Some(6),
                    _ => None,
                },
                _ => None,
            };
            self.family = match named {
                Some(family) => family,
                None => family_of(cx, family, "options.family")?,
            };
        }
        let all = read(cx, o, "all")?;
        if !all.is_undefined_or_null() {
            validate::boolean(cx, all, "options.all".into())?;
            self.all = all.as_bool() == Some(true);
        }
        let verbatim = read(cx, o, "verbatim")?;
        if !verbatim.is_undefined_or_null() {
            validate::boolean(cx, verbatim, "options.verbatim".into())?;
            self.order = match verbatim.as_bool() {
                Some(true) => Order::Verbatim,
                _ => Order::V4First,
            };
        }
        let order = read(cx, o, "order")?;
        if !order.is_undefined_or_null() {
            self.order = order_of(cx, order, "options.order")?;
        }
        Ok(())
    }
}

/// `if (hostname) validateStringWithoutNullBytes(hostname, 'hostname')`: is there a name?
fn check_name<'s>(cx: &mut Cx<'s>, name: Local<'s>) -> JsResult<bool> {
    if !cx.to_boolean(name) {
        return Ok(false);
    }
    validate::string(cx, name, "hostname".into())?;
    if cx.to_rust_string(name)?.contains('\0') {
        let why = "must be a string without null bytes".into();
        return Err(errors::invalid_arg_value(
            cx,
            &"hostname".into(),
            name,
            &why,
        ));
    }
    Ok(true)
}

/// The warning for a name that is no name: once.
fn warn<'s>(cx: &mut Cx<'s>, d: Data<'s>, name: Local<'s>) -> JsResult<()> {
    if d.item(cx, It::Warned).as_bool() == Some(true) {
        return Ok(());
    }
    let shown = cx.to_rust_string(name)?;
    let line = format!(
        "The provided hostname \"{shown}\" is not a valid hostname, and is supported in the dns module solely for \
         compatibility."
    );
    let k = d.object(cx, It::Keep)?;
    let process = get(cx, k, "node:process")?;
    let line = text(cx, &line)?;
    let kind = cx.key("DeprecationWarning").value();
    let code = cx.key("DEP0118").value();
    call_m(cx, process, "emitWarning", &[line, kind, code])?;
    d.put(cx, It::Warned, Local::boolean(true))
}

/// `process.nextTick(..)`.
fn tick<'s>(cx: &mut Cx<'s>, d: Data<'s>, args: &[Local<'s>]) -> JsResult<()> {
    let k = d.object(cx, It::Keep)?;
    let process = get(cx, k, "node:process")?;
    call_m(cx, process, "nextTick", args)?;
    Ok(())
}

/// `{ address, family }`.
fn entry<'s>(cx: &mut Cx<'s>, address: Local<'s>, family: i32) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    define(cx, o, "address", address)?;
    define(cx, o, "family", Local::int32(family))?;
    Ok(o.into())
}

/// `[{ address, family }]`.
fn entries<'s>(cx: &mut Cx<'s>, address: Local<'s>, family: i32) -> JsResult<Local<'s>> {
    let one = entry(cx, address, family)?;
    Ok(cx.create_array_from_list(&[one])?.into())
}

// ---- lookup ------------------------------------------------------------------------------------------------------------

/// `dns.lookup(hostname, options, callback)`.
fn lookup_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (name, options, mut callback) = (args.get(0), args.get(1), args.get(2));
    let mut ask = Ask::new(cx, d)?;
    let is_named = check_name(cx, name)?;
    if options.is_callable() {
        callback = options;
    } else if options.is_number() {
        validate::function(cx, callback, "callback".into())?;
        ask.family = family_of(cx, options, "family")?;
    } else if !options.is_undefined() && !options.is_null() && !options.is_object() {
        let f = if args.len() == 2 { options } else { callback };
        validate::function(cx, f, "callback".into())?;
        return Err(bad_options(cx, options));
    } else {
        validate::function(cx, callback, "callback".into())?;
        ask.read(cx, options, true)?;
    }
    let null = Local::null();
    if !is_named {
        warn(cx, d, name)?;
        if ask.all {
            let none = cx.new_array();
            tick(cx, d, &[callback, null, none.into()])?;
        } else {
            let family = Local::int32(if ask.family == 6 { 6 } else { 4 });
            tick(cx, d, &[callback, null, null, family])?;
        }
        return Ok(cx.new_object().into());
    }
    let version = net::version_of(cx, name)?;
    if version != 0 {
        if ask.all {
            let list = entries(cx, name, version)?;
            tick(cx, d, &[callback, null, list])?;
        } else {
            tick(cx, d, &[callback, null, name, Local::int32(version)])?;
        }
        return Ok(cx.new_object().into());
    }
    let proto = d.item(cx, It::InfoReq);
    let req = cx.new_object_with_proto(proto);
    define(cx, req, "callback", callback)?;
    define(cx, req, "family", Local::int32(ask.family))?;
    define(cx, req, "hostname", name)?;
    let done = if ask.all {
        It::OnLookupAll
    } else {
        It::OnLookup
    };
    let done = d.item(cx, done);
    define(cx, req, "oncomplete", done)?;
    let errno = ask_addresses(cx, d, req.into(), name, ask)?;
    if errno != 0 {
        let e = host::dns_error(cx, errno, "getaddrinfo", name)?;
        tick(cx, d, &[callback, e])?;
        return Ok(cx.new_object().into());
    }
    Ok(req.into())
}

fn bad_options<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> ep9_vm::Throw {
    let want = ["integer".into(), "object".into()];
    errors::invalid_arg_type(cx, &"options".into(), &want, options)
}

/// `onlookup(err, addresses)`, with the request as `this`.
fn on_lookup<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let callback = read(cx, this, "callback")?;
    if let Some(e) = failed(cx, this, args.get(0), "getaddrinfo")? {
        return cx.call(callback, this, &[e]);
    }
    let (address, family) = first_of(cx, this, args.get(1))?;
    cx.call(
        callback,
        this,
        &[Local::null(), address, Local::int32(family)],
    )
}

/// `onlookupall(err, addresses)`.
fn on_lookup_all<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let callback = read(cx, this, "callback")?;
    if let Some(e) = failed(cx, this, args.get(0), "getaddrinfo")? {
        return cx.call(callback, this, &[e]);
    }
    let all = with_families(cx, this, args.get(1))?;
    cx.call(callback, this, &[Local::null(), all])
}

/// `onlookupservice(err, hostname, service)`.
fn on_service<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let callback = read(cx, this, "callback")?;
    if let Some(e) = failed(cx, this, args.get(0), "getnameinfo")? {
        return cx.call(callback, this, &[e]);
    }
    cx.call(callback, this, &[Local::null(), args.get(1), args.get(2)])
}

/// The error of the request `req`, if its status is one.
fn failed<'s>(
    cx: &mut Cx<'s>,
    req: Local<'s>,
    status: Local<'s>,
    syscall: &str,
) -> JsResult<Option<Local<'s>>> {
    if !cx.to_boolean(status) {
        return Ok(None);
    }
    let name = read(cx, req, "hostname")?;
    host::dns_error(cx, uv::int(status), syscall, name).map(Some)
}

/// The first of `addresses`, and its family.
fn first_of<'s>(
    cx: &mut Cx<'s>,
    req: Local<'s>,
    addresses: Local<'s>,
) -> JsResult<(Local<'s>, i32)> {
    let address = match addresses.as_object() {
        Some(list) => cx.get_index(list, 0)?,
        None => Local::undefined(),
    };
    let family = read(cx, req, "family")?;
    let family = match uv::int(family) {
        0 => net::version_of(cx, address)?,
        family => family,
    };
    Ok((address, family))
}

/// `{ address, family }` for each of `addresses`.
fn with_families<'s>(cx: &mut Cx<'s>, req: Local<'s>, addresses: Local<'s>) -> JsResult<Local<'s>> {
    let family = read(cx, req, "family")?;
    let family = uv::int(family);
    let out = cx.new_array();
    let Some(list) = addresses.as_object() else {
        return Ok(out.into());
    };
    let count = read(cx, addresses, "length")?;
    for i in 0..cx.to_length(count)? {
        let address = cx.get_index(list, i)?;
        let family = match family {
            0 => net::version_of(cx, address)?,
            family => family,
        };
        let one = entry(cx, address, family)?;
        cx.create_data_property_index_or_throw(out, i, one)?;
    }
    Ok(out.into())
}

// ---- lookupService -----------------------------------------------------------------------------------------------------

/// The checks of `lookupService` for its first two arguments: the port.
fn check_service<'s>(cx: &mut Cx<'s>, address: Local<'s>, port: Local<'s>) -> JsResult<u16> {
    validate::string(cx, address, "address".into())?;
    if net::version_of(cx, address)? == 0 {
        let why = "is invalid".into();
        return Err(errors::invalid_arg_value(
            cx,
            &"address".into(),
            address,
            &why,
        ));
    }
    port_of(cx, port, "Port")
}

fn lookup_service_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if args.len() != 3 {
        return Err(errors::missing_args(cx, &["address", "port", "callback"]));
    }
    let (address, callback) = (args.get(0), args.get(2));
    let port = check_service(cx, address, args.get(1))?;
    validate::function(cx, callback, "callback".into())?;
    let proto = d.item(cx, It::NameReq);
    let req = cx.new_object_with_proto(proto);
    define(cx, req, "callback", callback)?;
    define(cx, req, "hostname", address)?;
    define(cx, req, "port", Local::int32(i32::from(port)))?;
    let done = d.item(cx, It::OnService);
    define(cx, req, "oncomplete", done)?;
    ask_name(cx, d, req.into(), address, port)?;
    Ok(req.into())
}

// ---- the order ------------------------------------------------------------------------------------------------------------

fn get_order_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    Ok(d.item(cx, It::Order))
}

fn set_order_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    order_of(cx, args.get(0), "dnsOrder")?;
    d.put(cx, It::Order, args.get(0))?;
    Ok(Local::undefined())
}

// ---- promises ---------------------------------------------------------------------------------------------------------------

fn promises_lookup_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (name, options) = (args.get(0), args.get(1));
    let mut ask = Ask::new(cx, d)?;
    let is_named = check_name(cx, name)?;
    if options.is_number() {
        ask.family = family_of(cx, options, "family")?;
    } else if options.is_callable()
        || !options.is_undefined() && !options.is_null() && !options.is_object()
    {
        return Err(bad_options(cx, options));
    } else {
        ask.read(cx, options, false)?;
    }
    let class = cx.intrinsic(IntrinsicId::Promise);
    let promise = cx.new_promise_capability(class)?;
    let resolve = promise.resolve;
    if !is_named {
        warn(cx, d, name)?;
        let v = match ask.all {
            true => cx.new_array().into(),
            false => entry(cx, Local::null(), if ask.family == 6 { 6 } else { 4 })?,
        };
        call(cx, resolve, &[v])?;
        return Ok(promise.promise.into());
    }
    let version = net::version_of(cx, name)?;
    if version != 0 {
        let v = match ask.all {
            true => entries(cx, name, version)?,
            false => entry(cx, name, version)?,
        };
        call(cx, resolve, &[v])?;
        return Ok(promise.promise.into());
    }
    // (no program sees this request)
    let req = cx.new_object_with_proto(Local::null());
    define(cx, req, "family", Local::int32(ask.family))?;
    define(cx, req, "hostname", name)?;
    define(cx, req, "all", Local::boolean(ask.all))?;
    define(cx, req, "resolve", resolve)?;
    let reject = promise.reject;
    define(cx, req, "reject", reject)?;
    let errno = ask_addresses(cx, d, req.into(), name, ask)?;
    if errno != 0 {
        let e = host::dns_error(cx, errno, "getaddrinfo", name)?;
        call(cx, reject, &[e])?;
    }
    Ok(promise.promise.into())
}

fn promises_service_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if args.len() != 2 {
        return Err(errors::missing_args(cx, &["address", "port"]));
    }
    let address = args.get(0);
    let port = check_service(cx, address, args.get(1))?;
    let class = cx.intrinsic(IntrinsicId::Promise);
    let promise = cx.new_promise_capability(class)?;
    let req = cx.new_object_with_proto(Local::null());
    define(cx, req, "resolve", promise.resolve)?;
    define(cx, req, "reject", promise.reject)?;
    ask_name(cx, d, req.into(), address, port)?;
    Ok(promise.promise.into())
}

/// The answer for the promise of the request `req`: `v` has the addresses, or the name and the service.
fn settle<'s>(
    cx: &mut Cx<'s>,
    req: Local<'s>,
    status: Local<'s>,
    v: [Local<'s>; 2],
) -> JsResult<()> {
    let [first, service] = v;
    let is_name = service.is_string();
    // (node: the error of `lookupService` has no host name here)
    let syscall = match read(cx, req, "family")?.is_undefined() {
        true => "getnameinfo",
        false => "getaddrinfo",
    };
    if let Some(e) = failed(cx, req, status, syscall)? {
        let reject = read(cx, req, "reject")?;
        call(cx, reject, &[e])?;
        return Ok(());
    }
    let v = if is_name {
        let o = cx.new_object();
        define(cx, o, "hostname", first)?;
        define(cx, o, "service", service)?;
        o.into()
    } else if read(cx, req, "all")?.as_bool() == Some(true) {
        with_families(cx, req, first)?
    } else {
        let (address, family) = first_of(cx, req, first)?;
        entry(cx, address, family)?
    };
    let resolve = read(cx, req, "resolve")?;
    call(cx, resolve, &[v])?;
    Ok(())
}

// ---- questions and answers ---------------------------------------------------------------------------------------------------

/// `cares.getaddrinfo(req, name, ..)`: 0, or the number of the error of a name that no system can look up.
fn ask_addresses<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    req: Local<'s>,
    name: Local<'s>,
    ask: Ask,
) -> JsResult<i32> {
    let name = cx.to_rust_string(name)?;
    let name = match name.is_ascii() {
        true => name,
        false => crate::web::domain_to_ascii(&name),
    };
    // (`uv__idna_toascii` has 256 bytes for it)
    if name.is_empty() || name.len() > 255 {
        return Ok(net::errno("EINVAL"));
    }
    let family = match ask.family {
        4 => Family::V4,
        6 => Family::V6,
        _ => Family::Any,
    };
    let (flags, order) = (ask.hints, ask.order);
    start(cx, d, req, INFO_REQ, move || {
        let mut found = socket::lookup(&name, family, flags);
        if let Ok(list) = &mut found {
            match order {
                Order::Verbatim => {}
                Order::V4First => list.sort_by_key(|ip| !ip.is_ipv4()),
                Order::V6First => list.sort_by_key(|ip| !ip.is_ipv6()),
            }
        }
        Answer::Addresses(found)
    })?;
    Ok(0)
}

/// `cares.getnameinfo(req, address, port)`.
fn ask_name<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    req: Local<'s>,
    address: Local<'s>,
    port: u16,
) -> JsResult<()> {
    let shown = cx.to_rust_string(address)?;
    let Some(to) = net::socket_address(&shown, port) else {
        let e = host::dns_error(cx, net::errno("EINVAL"), "getnameinfo", address)?;
        return Err(cx.throw(e));
    };
    let to: SocketAddr = to;
    start(cx, d, req, NAME_REQ, move || {
        Answer::Name(socket::name_of(&to))
    })
}

/// Gives the question `f` of the request `req` to a thread.
fn start<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    req: Local<'s>,
    kind: &'static str,
    f: impl FnOnce() -> Answer + Send + 'static,
) -> JsResult<()> {
    let rt = shared(cx)?;
    let k = d.object(cx, It::Keep)?;
    let id = rt.lp.next_id();
    let kept: Local<'s, JsArray> = cx.new_record(&[Local::number(f64::from(id)), req]);
    let finish = d.item(cx, It::Finish);
    let entry = cx.new_record(&[finish, kept.into()]);
    keep::store(cx, k, id, kind, entry)?;
    let place = Place::default();
    rt.dns
        .waiting
        .borrow_mut()
        .insert(id, (Arc::clone(&place), kind));
    rt.lp.begin_op(id);
    let waker = rt.lp.waker();
    pool::run_slow(Box::new(move || {
        let answer = f();
        *place.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer);
        waker.post(crate::loop_::Task::Completion {
            op: id,
            result: Ok(0),
        });
    }));
    Ok(())
}

/// The answer for the entry `args.get(0)` came. With `args.get(1)` the program ends: nobody gets it.
fn finish<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let is_end = args.get(1).as_bool() == Some(true);
    let Some(kept) = args.get(0).as_array().filter(|_| !is_end) else {
        return Ok(none);
    };
    let id = cx.dense_element(kept, 0).unwrap_or(none);
    let req = cx.dense_element(kept, 1).unwrap_or(none);
    let id = cx.to_uint32(id)?;
    let waited = shared(cx)?.dns.waiting.borrow_mut().remove(&id);
    let answer =
        waited.and_then(|(place, _)| place.lock().unwrap_or_else(PoisonError::into_inner).take());
    let null = Local::null();
    let (status, values) = match answer {
        None => return Ok(none),
        Some(Answer::Addresses(Ok(found))) => {
            let list = cx.new_array();
            for (i, ip) in (0..).zip(&found) {
                let shown = text(cx, &net::text_of_ip(ip))?;
                cx.create_data_property_index_or_throw(list, i, shown)?;
            }
            let status = if found.is_empty() {
                net::errno("EAI_NODATA")
            } else {
                0
            };
            (status, [list.into(), none])
        }
        Some(Answer::Name(Ok((name, service)))) => {
            let (name, service) = (text(cx, &name)?, text(cx, &service)?);
            (0, [name, service])
        }
        Some(Answer::Addresses(Err(e)) | Answer::Name(Err(e))) => (errno_of(&e), [null, none]),
    };
    let status = Local::int32(status);
    let done = read(cx, req, "oncomplete")?;
    if done.is_callable() {
        let [first, second] = values;
        cx.call(done, req, &[status, first, second])?;
    } else {
        settle(cx, req, status, values)?;
    }
    Ok(none)
}

/// The number of node for an error of the name service.
fn errno_of(e: &NameError) -> i32 {
    match e {
        NameError::Code(code) => net::errno(code),
        NameError::Io(e) => uv::of(e).1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_agree() {
        assert_eq!(words(CODES).count(), 24);
        for (name, value) in words(CODES).zip(words(CODE_VALUES)) {
            let is_right = value == name && name == "EOF" || value.strip_prefix('E') == Some(name);
            assert!(is_right, "{name} {value}");
        }
        assert_eq!(words(CODES).count(), words(CODE_VALUES).count());
        let mut all: Vec<&str> = NAMES.to_vec();
        all.retain(|n| *n != "promises" && FLAGS.iter().all(|f| f.0 != *n));
        assert_eq!(all, PROMISES_NAMES);
        let (codes, bound): (Vec<&str>, Vec<&str>) =
            (words(CODES).collect(), BOUND.iter().map(|b| b.0).collect());
        assert_eq!(PROMISES_NAMES.get(6..), Some(&*[codes, bound].concat()));
    }
}

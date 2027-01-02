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
// Ported for ep9 from Node.js lib/internal/net.js, lib/internal/socketaddress.js and src/node_sockaddr.cc (v24.22.1).

//! Addresses: `net.isIP` and its two friends, the text of an address as libuv writes it, and the class
//! `SocketAddress` (`lib/internal/net.js`, `lib/internal/socketaddress.js`, `src/node_sockaddr.cc`).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};

use ep9_vm::{Args, Cx, HostTable, JsArray, JsObject, JsResult, JsStr, Local};

use super::super::crypto::checks;
use super::super::errors::{self, validate};
use super::super::event_target::{INSPECT, event};
use super::{It, N, child_class, define, port_of, read, text};

// ---- text and address -----------------------------------------------------------------------------------------

/// The IPv6 address of `text`, which has no zone.
fn v6_of(text: &str) -> Option<Ipv6Addr> {
    text.parse().ok()
}

/// 4, 6 or 0: `net.isIP(text)`. A zone (`fe80::1%eth0`) belongs to an IPv6 address.
pub(in crate::node) fn ip_version(text: &str) -> i32 {
    let bytes = text.as_bytes();
    if !bytes.contains(&b':') {
        return if text.parse::<Ipv4Addr>().is_ok() {
            4
        } else {
            0
        };
    }
    let (address, zone) = match text.split_once('%') {
        Some((address, zone)) => (address, Some(zone)),
        None => (text, None),
    };
    let is_fit = |zone: &str| {
        let fits = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b':');
        !zone.is_empty() && zone.bytes().all(fits)
    };
    if zone.is_none_or(is_fit) && v6_of(address).is_some() {
        6
    } else {
        0
    }
}

/// The address of `text` and its scope: `uv_ip4_addr`, `uv_ip6_addr`.
#[inline]
pub(in crate::node) fn parse_ip(text: &str) -> Option<(IpAddr, u32)> {
    match parse_whole(text) {
        None => parse_start(text),
        found => found,
    }
}

/// As a text of C it ends at a zero byte. Hardly one has it, so [`parse_ip`] tries the whole text first.
#[cold]
#[inline(never)]
fn parse_start(text: &str) -> Option<(IpAddr, u32)> {
    parse_whole(text.split_once('\0')?.0)
}

#[inline(always)]
fn parse_whole(text: &str) -> Option<(IpAddr, u32)> {
    if let Ok(v4) = text.parse::<Ipv4Addr>() {
        return Some((IpAddr::V4(v4), 0));
    }
    let (address, zone) = match text.split_once('%') {
        Some((address, zone)) => (address, zone),
        None => (text, ""),
    };
    let ip = v6_of(address)?;
    #[cfg(unix)]
    let scope = match zone {
        "" => 0,
        zone => ep9_os::socket::interface_index(zone.split('\0').next().unwrap_or_default()),
    };
    #[cfg(windows)]
    let scope = zone.parse().unwrap_or(0);
    Some((IpAddr::V6(ip), scope))
}

pub(in crate::node) fn with_port(ip: IpAddr, scope: u32, port: u16) -> SocketAddr {
    match ip {
        IpAddr::V4(_) => SocketAddr::new(ip, port),
        IpAddr::V6(ip) => SocketAddr::V6(SocketAddrV6::new(ip, port, 0, scope)),
    }
}

/// The text of `ip` as `uv_inet_ntop` makes it.
pub(in crate::node) fn text_of_ip(ip: &IpAddr) -> String {
    if let IpAddr::V6(v6) = ip
        && let [0, 0, 0, 0, 0, 0, high, low] = v6.segments()
        && high != 0
    {
        // (an address of the old form "IPv4-compatible": Rust shows only ::ffff:a.b.c.d in that way)
        let [a, b, c, d] = ((u32::from(high) << 16) | u32::from(low)).to_be_bytes();
        return format!("::{a}.{b}.{c}.{d}");
    }
    ip.to_string()
}

/// The text of the address of `addr`: that of a link has the name of its interface.
pub(in crate::node) fn text_of(addr: &SocketAddr) -> String {
    let mut text = text_of_ip(&addr.ip());
    if let SocketAddr::V6(v6) = addr
        && v6.scope_id() > 0
        && v6
            .ip()
            .segments()
            .first()
            .is_some_and(|s| s & 0xffc0 == 0xfe80)
    {
        #[cfg(unix)]
        if let Some(name) = ep9_os::socket::interface_name(v6.scope_id()) {
            let _ = write!(text, "%{name}");
        }
        #[cfg(windows)]
        let _ = write!(text, "%{}", v6.scope_id());
    }
    text
}

/// Runs `f` on the text of `v` if it can be that of an address: short, with one byte for each character.
fn with_short<'s, R: Default>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    f: impl FnOnce(&str) -> R,
) -> JsResult<R> {
    let s = match v.as_string() {
        Some(s) => s,
        None => cx.to_string(v)?,
    };
    let flat = cx.flatten(s)?;
    Ok(match cx.string_units(flat) {
        JsStr::Latin1(units) => std::str::from_utf8(units).map(f).unwrap_or_default(),
        JsStr::Utf16(_) => R::default(),
    })
}

/// 4, 6 or 0 for any value: `isIP(v)`.
pub(in crate::node) fn version_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<i32> {
    if v.is_string() {
        return with_short(cx, v, ip_version);
    }
    // Node asks `isIPv4`, then `isIPv6`, and each makes a text of the value: a program can see both.
    match with_short(cx, v, |s| s.parse::<Ipv4Addr>().is_ok())? {
        true => Ok(4),
        false => Ok(match with_short(cx, v, ip_version)? {
            6 => 6,
            _ => 0,
        }),
    }
}

pub(super) fn is_ipv4<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let is = with_short(cx, args.get(0), |s| s.parse::<Ipv4Addr>().is_ok())?;
    checks::old_kind(cx, nt, Local::boolean(is))
}

pub(super) fn is_ipv6<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let is = with_short(cx, args.get(0), ip_version)? == 6;
    checks::old_kind(cx, nt, Local::boolean(is))
}

pub(super) fn is_ip<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let version = version_of(cx, args.get(0))?;
    checks::old_kind(cx, nt, Local::int32(version))
}

// ---- class SocketAddress ------------------------------------------------------------------------------------------

/// The items of the private record of a `SocketAddress`: its text, its port, is it IPv6?, its flow label, and
/// the 4 words of its address (that of an IPv4 address is the one that IPv6 has for it).
const TEXT: u64 = 0;
const PORT: u64 = 1;
const IS_V6: u64 = 2;
const FLOW: u64 = 3;
const WORDS: u64 = 4;

fn table(t: &mut HostTable) {
    t.file("node:internal/socketaddress");
    t.class("SocketAddress", 0, construct);
    t.getter("address", get_address);
    t.getter("port", get_port);
    t.getter("family", get_family);
    t.getter("flowlabel", get_flow);
    t.method(INSPECT, 2, inspect);
    t.method("toJSON", 0, to_json);
    t.on_class();
    t.method("isSocketAddress", 1, is_socket_address);
    t.method("parse", 1, parse);
}

pub(super) fn class<'s>(cx: &mut Cx<'s>, n: N<'s>) -> JsResult<Local<'s>> {
    let made = n.item(cx, It::SocketAddress);
    if !made.is_undefined() {
        return Ok(made);
    }
    let class = child_class(cx, n, table, None)?;
    n.put(cx, It::SocketAddress, class)?;
    Ok(class.into())
}

/// `net.SocketAddress`.
pub(super) fn get_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    class(cx, n)
}

/// The private record of the `SocketAddress` `v`.
fn record<'s>(cx: &mut Cx<'s>, n: N<'s>, v: Local<'s>) -> JsResult<Option<Local<'s, JsArray>>> {
    if !v.is_object() {
        return Ok(None);
    }
    let key = n.key(cx, It::PAddress)?;
    Ok(cx.private_get(v, key).and_then(|v| v.as_array()))
}

/// The address and its family as [`super::blocklist`] takes them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Plain {
    pub(super) bytes: [u8; 16],
    pub(super) is_v6: bool,
}

impl Plain {
    pub(super) fn of(ip: &IpAddr) -> Plain {
        match ip {
            IpAddr::V4(v4) => Plain {
                bytes: v4.to_ipv6_mapped().octets(),
                is_v6: false,
            },
            IpAddr::V6(v6) => Plain {
                bytes: v6.octets(),
                is_v6: true,
            },
        }
    }

    /// The address again.
    pub(super) fn ip(&self) -> IpAddr {
        let v6 = Ipv6Addr::from(self.bytes);
        match v6.to_ipv4_mapped() {
            Some(v4) if !self.is_v6 => IpAddr::V4(v4),
            _ => IpAddr::V6(v6),
        }
    }
}

/// The address of the `SocketAddress` `v`; `None` for another value.
pub(super) fn plain_of<'s>(cx: &mut Cx<'s>, n: N<'s>, v: Local<'s>) -> JsResult<Option<Plain>> {
    let Some(list) = record(cx, n, v)? else {
        return Ok(None);
    };
    let mut bytes = [0; 16];
    for (i, word) in (WORDS..).zip(bytes.as_chunks_mut::<4>().0) {
        let v = cx.dense_element(list, i).and_then(|v| v.as_int32());
        *word = v.unwrap_or(0).to_be_bytes();
    }
    let is_v6 = cx.dense_element(list, IS_V6).and_then(|v| v.as_bool());
    Ok(Some(Plain {
        bytes,
        is_v6: is_v6 == Some(true),
    }))
}

/// Extracts `(ip, port, flowlabel)` from a `SocketAddress` for `structuredClone` / `postMessage`.
pub(super) fn to_clone<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    v: Local<'s>,
) -> JsResult<Option<(IpAddr, u16, u32)>> {
    let Some(list) = record(cx, n, v)? else {
        return Ok(None);
    };
    let Some(plain) = plain_of(cx, n, v)? else {
        return Ok(None);
    };
    let port = cx
        .dense_element(list, PORT)
        .and_then(|v| v.as_int32())
        .unwrap_or(0) as u16;
    let flow = cx
        .dense_element(list, FLOW)
        .and_then(|v| v.as_number())
        .unwrap_or(0.0) as u32;
    Ok(Some((plain.ip(), port, flow)))
}

/// Rebuilds a `SocketAddress` instance from cloned fields.
pub(super) fn from_clone<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    ip: &IpAddr,
    port: u16,
    flow: u32,
) -> JsResult<Local<'s>> {
    let ctor = class(cx, n)?;
    let ctor_obj = cx.to_object(ctor)?;
    let proto = cx.get(ctor_obj, "prototype")?;
    let obj = cx.new_object_with_proto(proto);
    put_record(cx, n, obj, ip, port, flow)?;
    Ok(obj.into())
}

/// `validateString(family); validate options.family`: is it IPv6?
fn is_v6_family<'s>(cx: &mut Cx<'s>, given: Local<'s>, family: Local<'s>) -> JsResult<bool> {
    if let Some(s) = family.as_string() {
        match &*cx.to_rust_string(s)?.to_ascii_lowercase() {
            "ipv4" => return Ok(false),
            "ipv6" => return Ok(true),
            _ => {}
        }
    }
    Err(errors::invalid_arg_value(
        cx,
        &"options.family".into(),
        given,
        &"is invalid".into(),
    ))
}

/// The address of `(address, family)`: the errors of `new SocketAddress({ address, family })`.
pub(super) fn plain_from<'s>(
    cx: &mut Cx<'s>,
    address: Local<'s>,
    family: Local<'s>,
) -> JsResult<Plain> {
    let v6 = is_v6_family(cx, family, family)?;
    match parse_family(cx, address, v6)? {
        Some((ip, _)) => Ok(Plain::of(&ip)),
        None => Err(bad_address(cx)),
    }
}

/// The address of the string `v` if it is one of the family.
pub(super) fn parse_family<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    v6: bool,
) -> JsResult<Option<(IpAddr, u32)>> {
    match with_short(cx, v, parse_ip)? {
        None => parse_letters(cx, v, v6),
        found => Ok(found.filter(|(ip, _)| ip.is_ipv6() == v6)),
    }
}

/// Letters that no address has can stand where nobody reads: behind a zero byte, or in the name of an interface.
#[cold]
#[inline(never)]
fn parse_letters<'s>(cx: &mut Cx<'s>, v: Local<'s>, v6: bool) -> JsResult<Option<(IpAddr, u32)>> {
    let text = cx.to_rust_string(v)?;
    Ok(parse_ip(&text).filter(|(ip, _)| ip.is_ipv6() == v6))
}

fn bad_address(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    let kind = ep9_vm::ErrorKind::Error;
    errors::throw_code(cx, kind, "Invalid socket address", "ERR_INVALID_ADDRESS")
}

/// `new SocketAddress(options)`.
fn construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = nt.as_object() else {
        return Err(
            cx.throw_type_error("Class constructor SocketAddress cannot be invoked without 'new'")
        );
    };
    let n = N::of(cx, &args)?;
    let this = cx.ordinary_create_from_constructor(target, ep9_vm::IntrinsicId::ObjectPrototype)?;
    let options = args.get(0);
    let none = Local::undefined();
    let mut fields = [none; 4];
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
        for (to, name) in fields
            .iter_mut()
            .zip(["family", "address", "port", "flowlabel"])
        {
            *to = read(cx, options, name)?;
        }
    }
    let [family, address, port, flow] = fields;
    let v6 = !family.is_undefined() && is_v6_family(cx, family, family)?;
    if !address.is_undefined() {
        validate::string(cx, address, "options.address".into())?;
    }
    let (port, flow) = check_rest(cx, port, flow)?;
    let ip = if address.is_undefined() {
        // (node compares the family before it makes it lower case: "IPv4" has the address "::", which is none)
        let is_v4 = match family.as_string() {
            Some(s) => cx.to_rust_string(s)? == "ipv4",
            None => true,
        };
        let ip = match is_v4 {
            true => IpAddr::V4(Ipv4Addr::LOCALHOST),
            false => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        };
        Some(ip).filter(|ip| ip.is_ipv6() == v6)
    } else {
        parse_family(cx, address, v6)?.map(|(ip, _)| ip)
    };
    let Some(ip) = ip else {
        return Err(bad_address(cx));
    };
    put_record(cx, n, this, &ip, port, flow)?;
    Ok(this.into())
}

/// The port and the flow label of the options.
fn check_rest<'s>(cx: &mut Cx<'s>, port: Local<'s>, flow: Local<'s>) -> JsResult<(u16, u32)> {
    let port = match port.is_undefined() {
        true => 0,
        false => port_of(cx, port, "options.port")?,
    };
    let flow = match flow.is_undefined() {
        true => 0.0,
        false => validate::integer(cx, flow, "options.flowlabel".into(), validate::UINT32)?,
    };
    Ok((port, flow as u32))
}

fn put_record<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    this: Local<'s, JsObject>,
    ip: &IpAddr,
    port: u16,
    flow: u32,
) -> JsResult<()> {
    let plain = Plain::of(ip);
    let mut items = [Local::undefined(); 8];
    for (to, word) in items
        .iter_mut()
        .skip(WORDS as usize)
        .zip(plain.bytes.as_chunks::<4>().0)
    {
        *to = Local::int32(i32::from_be_bytes(*word));
    }
    let shown = text(cx, &text_of_ip(ip))?;
    // (the flow label of an IPv4 address is 0)
    let flow = if ip.is_ipv6() { flow } else { 0 };
    let [a, b, c, d, ..] = &mut items;
    (*a, *b) = (shown, Local::int32(i32::from(port)));
    (*c, *d) = (Local::boolean(ip.is_ipv6()), Local::number(f64::from(flow)));
    let list = cx.new_record(&items);
    let key = n.key(cx, It::PAddress)?;
    cx.private_define(this, key, list);
    Ok(())
}

/// Item `i` of the receiver's record; undefined for another receiver (node: a TypeError that says less).
fn field<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>, i: u64) -> JsResult<Local<'s>> {
    let n = N::of(cx, args)?;
    match record(cx, n, this)? {
        Some(list) => Ok(cx.dense_element(list, i).unwrap_or(Local::undefined())),
        None => Err(cx.throw_type_error("Cannot read properties of undefined")),
    }
}

fn get_address<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    field(cx, this, &args, TEXT)
}

fn get_port<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    field(cx, this, &args, PORT)
}

fn get_family<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let is_v6 = field(cx, this, &args, IS_V6)?.as_bool() == Some(true);
    Ok(cx.key(if is_v6 { "ipv6" } else { "ipv4" }).value())
}

fn get_flow<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    field(cx, this, &args, FLOW)
}

fn json<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    for name in ["address", "port", "family", "flowlabel"] {
        let v = read(cx, this, name)?;
        define(cx, o, name, v)?;
    }
    Ok(o)
}

fn to_json<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(json(cx, this)?.into())
}

/// `SocketAddress ${inspect(this.toJSON(), options)}`.
fn inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let shown = |cx: &mut Cx<'s>| super::call_m(cx, this, "toJSON", &[]);
    show(cx, this, &args, "SocketAddress", shown)
}

/// `${name} ${inspect(shown, options with one level less)}`, or `this` below the last level.
pub(super) fn show<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    name: &str,
    shown: impl FnOnce(&mut Cx<'s>) -> JsResult<Local<'s>>,
) -> JsResult<Local<'s>> {
    let options = args.get(1);
    if event::below_zero(cx, args.get(0))? {
        // (node gives the object back. Its handle is an own property there, so its short form is a name)
        let (name, kind) = (text(cx, &format!("[{name}]"))?, text(cx, "special")?);
        let stylize = read(cx, options, "stylize")?;
        return match stylize.is_callable() {
            true => cx.call(stylize, options, &[name, kind]),
            false => Ok(this),
        };
    }
    let depth = event::less_depth(cx, options, true)?;
    let options = event::with_depth(cx, options, depth)?;
    let Some(shown) = shown(cx)?.as_object() else {
        return Ok(Local::undefined());
    };
    let name = text(cx, name)?;
    event::named_text(cx, name, shown, options)
}

fn is_socket_address<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    Ok(Local::boolean(record(cx, n, args.get(0))?.is_some()))
}

/// `SocketAddress.parse("ip:port")`: undefined for a text that is none.
fn parse<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    let input = args.get(0);
    validate::string(cx, input, "input".into())?;
    let input = cx.to_rust_string(input)?;
    let Some((ip, port)) = parse_url(&input) else {
        return Ok(Local::undefined());
    };
    let class = class(cx, n)?;
    let proto = read(cx, class, "prototype")?;
    let made = cx.new_object_with_proto(proto);
    put_record(cx, n, made, &ip, port, 0)?;
    Ok(made.into())
}

/// The host and the port of the URL `http://${input}`, if the host is an address. (The URL parser takes all
/// the forms of an IPv4 address, as `0x7f.1`.)
fn parse_url(input: &str) -> Option<(IpAddr, u16)> {
    let url = ep9_url::parse(format!("http://{input}").as_bytes(), None).ok()?;
    let host = url.hostname();
    let ip = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(v6) => IpAddr::V6(v6_of(v6)?),
        None => IpAddr::V4(host.parse().ok()?),
    };
    let port = url.port();
    Some((
        ip,
        if port.is_empty() {
            0
        } else {
            port.parse().ok()?
        },
    ))
}

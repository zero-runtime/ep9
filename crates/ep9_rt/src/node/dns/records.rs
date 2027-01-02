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
// Ported for ep9 from Node.js src/cares_wrap.cc (v24.22.1).

//! The values that a program gets for an answer of a name server: the `Parse*Reply` functions and the `*Traits` of
//! `src/cares_wrap.cc`, with what the parsers of c-ares do before them.

use std::net::IpAddr;

use ep9_vm::{Cx, IntrinsicId, JsArray, JsResult, Local};

use crate::net::dns::message::{Kind, Rdata, Record};
use crate::net::dns::{Answer, Status, names_in};
use crate::node::net::{define, text, text_of_ip};

/// The answer for `oncomplete`: the value, and the times of the addresses for `resolve4` and `resolve6`.
pub(super) type Answered<'s> = (Local<'s>, Option<Local<'s>>);

/// The addresses of an answer, and its first CNAME (`ares_parse_into_addrinfo`).
struct Hosts<'a> {
    alias: Option<&'a str>,
    /// Each with its time.
    found: Vec<(IpAddr, u32)>,
}

/// The addresses of one family in `records`. An answer with a CNAME and no address is right.
fn hosts(records: &[Record], v6: bool) -> Result<Hosts<'_>, Status> {
    let mut alias = None;
    let mut found = Vec::new();
    // (c-ares has the times as int)
    let most = i32::MAX.unsigned_abs();
    let mut least = most;
    for r in records.iter().filter(|r| r.is_in()) {
        match &r.data {
            Rdata::Cname(name) => {
                alias = alias.or(Some(name.as_str()));
                least = least.min(r.ttl);
            }
            Rdata::A(ip) if !v6 => found.push((IpAddr::V4(*ip), r.ttl)),
            Rdata::Aaaa(ip) if v6 => found.push((IpAddr::V6(*ip), r.ttl)),
            _ => {}
        }
    }
    if alias.is_none() && found.is_empty() {
        return Err(Status::NoData);
    }
    for (_, ttl) in &mut found {
        *ttl = least.min(*ttl);
    }
    Ok(Hosts { alias, found })
}

/// `{ key: value, .. }`.
fn object<'s>(cx: &mut Cx<'s>, fields: &[(&str, Local<'s>)]) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    for (key, v) in fields {
        define(cx, o, key, *v)?;
    }
    Ok(o.into())
}

fn number<'s>(n: impl Into<f64>) -> Local<'s> {
    Local::number(n.into())
}

/// Puts `v` after the last one of `list`.
fn push<'s>(cx: &mut Cx<'s>, list: Local<'s, JsArray>, v: Local<'s>) -> JsResult<()> {
    let at = length(cx, list)?;
    cx.create_data_property_index_or_throw(list, at, v)
}

fn length<'s>(cx: &mut Cx<'s>, list: Local<'s, JsArray>) -> JsResult<u64> {
    let n = cx.get(list, "length")?;
    cx.to_length(n)
}

/// The records of one type for the list of their question, or with `typed` for that of `resolveAny`.
fn add<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    kind: Kind,
    records: &[Record],
    typed: bool,
) -> JsResult<()> {
    let none = Local::undefined();
    // (the place of a TLSA record is that among all records of the answer, so the list can have holes)
    let start = length(cx, list)?;
    for (at, r) in (start..).zip(records) {
        let v = match (&r.data, kind) {
            (Rdata::Mx { priority, exchange }, Kind::Mx) if r.is_in() => {
                let fields = [
                    ("exchange", text(cx, exchange)?),
                    ("priority", number(*priority)),
                    ("type", cx.key("MX").value()),
                ];
                object(cx, &fields)?
            }
            (Rdata::Txt(texts), Kind::Txt) if r.is_in_or_chaos() => {
                let parts = cx.new_array();
                for (i, one) in (0..).zip(texts) {
                    let one = cx.new_string_latin1(one)?;
                    cx.create_data_property_index_or_throw(parts, i, one)?;
                }
                match typed {
                    true => {
                        let kind = cx.key("TXT").value();
                        object(cx, &[("entries", parts.into()), ("type", kind)])?
                    }
                    false => parts.into(),
                }
            }
            (
                Rdata::Srv {
                    priority,
                    weight,
                    port,
                    name,
                },
                Kind::Srv,
            ) if r.is_in() => {
                let fields = [
                    ("name", text(cx, name)?),
                    ("port", number(*port)),
                    ("priority", number(*priority)),
                    ("weight", number(*weight)),
                    ("type", cx.key("SRV").value()),
                ];
                object(cx, &fields)?
            }
            (
                Rdata::Naptr {
                    order,
                    preference,
                    flags,
                    service,
                    regexp,
                    replacement,
                },
                Kind::Naptr,
            ) if r.is_in() => {
                let kind = cx.key("NAPTR").value();
                let fields = [
                    ("flags", text(cx, flags)?),
                    ("service", text(cx, service)?),
                    ("regexp", text(cx, regexp)?),
                    ("replacement", text(cx, replacement)?),
                    ("order", number(*order)),
                    ("preference", number(*preference)),
                    ("type", if typed { kind } else { none }),
                ];
                object(cx, &fields)?
            }
            (
                Rdata::Tlsa {
                    usage,
                    selector,
                    matching,
                    data,
                },
                Kind::Tlsa,
            ) => {
                let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
                let data = cx.new_array_buffer_with(proto, data)?;
                let fields = [
                    ("certUsage", number(*usage)),
                    ("selector", number(*selector)),
                    ("match", number(*matching)),
                    ("data", data.into()),
                ];
                let v = object(cx, &fields)?;
                cx.create_data_property_index_or_throw(list, at, v)?;
                continue;
            }
            (
                Rdata::Caa {
                    critical,
                    property,
                    value,
                },
                Kind::Caa,
            ) if r.is_in_or_chaos() => {
                // (node reads it up to its first 0)
                let value = value.split(|b| *b == 0).next().unwrap_or_default();
                let value = cx.new_string_latin1(value)?;
                let kind = cx.key("CAA").value();
                let o = object(cx, &[("critical", number(*critical)), ("type", kind)])?;
                cx.put(o, &**property, value)?;
                o
            }
            _ => continue,
        };
        push(cx, list, v)?;
    }
    Ok(())
}

/// The first SOA record: one of the Internet, or any for `resolveAny`.
fn soa<'s>(cx: &mut Cx<'s>, records: &[Record], typed: bool) -> JsResult<Option<Local<'s>>> {
    for r in records.iter().filter(|r| typed || r.is_in()) {
        if let Rdata::Soa {
            nsname,
            hostmaster,
            times,
        } = &r.data
        {
            let [serial, refresh, retry, expire, least] = *times;
            // (node has these three as int)
            let [refresh, retry, expire] = [refresh, retry, expire].map(u32::cast_signed);
            let kind = cx.key("SOA").value();
            let fields = [
                ("nsname", text(cx, nsname)?),
                ("hostmaster", text(cx, hostmaster)?),
                ("serial", number(serial)),
                ("refresh", number(refresh)),
                ("retry", number(retry)),
                ("expire", number(expire)),
                ("minttl", number(least)),
                ("type", if typed { kind } else { Local::undefined() }),
            ];
            return object(cx, &fields).map(Some);
        }
    }
    Ok(None)
}

/// The names of the NS records.
fn servers(records: &[Record]) -> Vec<&str> {
    let records = records.iter().filter(|r| r.is_in());
    let names = records.filter_map(|r| match &r.data {
        Rdata::Ns(name) => Some(name.as_str()),
        _ => None,
    });
    names.collect()
}

/// `[name, ..]`.
fn list_of<'s, T: AsRef<str>>(
    cx: &mut Cx<'s>,
    names: impl IntoIterator<Item = T>,
) -> JsResult<Local<'s, JsArray>> {
    let list = cx.new_array();
    for (i, name) in (0..).zip(names) {
        let name = text(cx, name.as_ref())?;
        cx.create_data_property_index_or_throw(list, i, name)?;
    }
    Ok(list)
}

/// The list of `resolveAny`.
fn any<'s>(cx: &mut Cx<'s>, records: &[Record]) -> JsResult<Local<'s, JsArray>> {
    let list = cx.new_array();
    let named = |cx: &mut Cx<'s>, name: &str, kind: &str| {
        let fields = [("value", text(cx, name)?), ("type", cx.key(kind).value())];
        let v = object(cx, &fields)?;
        push(cx, list, v)
    };
    for (v6, kind) in [(false, "A"), (true, "AAAA")] {
        let Ok(hosts) = hosts(records, v6) else {
            continue;
        };
        if let Some(name) = hosts.alias.filter(|_| !v6) {
            named(cx, name, "CNAME")?;
            continue;
        }
        for (ip, ttl) in hosts.found {
            let fields = [
                ("address", text(cx, &text_of_ip(&ip))?),
                ("ttl", number(ttl)),
                ("type", cx.key(kind).value()),
            ];
            let v = object(cx, &fields)?;
            push(cx, list, v)?;
        }
    }
    add(cx, list, Kind::Mx, records, true)?;
    for name in servers(records) {
        named(cx, name, "NS")?;
    }
    add(cx, list, Kind::Txt, records, true)?;
    add(cx, list, Kind::Srv, records, true)?;
    for name in names_in(records.to_vec()) {
        named(cx, &name, "PTR")?;
    }
    add(cx, list, Kind::Naptr, records, true)?;
    if let Some(v) = soa(cx, records, true)? {
        push(cx, list, v)?;
    }
    add(cx, list, Kind::Tlsa, records, true)?;
    add(cx, list, Kind::Caa, records, true)?;
    Ok(list)
}

/// What the program gets for `answer` to a question for `kind`, or why it gets none.
pub(super) fn value<'s>(
    cx: &mut Cx<'s>,
    kind: Option<Kind>,
    answer: Answer,
) -> JsResult<Result<Answered<'s>, Status>> {
    let (name, records) = match answer {
        Answer::Names(names) => return Ok(Ok((list_of(cx, names)?.into(), None))),
        Answer::Records(name, records) => (name, records),
    };
    let Some(kind) = kind else {
        return Ok(Err(Status::BadResp));
    };
    let list: Local<'s> = match kind {
        Kind::A | Kind::Aaaa => {
            let found = match hosts(&records, kind == Kind::Aaaa) {
                Ok(hosts) => hosts.found,
                Err(e) => return Ok(Err(e)),
            };
            let list = list_of(cx, found.iter().map(|(ip, _)| text_of_ip(ip)))?;
            let ttls = cx.new_array();
            for (i, (_, ttl)) in (0..).zip(&found) {
                cx.create_data_property_index_or_throw(ttls, i, number(*ttl))?;
            }
            return Ok(Ok((list.into(), Some(ttls.into()))));
        }
        Kind::Cname => match hosts(&records, false).and_then(|h| {
            // (an address with no CNAME: the name of the question, as in node)
            let has_any = h.alias.is_some() || !h.found.is_empty();
            has_any
                .then(|| h.alias.unwrap_or(&name))
                .ok_or(Status::NoData)
        }) {
            Ok(name) => list_of(cx, [name])?.into(),
            Err(e) => return Ok(Err(e)),
        },
        Kind::Ns | Kind::Ptr => {
            let names = match kind {
                Kind::Ns => servers(&records).into_iter().map(str::to_string).collect(),
                _ => names_in(records),
            };
            if names.is_empty() {
                return Ok(Err(Status::NoData));
            }
            list_of(cx, names)?.into()
        }
        Kind::Soa => match soa(cx, &records, false)? {
            Some(v) => v,
            None => return Ok(Err(Status::BadResp)),
        },
        Kind::Any => any(cx, &records)?.into(),
        Kind::Mx | Kind::Txt | Kind::Srv | Kind::Naptr | Kind::Tlsa | Kind::Caa => {
            let list = cx.new_array();
            add(cx, list, kind, &records, false)?;
            list.into()
        }
    };
    Ok(Ok((list, None)))
}

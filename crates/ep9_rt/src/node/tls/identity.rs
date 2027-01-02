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
// Ported for ep9 from Node.js lib/tls.js and lib/internal/tls/common.js (v24.22.1).

//! `checkServerIdentity`, `convertALPNProtocols`, `translatePeerCertificate`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, JsResult, Local};

use super::super::crypto::seam;
use super::super::errors::{self, Code, host, validate};
use super::super::net::{ip_version, read, socket_address, text, text_of_ip, write};
use super::{Rec, buffer, bytes_of, each, length, methods, nth};

methods! {
    convert_protocols => convert_protocols_steps;
    check_server_identity => check_steps;
    translate => translate_steps;
}

// ---- ALPN ---------------------------------------------------------------------------------------------------------

/// `convertALPNProtocols(protocols, out)`: `out.ALPNProtocols` is the list as it stands in a ClientHello.
fn convert_protocols_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    convert(cx, t, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

pub(super) fn convert<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    protocols: Local<'s>,
    out: Local<'s>,
) -> JsResult<()> {
    let wire = if cx.is_array_or_throw(protocols)? {
        join(cx, protocols)?
    } else if super::super::process::is_view(cx, protocols) {
        let wire = bytes_of(cx, protocols)?.unwrap_or_default();
        check_wire(cx, t, &wire)?;
        wire
    } else {
        return Ok(());
    };
    let wire = buffer(cx, t, &wire)?;
    write(cx, out, "ALPNProtocols", wire)
}

fn join<'s>(cx: &mut Cx<'s>, protocols: Local<'s>) -> JsResult<Vec<u8>> {
    let mut wire: Vec<u8> = Vec::new();
    for i in 0..length(cx, protocols)? {
        let one = nth(cx, protocols, i)?;
        let Some(bytes) = bytes_of(cx, one)?.filter(|_| one.is_string()) else {
            let expected = ["string", "Buffer", "ArrayBuffer"].map(Into::into);
            return Err(errors::invalid_arg_type(
                cx,
                &"string".into(),
                &expected,
                one,
            ));
        };
        if bytes.is_empty() {
            let name = format!("protocols[{i}]");
            let why = "must be a non-empty string".into();
            return Err(errors::invalid_arg_value(
                cx,
                &name.as_str().into(),
                one,
                &why,
            ));
        }
        let Ok(len) = u8::try_from(bytes.len()) else {
            let line = format!(
                "The byte length of the protocol at index {i} exceeds the maximum length. \
                 It must be <= 255. Received {}",
                bytes.len()
            );
            let kind = ep9_vm::ErrorKind::RangeError;
            return Err(errors::coded_error(cx, kind, &line, "ERR_OUT_OF_RANGE"));
        };
        wire.push(len);
        wire.extend_from_slice(&bytes);
    }
    Ok(wire)
}

/// `validateALPNBuffer(buffer)`.
fn check_wire<'s>(cx: &mut Cx<'s>, t: Rec<'s>, wire: &[u8]) -> JsResult<()> {
    let mut rest = wire;
    while let Some((len, more)) = rest.split_first() {
        let why = match more.get(usize::from(*len)..) {
            _ if *len == 0 => "must not contain zero-length protocol",
            None => "contains truncated protocol",
            Some(more) => {
                rest = more;
                continue;
            }
        };
        let shown = buffer(cx, t, wire)?;
        return Err(errors::invalid_arg_value(
            cx,
            &"ALPNProtocols".into(),
            shown,
            &why.into(),
        ));
    }
    Ok(())
}

/// The protocols of a checked list.
pub(super) fn split(mut wire: &[u8]) -> Vec<Vec<u8>> {
    let mut all: Vec<Vec<u8>> = Vec::new();
    while let Some((len, rest)) = wire.split_first() {
        let Some((one, rest)) = rest.split_at_checked(usize::from(*len)) else {
            break;
        };
        all.push(one.to_vec());
        wire = rest;
    }
    all
}

// ---- checkServerIdentity ----------------------------------------------------------------------------------------------

/// `unfqdn(host)`.
fn without_dot(host: &str) -> &str {
    host.strip_suffix('.').unwrap_or(host)
}

fn parts_of(host: &str) -> Vec<String> {
    let lower = without_dot(host).to_ascii_lowercase();
    lower.split('.').map(str::to_owned).collect::<Vec<String>>()
}

/// `check(hostParts, pattern, true)`: does the name `pattern` of a certificate, which can have a `*` in its first
/// part, hold for the host?
fn fits(host: &[String], pattern: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }
    let pattern = parts_of(pattern);
    if host.len() != pattern.len() || pattern.iter().any(String::is_empty) {
        return false;
    }
    let is_bad = |p: &String| p.chars().any(|c| !('\u{21}'..='\u{7f}').contains(&c));
    if pattern.iter().any(is_bad) {
        return false;
    }
    let (Some((host, rest)), Some((first, others))) = (host.split_first(), pattern.split_first())
    else {
        return false;
    };
    if rest != others {
        return false;
    }
    let mut stars = first.split('*');
    let (Some(before), Some(behind)) = (stars.next(), stars.next()) else {
        return host == first;
    };
    if first.contains("xn--") {
        return host == first;
    }
    // (one star only, and none for a whole top level: `*.tld`)
    if stars.next().is_some() || pattern.len() <= 2 {
        return false;
    }
    before.len() + behind.len() <= host.len() && host.starts_with(before) && host.ends_with(behind)
}

/// `canonicalizeIP(ip)`.
fn plain_ip(ip: &str) -> Option<String> {
    let address = if ip.contains(':') {
        ip.split_once('%').map_or(ip, |(address, _)| address)
    } else {
        ip
    };
    (ip_version(address) != 0)
        .then(|| socket_address(address, 0))
        .flatten()
        .map(|a| text_of_ip(&a.ip()))
}

/// `splitEscapedAltNames(altNames)`: a part in quotes is a text of JSON. `None`: it is none.
fn split_escaped(names: &str) -> Option<Vec<String>> {
    let mut all: Vec<String> = Vec::new();
    let mut now = String::new();
    let mut rest = names;
    while !rest.is_empty() {
        match rest.find([',', '"']) {
            None => {
                now.push_str(rest);
                break;
            }
            Some(i) => {
                let (before, from) = rest.split_at(i);
                now.push_str(before);
                if from.starts_with(',') {
                    all.push(std::mem::take(&mut now));
                    // (", ")
                    let mut chars = from.chars();
                    chars.next();
                    chars.next();
                    rest = chars.as_str();
                    continue;
                }
                let (text, more) = json_text(from)?;
                now.push_str(&text);
                rest = more;
            }
        }
    }
    all.push(now);
    Some(all)
}

/// The text of JSON at the start of `from`, and what comes behind it.
fn json_text(from: &str) -> Option<(String, &str)> {
    let mut units: Vec<u16> = Vec::new();
    let mut chars = from.strip_prefix('"')?.chars();
    while let Some(c) = chars.next() {
        let one = match c {
            '"' => {
                return Some((String::from_utf16_lossy(&units), chars.as_str()));
            }
            '\\' => match chars.next()? {
                c @ ('"' | '\\' | '/') => c,
                'b' => '\u{8}',
                'f' => '\u{c}',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'u' => {
                    let mut unit = 0u32;
                    for _ in 0..4 {
                        unit = unit << 4 | chars.next()?.to_digit(16)?;
                    }
                    units.push(unit as u16);
                    continue;
                }
                _ => return None,
            },
            '\0'..='\u{1f}' => return None,
            c => c,
        };
        units.extend_from_slice(one.encode_utf16(&mut [0; 2]));
    }
    None
}

fn check_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    check_identity(cx, args.get(0), args.get(1))
}

/// `checkServerIdentity(hostname, cert)`: undefined, or an error.
pub(super) fn check_identity<'s>(
    cx: &mut Cx<'s>,
    hostname: Local<'s>,
    cert: Local<'s>,
) -> JsResult<Local<'s>> {
    let subject = read(cx, cert, "subject")?;
    let alt = read(cx, cert, "subjectaltname")?;
    let given = cx.to_rust_string(hostname)?;
    let ascii = crate::web::domain_to_ascii(&given);
    let (hostname, ascii) = (without_dot(&given), without_dot(&ascii));
    let is_ip = |h: &str| ip_version(h) != 0;

    let (mut names, mut ips): (Vec<String>, Vec<Option<String>>) = (Vec::new(), Vec::new());
    let mut alt_text = String::new();
    if cx.to_boolean(alt) {
        alt_text = cx.to_rust_string(alt)?;
        let all = if alt_text.contains('"') {
            split_escaped(&alt_text)
        } else {
            Some(
                alt_text
                    .split(", ")
                    .map(str::to_owned)
                    .collect::<Vec<String>>(),
            )
        };
        let Some(all) = all else {
            return Err(errors::throw_with(cx, Code::TlsCertAltnameFormat, &[]));
        };
        for name in &all {
            if let Some(name) = name.strip_prefix("DNS:") {
                names.push(name.to_owned());
            } else if let Some(ip) = name.strip_prefix("IP Address:") {
                ips.push(plain_ip(ip));
            }
        }
    }
    if !is_ip(hostname) && is_ip(ascii) {
        return altname_error(cx, "Host is a non-canonical IP address", hostname, cert);
    }

    let mut is_valid = false;
    let mut why = "Cert does not contain a DNS name".to_owned();
    let common = match subject.is_undefined_or_null() {
        true => Local::undefined(),
        false => read(cx, subject, "CN")?,
    };
    if is_ip(hostname) {
        is_valid = ips.contains(&plain_ip(hostname));
        let list = ips.iter().map(|ip| ip.as_deref().unwrap_or_default());
        let list = list.collect::<Vec<&str>>().join(", ");
        why = format!("IP: {hostname} is not in the cert's list: {list}");
    } else if !names.is_empty() {
        let host = parts_of(ascii);
        is_valid = names.iter().any(|name| fits(&host, name));
        why = format!("Host: {hostname}. is not in the cert's altnames: {alt_text}");
    } else if cx.to_boolean(common) {
        let host = parts_of(ascii);
        each(cx, common, |cx, name| {
            if cx.to_boolean(name) {
                is_valid |= fits(&host, &cx.to_rust_string(name)?);
            }
            Ok(())
        })?;
        let shown = cx.to_rust_string(common)?;
        why = format!("Host: {hostname}. is not cert's CN: {shown}");
    }
    if is_valid {
        return Ok(Local::undefined());
    }
    altname_error(cx, &why, hostname, cert)
}

/// `new ERR_TLS_CERT_ALTNAME_INVALID(reason, host, cert)`.
fn altname_error<'s>(
    cx: &mut Cx<'s>,
    reason: &str,
    hostname: &str,
    cert: Local<'s>,
) -> JsResult<Local<'s>> {
    let e = host::error_of(cx, Code::TlsCertAltnameInvalid, &[reason])?;
    let code = read(cx, e, "code")?;
    // (node sets `code` behind the others)
    if let Some(e) = e.as_object() {
        cx.delete(e, "code")?;
    }
    let reason = text(cx, reason)?;
    let hostname = text(cx, hostname)?;
    for (name, v) in [
        ("reason", reason),
        ("host", hostname),
        ("cert", cert),
        ("code", code),
    ] {
        write(cx, e, name, v)?;
    }
    Ok(e)
}

// ---- translatePeerCertificate ---------------------------------------------------------------------------------------------

fn translate_steps<'s>(
    cx: &mut Cx<'s>,
    _t: Rec<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    translated(cx, args.get(0))
}

/// `translatePeerCertificate(c)`: the text `infoAccess` of each certificate of the chain becomes an object.
pub(super) fn translated<'s>(cx: &mut Cx<'s>, first: Local<'s>) -> JsResult<Local<'s>> {
    if !cx.to_boolean(first) {
        return Ok(Local::null());
    }
    let mut c = first;
    loop {
        cx.poll_interrupt()?;
        let info = read(cx, c, "infoAccess")?;
        if !info.is_undefined_or_null() {
            validate::string(cx, info, "infoAccess".into())?;
            let info = cx.to_rust_string(info)?;
            let info = seam::info_object(cx, info.as_bytes())?;
            write(cx, c, "infoAccess", info)?;
        }
        let issuer = read(cx, c, "issuerCertificate")?;
        if issuer.is_undefined_or_null() || issuer.is_same_bits(&c) {
            return Ok(first);
        }
        if !cx.to_boolean(issuer) {
            write(cx, c, "issuerCertificate", Local::null())?;
            return Ok(first);
        }
        c = issuer;
    }
}

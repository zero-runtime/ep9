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
// Ported for ep9 from Node.js lib/internal/http.js and lib/_http_client.js (v24.22.1).

//! The option `proxyEnv` of an agent of `node:http` (`ProxyConfig` of `lib/internal/http.js`, `rewriteForProxiedHttp`
//! of `lib/_http_client.js`, node v24.22.1): a request goes to the proxy of `HTTP_PROXY`, with its whole URL in the
//! request line. A proxy that wants TLS throws: there is no `node:tls` yet.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::net::Ipv4Addr;

use ep9_vm::{Args, Cx, JsResult, JsString, Local};

use super::super::errors::{self, Code};
use super::super::net;
use super::client::{basic, header, net_module, new_url, set_header};
use super::{H, It, Nm, at, define, is_on, put, read, text};

/// The place that a request goes to: the host as the header Host has it, and the port.
pub(super) struct Target<'s> {
    pub(super) host: Local<'s, JsString>,
    pub(super) port: Local<'s>,
}

/// What the program gave for the header Host.
pub(super) enum Given<'s> {
    /// The value of the header, or undefined.
    Host(Local<'s>),
    /// The options have a list of headers.
    List(Local<'s>),
}

/// `parseProxyUrl(env, protocol)`: the value of the variable, lower case first.
pub(super) fn url_of_env<'s>(
    cx: &mut Cx<'s>,
    env: Local<'s>,
    is_https: bool,
) -> JsResult<Option<String>> {
    let names = match is_https {
        true => ["https_proxy", "HTTPS_PROXY"],
        false => ["http_proxy", "HTTP_PROXY"],
    };
    let Some(url) = first_of(cx, env, names)? else {
        return Ok(None);
    };
    if url.contains(['\r', '\n']) {
        return Err(invalid(cx, &url));
    }
    Ok(Some(url))
}

/// `env[a] || env[b]`.
fn first_of<'s>(cx: &mut Cx<'s>, env: Local<'s>, names: [&str; 2]) -> JsResult<Option<String>> {
    for name in names {
        let v = read(cx, env, name)?;
        if cx.to_boolean(v) {
            // (an environment has only texts. node: the first method of a text that the other value has not)
            return match v.as_string() {
                Some(v) => cx.to_rust_string(v).map(Some),
                None => Err(cx.throw_type_error(&format!("{name} of proxyEnv is not a string"))),
            };
        }
    }
    Ok(None)
}

fn invalid(cx: &mut Cx<'_>, url: &str) -> ep9_vm::Throw {
    let text = format!("Invalid proxy URL: {url}");
    errors::throw_with(cx, Code::ProxyInvalidConfig, &[&text])
}

/// `decodeURIComponent(v)`.
fn decoded<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    let global = cx.global();
    let f = cx.get(global, "decodeURIComponent")?;
    let v = cx.call(f, Local::undefined(), &[v])?;
    cx.to_rust_string(v)
}

/// `parseProxyConfigFromEnv(env, protocol)`: null with no proxy for `protocol`.
pub(super) fn config_of<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    env: Local<'s>,
    protocol: Local<'s>,
) -> JsResult<Local<'s>> {
    let is_https = match cx.to_rust_string(protocol)?.as_str() {
        "http:" => false,
        "https:" => true,
        _ => return Ok(Local::null()),
    };
    let Some(url) = url_of_env(cx, env, is_https)? else {
        return Ok(Local::null());
    };
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Ok(Local::null());
    }
    let bypass = first_of(cx, env, ["no_proxy", "NO_PROXY"])?;
    let shown = text(cx, &url)?;
    let parsed = match new_url(cx, h, shown) {
        Ok(parsed) => parsed,
        Err(t) => {
            cx.catch_exception(t)?;
            return Err(invalid(cx, &url));
        }
    };
    let host = read(cx, parsed, "hostname")?;
    let port = read(cx, parsed, "port")?;
    let protocol = read(cx, parsed, "protocol")?;
    let user = read(cx, parsed, "username")?;
    let password = read(cx, parsed, "password")?;
    let out = cx.new_object();
    let has_auth = cx.to_boolean(user) || cx.to_boolean(password);
    let mut href = shown;
    if has_auth {
        let empty: Local<'s> = cx.new_string("")?.into();
        cx.put(parsed, "username", empty)?;
        cx.put(parsed, "password", empty)?;
        href = read(cx, parsed, "href")?;
    }
    define(cx, out, "href", href)?;
    define(cx, out, "protocol", protocol)?;
    if has_auth {
        let auth = format!("{}:{}", decoded(cx, user)?, decoded(cx, password)?);
        let auth = text(cx, &auth)?;
        let auth = basic(cx, h, auth)?;
        define(cx, out, "auth", auth)?;
    }
    let list = cx.new_array();
    let entries = bypass.iter().flat_map(|b| b.split(','));
    for (i, entry) in (0u64..).zip(entries) {
        let entry = text(cx, &entry.trim().to_lowercase())?;
        cx.create_data_property_index_or_throw(list, i, entry)?;
    }
    define(cx, out, "bypassList", list)?;
    let host = cx.to_rust_string(host)?;
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(&host);
    let port = match cx.to_rust_string(port)?.parse::<u16>() {
        Ok(port) => i32::from(port),
        Err(_) if url.starts_with("https:") => 443,
        Err(_) => 80,
    };
    let to = cx.new_object();
    let bare = text(cx, bare)?;
    define(cx, to, "host", bare)?;
    define(cx, to, "port", Local::int32(port))?;
    define(cx, out, "proxyConnectionOptions", to)?;
    Ok(out.into())
}

/// `config.shouldUseProxy(host, port)` for one entry of the list: true if the entry holds for the host.
fn is_bypassed(entry: &str, host: &str, with_port: &str) -> bool {
    if entry == "*" || entry == host || entry == with_port {
        return true;
    }
    if let Some(suffix) = entry.strip_prefix('.')
        && (host == suffix || host.strip_suffix(suffix).is_some_and(|h| h.ends_with('.')))
    {
        return true;
    }
    if let Some(suffix) = entry.strip_prefix('*')
        && suffix.starts_with('.')
        && host.ends_with(suffix)
    {
        return true;
    }
    // (a range of addresses: `192.168.1.0-192.168.1.255`)
    let mut ends = entry.split('-').map(|s| s.trim().parse::<Ipv4Addr>());
    match (host.parse::<Ipv4Addr>(), ends.next(), ends.next()) {
        (Ok(host), Some(Ok(from)), Some(Ok(to))) => from <= host && host <= to,
        _ => false,
    }
}

/// `checkShouldUseProxy(config, options)`.
fn is_used<'s>(cx: &mut Cx<'s>, h: H<'s>, config: Local<'s>, options: Local<'s>) -> JsResult<bool> {
    if is_on(cx, h, options, Nm::SocketPath)? {
        return Ok(false);
    }
    let host = at(cx, h, options, Nm::Host)?;
    let host = match cx.to_boolean(host) {
        true => cx.to_rust_string(host)?.to_lowercase(),
        false => "localhost".to_string(),
    };
    let port = at(cx, h, options, Nm::Port)?;
    let with_port = match cx.to_boolean(port) {
        true => format!("{host}:{}", cx.to_rust_string(port)?),
        false => host.clone(),
    };
    let list = read(cx, config, "bypassList")?;
    for i in 0..cx.array_length(list).unwrap_or(0) {
        let entry = super::incoming::nth(cx, list, i)?;
        let entry = cx.to_rust_string(entry)?;
        if is_bypassed(&entry, &host, &with_port) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The arguments of `net.connect` for a connection that goes to the proxy; `None`: it goes to its own place.
pub(super) fn connection<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    config: Local<'s>,
    args: &Args<'s>,
) -> JsResult<Option<[Local<'s>; 2]>> {
    let net = net_module(cx, h)?;
    let list = cx.create_array_from_list(&[args.get(0), args.get(1), args.get(2)])?;
    cx.put(list, "length", Local::int32(args.len().min(3) as i32))?;
    let f = read(cx, net, "_normalizeArgs")?;
    let normal = cx.call(f, net, &[list.into()])?;
    let options = super::incoming::nth(cx, normal, 0)?;
    let done = super::incoming::nth(cx, normal, 1)?;
    if !is_used(cx, h, config, options)? {
        return Ok(None);
    }
    let protocol = read(cx, config, "protocol")?;
    if cx.to_rust_string(protocol)? != "http:" {
        return Err(super::missing(cx, "http.Agent with a proxy that wants TLS"));
    }
    let to = read(cx, config, "proxyConnectionOptions")?;
    let copy = cx.new_object();
    super::client::copy_into(cx, copy, to)?;
    Ok(Some([copy.into(), done]))
}

// ---- the request ------------------------------------------------------------------------------------------------

/// `rewriteForProxiedHttp(req, options, target, ..)`: the path becomes the whole URL, and the proxy gets headers of
/// its own.
pub(super) fn rewrite<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    req: Local<'s>,
    options: Local<'s>,
    to: &Target<'s>,
    given: Given<'s>,
) -> JsResult<()> {
    let agent = at(cx, h, req, Nm::Agent)?;
    if !cx.to_boolean(agent) {
        return Ok(());
    }
    let config = at(cx, h, agent, It::KProxyConfig)?;
    if !config.is_object() || is_on(cx, h, req, Nm::Header_)? {
        return Ok(());
    }
    let mut protocol = at(cx, h, options, Nm::Protocol)?;
    if !cx.to_boolean(protocol) {
        protocol = at(cx, h, agent, Nm::Protocol)?;
    }
    if cx.to_rust_string(protocol)? != "http:" || !is_used(cx, h, config, options)? {
        return Ok(());
    }
    let method = at(cx, h, req, Nm::Method)?;
    let method = cx.to_rust_string(method)?;
    let path = at(cx, h, req, Nm::Path)?;
    let path = cx.to_rust_string(path)?;
    let mut whole = Local::undefined();
    if method != "CONNECT" && !(method == "OPTIONS" && path == "*") {
        let is_list = matches!(given, Given::List(_));
        let (base_host, url) = check_authority(cx, h, &path, to, given)?;
        if !is_list {
            let now = header(cx, h, req, "host")?;
            if !now.is_undefined() && !cx.is_strictly_equal(now, base_host) {
                let name = cx.key("Host").value();
                set_header(cx, h, req, name, base_host)?;
            }
        }
        whole = url;
    }
    let auth = read(cx, config, "auth")?;
    if cx.to_boolean(auth) {
        let name = cx.key("proxy-authorization").value();
        set_header(cx, h, req, name, auth)?;
    }
    let stays = is_on(cx, h, req, Nm::ShouldKeepAlive)?;
    let word = if stays { "keep-alive" } else { "close" };
    let (name, word) = (cx.key("proxy-connection").value(), cx.key(word).value());
    set_header(cx, h, req, name, word)?;
    if !whole.is_undefined() {
        let href = read(cx, whole, "href")?;
        put(cx, h, req, Nm::Path, href)?;
        put(cx, h, req, It::KProxyRewritten, Local::boolean(true))?;
    }
    Ok(())
}

/// Adds the text of a call to `new URL` that must not fail.
fn url_of<'s>(cx: &mut Cx<'s>, h: H<'s>, t: &str) -> JsResult<Local<'s>> {
    let t = text(cx, t)?;
    new_url(cx, h, t)
}

/// As [`url_of`]; `None` for a text that is no URL.
fn url_if<'s>(cx: &mut Cx<'s>, h: H<'s>, t: &str) -> JsResult<Option<Local<'s>>> {
    match url_of(cx, h, t) {
        Ok(url) => Ok(Some(url)),
        Err(t) => cx.catch_exception(t).map(|_| None),
    }
}

/// `authoritiesMatch(host, header)`: does the header name the same place?
fn is_same_place<'s>(cx: &mut Cx<'s>, h: H<'s>, host: &str, given: &str) -> JsResult<bool> {
    if given.eq_ignore_ascii_case(host) {
        return Ok(true);
    }
    let Some(url) = url_if(cx, h, &format!("http://{given}"))? else {
        return Ok(false);
    };
    for (name, want) in [
        ("username", ""),
        ("password", ""),
        ("pathname", "/"),
        ("search", ""),
        ("hash", ""),
        ("host", host),
    ] {
        let v = read(cx, url, name)?;
        if cx.to_rust_string(v)? != want {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `getHostFromHeaderArray(headers)`: the text of Host in a list of headers, flat or of pairs, or undefined. Two of
/// them throw: the proxy could take the other one than the server behind it.
fn host_of_list<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<Local<'s>> {
    let n = cx.array_length(list).unwrap_or(0);
    let first = super::incoming::nth(cx, list, 0)?;
    let is_pairs = cx.is_array(first);
    let mut host = Local::undefined();
    let mut i = 0;
    // (a flat list with an odd count: the last name has no value, and does not count)
    while i + u64::from(!is_pairs) < n {
        let (pair, at) = if is_pairs {
            let pair = super::incoming::nth(cx, list, i)?;
            if !cx.is_array(pair) {
                let kind = cx.key(cx.type_of(pair)).value();
                let name = format!("options.headers[{i}]");
                let why = "must be an array when headers is passed as an array of pairs".into();
                return Err(errors::invalid_arg_value(
                    cx,
                    &name.as_str().into(),
                    kind,
                    &why,
                ));
            }
            i += 1;
            (pair, 0)
        } else {
            i += 2;
            (list, i - 2)
        };
        let name = super::incoming::nth(cx, pair, at)?;
        if !cx.to_rust_string(name)?.eq_ignore_ascii_case("host") {
            continue;
        }
        if !host.is_undefined() {
            let shown = cx.key("(redacted)").value();
            let why = "must not contain duplicate Host headers".into();
            return Err(errors::invalid_arg_value(
                cx,
                &"options.headers".into(),
                shown,
                &why,
            ));
        }
        let value = super::incoming::nth(cx, pair, at + 1)?;
        host = cx.to_string(value)?.into();
    }
    Ok(host)
}

/// `validateRequestAuthority(..)`: the host of the target as a URL has it, and the URL of the request.
fn check_authority<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    path: &str,
    to: &Target<'s>,
    given: Given<'s>,
) -> JsResult<(Local<'s>, Local<'s>)> {
    net::port_of(cx, to.port, "options.port")?;
    let base = format!("http://{}", cx.to_rust_string(to.host)?);
    let base = url_of(cx, h, &base)?;
    cx.put(base, "port", to.port)?;
    let host = read(cx, base, "host")?;
    let host_text = cx.to_rust_string(host)?;
    let why = format!("must match the request authority ({host_text})");
    let (value, is_same) = match given {
        Given::List(list) => {
            let v = host_of_list(cx, list)?;
            (v, v.is_undefined() || cx.is_strictly_equal(v, host))
        }
        Given::Host(v) if v.is_undefined() => (v, true),
        Given::Host(v) => {
            let t = cx.to_rust_string(v)?;
            (v, is_same_place(cx, h, &host_text, &t)?)
        }
    };
    if !is_same {
        let name = "Host in options.headers".into();
        return Err(errors::invalid_arg_value(
            cx,
            &name,
            value,
            &why.as_str().into(),
        ));
    }
    let name = "options.path".into();
    let Some(url) = url_if(cx, h, path)? else {
        if !path.starts_with('/') {
            let path = text(cx, path)?;
            let why = "must be in absolute-form or start with /".into();
            return Err(errors::invalid_arg_value(cx, &name, path, &why));
        }
        let origin = read(cx, base, "origin")?;
        let whole = cx.to_rust_string(origin)? + path;
        return Ok((host, url_of(cx, h, &whole)?));
    };
    if is_named(cx, url, "username")? || is_named(cx, url, "password")? {
        let empty: Local<'s> = cx.new_string("")?.into();
        cx.put(url, "username", empty)?;
        cx.put(url, "password", empty)?;
        let href = read(cx, url, "href")?;
        let why = "must not contain userinfo, use options.auth instead".into();
        return Err(errors::invalid_arg_value(cx, &name, href, &why));
    }
    let protocol = read(cx, url, "protocol")?;
    if cx.to_rust_string(protocol)? != "http:" {
        let why = "must use http: scheme when specified as an absolute URL".into();
        return Err(errors::invalid_arg_value(cx, &name, protocol, &why));
    }
    let of_url = read(cx, url, "host")?;
    if !cx.is_strictly_equal(of_url, host) {
        return Err(errors::invalid_arg_value(
            cx,
            &name,
            url,
            &why.as_str().into(),
        ));
    }
    Ok((host, url))
}

/// `!!url[name]`.
fn is_named<'s>(cx: &mut Cx<'s>, url: Local<'s>, name: &str) -> JsResult<bool> {
    let v = read(cx, url, name)?;
    Ok(cx.to_boolean(v))
}

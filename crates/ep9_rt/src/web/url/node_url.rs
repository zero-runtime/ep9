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
// (The header above is the one of lib/url.js, whose pathToFileURL is here.)

//! The functions of `node:url` (a port of those of node v24.22.1's `lib/internal/url.js` and of the
//! `pathToFileURL` of its `lib/url.js`, MIT). They are made at the first `require("node:url")`, but for
//! `getURLOrigin`, which only files of the runtime can see.
//!
//! They read the public getters of an argument, as node's: `fileURLToPath` and `urlToHttpOptions` take each
//! object that looks like a URL.

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsObject, JsResult, JsString, Local, Throw};

use super::super::class_data::Data;
use super::super::class_errors::{
    Code, INVALID_URL, bad_arg, binding_error, coded, missing_args, plain, push, units,
};
use super::super::url_params::steps::{is_below, item, number_of};
use super::class::{FILE, inspect_with, url_of_text};
use super::record::{Field, Item, OPTIONS, PARTS, Part, UrlObject, new_url_object};
use super::{FileUrl, domain_to, fields_of, invalid_url, origin_of, path_to_file_url, with_text};
use crate::node::{inspect::copy_data_properties, path_resolve, process::platform};

/// The functions, and what `node/lib/url_legacy.js` reads: the class `URL` and its brand check.
pub(super) fn members(t: &mut HostTable) {
    t.file(FILE);
    t.method("domainToASCII", 1, domain_to_ascii).constructs();
    t.method("domainToUnicode", 1, domain_to_unicode)
        .constructs();
    t.method("pathToFileURL", 2, path_to_file_url_method)
        .constructs();
    t.method("fileURLToPath", 1, file_url_to_path).constructs();
    t.method("urlToHttpOptions", 1, url_to_http_options)
        .constructs();
    t.method("isURL", 1, is_url);
    t.item("URL", Item::Url as u32);
}

/// `isURL(v)`: whether `v` is a URL of this runtime.
fn is_url<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let found = UrlObject::of(cx, data, args.get(0), Field::Href);
    Ok(Local::boolean(found.is_some()))
}

/// A call of `f`, a function that a program can call with `new` too (`new_target` is an object then), as
/// for each function of JS: the new object comes first, with a read of `new_target.prototype`, and it is
/// the result in place of a string.
fn call_or_new<'s>(
    cx: &mut Cx<'s>,
    new_target: Local<'s>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<Local<'s>>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return f(cx);
    };
    let o = cx.ordinary_create_from_constructor(target, IntrinsicId::ObjectPrototype)?;
    let v = f(cx)?;
    Ok(if v.is_object() { v } else { o.into() })
}

/// node's internal `getURLOrigin(url)`: the origin of the text of a URL with no URL object (its one
/// caller there is `node:http2`).
pub(super) fn get_url_origin<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let url = cx.to_string(args.get(0))?;
    match origin_of(cx, url)? {
        Some(origin) => Ok(cx.new_string(&origin)?.into()),
        None => Err(binding_error(cx, "Invalid URL", INVALID_URL, &[])),
    }
}

// ---- domainToASCII, domainToUnicode ----------------------------------------------------------------------

fn domain<'s>(cx: &mut Cx<'s>, args: &Args<'s>, unicode: bool) -> JsResult<Local<'s>> {
    if args.is_empty() {
        return Err(missing_args(cx, "\"domain\" argument"));
    }
    let domain = cx.to_string(args.get(0))?;
    domain_text(cx, domain, unicode)
}

fn domain_text<'s>(
    cx: &mut Cx<'s>,
    domain: Local<'s, JsString>,
    unicode: bool,
) -> JsResult<Local<'s>> {
    let text = with_text(cx, domain, |bytes| domain_to(bytes, unicode))?;
    Ok(cx.new_string(&text)?.into())
}

/// `domainToASCII(domain)`.
fn domain_to_ascii<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    call_or_new(cx, nt, |cx| domain(cx, &args, false))
}

/// `domainToUnicode(domain)`.
fn domain_to_unicode<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    call_or_new(cx, nt, |cx| domain(cx, &args, true))
}

// ---- urlToHttpOptions ------------------------------------------------------------------------------------

/// `urlToHttpOptions(url)`: an ordinary object for `http.request`.
fn url_to_http_options<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    call_or_new(cx, nt, |cx| options_of_url(cx, &args))
}

fn options_of_url<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s>> {
    let data = Data::of(cx, args)?;
    let Some(url) = args.get(0).as_object() else {
        let of = [&["object"][..], &[]];
        return Err(bad_arg(cx, "url", of, args.get(0)));
    };
    let read = |cx: &mut Cx<'s>, part: Part| {
        let key = data.key(cx, Item::Parts as u64 + part as u64)?;
        cx.get(url, key)
    };
    let host = read(cx, Part::Hostname)?;
    let path = read(cx, Part::Pathname)?;
    let port = read(cx, Part::Port)?;
    let username = read(cx, Part::Username)?;
    let password = read(cx, Part::Password)?;
    let search = read(cx, Part::Search)?;
    // node: `...url`, "in case the url object was extended by the user".
    let like = data.item(cx, Item::LikeUrl as u64).as_object();
    let own = if like.is_some_and(|like| cx.field_of(url, like, 0).is_some()) {
        // (the shape of the model object of URL: no property of its own)
        None
    } else {
        let own = cx.new_object_with_proto(Local::null());
        copy_data_properties(cx, own, url)?;
        Some(own)
    };
    let protocol = read(cx, Part::Protocol)?;
    let host = without_brackets(cx, host)?;
    let hash = read(cx, Part::Hash)?;
    let mut both = [cx.new_string("")?; 2];
    for (slot, v) in both.iter_mut().zip([path, search]) {
        if cx.to_boolean(v) {
            *slot = cx.to_string(v)?;
        }
    }
    let whole = cx.concat_all(&both)?.into();
    let href = read(cx, Part::Href)?;
    // (no code of the program can see the object before its end, so the fields come in one step)
    let mut values = [Local::undefined(); OPTIONS];
    for (part, v) in [
        (Part::Protocol, protocol),
        (Part::Hostname, host),
        (Part::Hash, hash),
        (Part::Search, search),
        (Part::Pathname, path),
        (Part::Path, whole),
        (Part::Href, href),
    ] {
        if let Some(slot) = values.get_mut(part as usize) {
            *slot = v;
        }
    }
    let options = with_options(cx, data, own, &values)?;
    let set = |cx: &mut Cx<'s>, part: Part, v: Local<'s>| {
        let key = data.key(cx, Item::Parts as u64 + part as u64)?;
        cx.create_data_property_or_throw(options, key, v)
    };
    if port.as_string().is_none_or(|port| cx.string_len(port) > 0) {
        let n = number_of(cx, port)?;
        set(cx, Part::Port, Local::number(n))?;
    }
    if cx.to_boolean(username) || cx.to_boolean(password) {
        let username = decode(cx, data, username)?;
        let password = decode(cx, data, password)?;
        let colon = cx.new_string(":")?;
        let auth = cx.concat_all(&[username, colon, password])?;
        set(cx, Part::Auth, auth.into())?;
    }
    Ok(options.into())
}

/// The object `own` with the first [`OPTIONS`] parts. `own`: the own properties of the URL of the program,
/// `None` for none; then the result is a copy of a model object with other values.
fn with_options<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    own: Option<Local<'s, JsObject>>,
    values: &[Local<'s>; OPTIONS],
) -> JsResult<Local<'s, JsObject>> {
    let options = match own {
        Some(own) => own,
        None => {
            let like = data.item(cx, Item::LikeOptions as u64).as_object();
            if let Some(made) = like.and_then(|like| cx.new_object_from(like, values)) {
                return Ok(made);
            }
            cx.new_object_with_proto(Local::null())
        }
    };
    for (i, &v) in values.iter().enumerate() {
        let key = data.key(cx, Item::Parts as u64 + i as u64)?;
        cx.create_data_property_or_throw(options, key, v)?;
    }
    Ok(options)
}

/// Makes the keys and the model object of [`url_to_http_options`]: at the first `require("node:url")`.
pub(super) fn fill<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<()> {
    let no = Local::undefined();
    for (i, name) in (Item::Parts as u64..).zip(PARTS) {
        let key = cx.key(name);
        data.put(cx, i, key.value())?;
    }
    let like = data.new_model(cx, Item::Parts as u64, Local::null(), &[no; OPTIONS])?;
    data.put(cx, Item::LikeOptions as u64, like)
}

/// `v[0] === '[' ? v.slice(1, -1) : v`
fn without_brackets<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    if !cx.to_boolean(v) {
        return Ok(v);
    }
    let first = match v.is_string() {
        true => v,
        false => {
            let key = cx.to_property_key(Local::int32(0))?;
            cx.get_v(v, key)?
        }
    };
    match first.as_string() {
        Some(first)
            if (v.is_string() || cx.string_len(first) == 1) && starts_with(cx, first, b"[")? => {}
        _ => return Ok(v),
    }
    let text = cx.to_string(v)?;
    let end = cx.string_len(text).saturating_sub(1);
    Ok(cx.substring(text, end.min(1), end)?.into())
}

/// Whether the code units of `s` start with `start`.
fn starts_with<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, start: &[u8]) -> JsResult<bool> {
    let flat = cx.flatten(s)?;
    let mut i = 0;
    Ok(start.iter().all(|&c| {
        i += 1;
        cx.code_unit_at(flat, i - 1) == Some(u16::from(c))
    }))
}

/// The first `decodeURIComponent` of the realm.
fn decode<'s>(cx: &mut Cx<'s>, data: Data<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let f = data.item(cx, Item::DecodeUriComponent as u64);
    let text = cx.call(f, Local::undefined(), &[v])?;
    cx.to_string(text)
}

// ---- fileURLToPath ---------------------------------------------------------------------------------------

/// `options?.windows ?? process.platform === 'win32'` as a boolean.
fn windows_option<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<bool> {
    let windows = match options.is_undefined_or_null() {
        true => Local::undefined(),
        false => cx.get_v(options, "windows")?,
    };
    Ok(match windows.is_undefined_or_null() {
        true => cfg!(windows),
        false => cx.to_boolean(windows),
    })
}

/// node's `isURL(self)`: an object of another implementation has the same properties; the URL of
/// `url.parse` has `auth` and `path` too.
fn looks_like_url<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    if v.is_undefined_or_null() {
        return Ok(false);
    }
    for key in ["href", "protocol"] {
        let part = cx.get_v(v, key)?;
        if !cx.to_boolean(part) {
            return Ok(false);
        }
    }
    for key in ["auth", "path"] {
        if !cx.get_v(v, key)?.is_undefined() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `fileURLToPath(path, options)`.
fn file_url_to_path<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    call_or_new(cx, nt, |cx| path_of_file_url(cx, &args))
}

fn path_of_file_url<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s>> {
    let data = Data::of(cx, args)?;
    let windows = windows_option(cx, args.get(1))?;
    let url = match args.get(0).as_string() {
        Some(text) => url_of_text(cx, data, text)?.o.into(),
        None => args.get(0),
    };
    if !args.get(0).is_string() && !looks_like_url(cx, url)? {
        let of = [&["string"][..], &["URL"]];
        return Err(bad_arg(cx, "path", of, url));
    }
    let protocol = cx.get_v(url, "protocol")?;
    let is_file = match protocol.as_string() {
        Some(protocol) => cx.string_len(protocol) == 5 && starts_with(cx, protocol, b"file:")?,
        None => false,
    };
    if !is_file {
        let text = "The URL must be of scheme file";
        return Err(plain(cx, Code::InvalidUrlScheme, text));
    }
    let host = cx.get_v(url, "hostname")?;
    let no_host = host
        .as_string()
        .is_some_and(|host| cx.string_len(host) == 0);
    if !windows && !no_host {
        let text = format!(
            "File URL host must be \"localhost\" or empty on {}",
            platform()
        );
        return Err(plain(cx, Code::InvalidFileUrlHost, &text));
    }
    let path = cx.get_v(url, "pathname")?;
    let (escaped, separator) = match path.as_string() {
        Some(text) => separators(cx, text, windows)?,
        None => (false, separator_of_object(cx, path, windows)?),
    };
    if separator {
        let reason = match windows {
            true => "must not include encoded \\ or / characters",
            false => "must not include encoded / characters",
        };
        return Err(bad_path(cx, reason, url));
    }
    let (text, escaped) = match path.as_string() {
        Some(text) => (text, escaped),
        None => {
            let text = cx.to_string(path)?;
            (text, separators(cx, text, windows)?.0)
        }
    };
    if !windows {
        return match escaped {
            true => Ok(decode(cx, data, path)?.into()),
            false => Ok(path),
        };
    }
    let text = with_separator(cx, text)?;
    let text = match escaped {
        true => decode(cx, data, text.into())?,
        false => text,
    };
    if !no_host {
        // node: "If hostname is set, then we have a UNC path. Pass the hostname through domainToUnicode
        // just in case it is an IDN using punycode encoding."
        let host = cx.to_string(host)?;
        let host = domain_text(cx, host, true)?;
        let host = cx.to_string(host)?;
        let two = cx.new_string("\\\\")?;
        return Ok(cx.concat_all(&[two, host, text])?.into());
    }
    // node: "Otherwise, it's a local path that requires a drive letter"
    let flat = cx.flatten(text)?;
    let letter = cx.code_unit_at(flat, 1).map_or(0, |c| c | 0x20);
    let is_letter = (u16::from(b'a')..=u16::from(b'z')).contains(&letter);
    if !is_letter || cx.code_unit_at(flat, 2) != Some(u16::from(b':')) {
        return Err(bad_path(cx, "must be absolute", url));
    }
    let len = cx.string_len(text);
    Ok(cx.substring(text, 1, len)?.into())
}

/// node's `ERR_INVALID_FILE_URL_PATH`: `input` is the URL.
fn bad_path<'s>(cx: &mut Cx<'s>, reason: &str, url: Local<'s>) -> Throw {
    let text = units(&format!("File URL path {reason}"));
    coded(cx, Code::InvalidFileUrlPath, &text, &[("input", url)])
}

/// Whether the path has a `%`, and whether it has an escape of `/` (with `windows` also of `\`).
fn separators<'s>(
    cx: &mut Cx<'s>,
    path: Local<'s, JsString>,
    windows: bool,
) -> JsResult<(bool, bool)> {
    with_text(cx, path, |bytes| {
        let is_separator = |c: &[u8; 3]| match c {
            [b'%', b'2', b'f' | b'F'] => true,
            [b'%', b'5', b'c' | b'C'] => windows,
            _ => false,
        };
        (
            bytes.contains(&b'%'),
            bytes.array_windows::<3>().any(is_separator),
        )
    })
}

/// The loop of node over a pathname that is no string (an object that looks like a URL can have one): whether
/// it finds an escape of [`separators`]. It reads the length and the items, and the code units of the text.
fn separator_of_object<'s>(cx: &mut Cx<'s>, path: Local<'s>, windows: bool) -> JsResult<bool> {
    let is = |cx: &mut Cx<'s>, at: u64, c: &[u8; 1]| -> JsResult<bool> {
        match item(cx, path, at)?.as_string() {
            Some(s) => Ok(cx.string_len(s) == 1 && starts_with(cx, s, c)?),
            None => Ok(false),
        }
    };
    let mut at = 0;
    while is_below(cx, at, path)? {
        if is(cx, at, b"%")? {
            let text = cx.to_string(path)?;
            let flat = cx.flatten(text)?;
            let third = cx.code_unit_at(flat, at as usize + 2).unwrap_or(0) | 0x20;
            if is(cx, at + 1, b"2")? && third == u16::from(b'f')
                || windows && is(cx, at + 1, b"5")? && third == u16::from(b'c')
            {
                return Ok(true);
            }
        }
        at += 1;
    }
    Ok(false)
}

/// `path` with `\` for each `/`.
fn with_separator<'s>(cx: &mut Cx<'s>, path: Local<'s, JsString>) -> JsResult<Local<'s, JsString>> {
    let flat = cx.flatten(path)?;
    let len = cx.string_len(flat);
    let mut text: Vec<u16> = Vec::with_capacity(len);
    cx.push_code_units(flat, 0, len, &mut text);
    for c in &mut text {
        if *c == u16::from(b'/') {
            *c = u16::from(b'\\');
        }
    }
    cx.new_string_utf16(&text)
}

// ---- pathToFileURL ---------------------------------------------------------------------------------------

/// `pathToFileURL(path, options)`.
fn path_to_file_url_method<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    call_or_new(cx, nt, |cx| url_of_path(cx, &args))
}

fn url_of_path<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s>> {
    let data = Data::of(cx, args)?;
    let Some(path) = args.get(0).as_string() else {
        let of = [&["string"][..], &[]];
        return Err(bad_arg(cx, "path", of, args.get(0)));
    };
    let windows = windows_option(cx, args.get(1))?;
    let text = cx.to_rust_string(path)?;
    let is_unc = windows && text.starts_with("\\\\");
    let mut resolved = match is_unc {
        true => text.clone(),
        false => path_resolve(cx, &text, windows)?,
    };
    if windows && resolved.starts_with("\\\\") {
        // node: "UNC path format: \\server\share\resource. Handle extended UNC path and standard UNC
        // path. "\\?\UNC\" path prefix should be ignored."
        let start = match resolved.starts_with("\\\\?\\UNC\\") {
            true => 8,
            false => 2,
        };
        let rest = resolved.get(start..).unwrap_or_default();
        let (host, share) = match rest.find('\\') {
            Some(at) if start + at != 2 => rest.split_at(at),
            found => {
                let reason = match found {
                    Some(_) => "Empty UNC servername",
                    None => "Missing UNC resource path",
                };
                let whole = match is_unc {
                    true => path,
                    false => cx.new_string(&resolved)?,
                };
                return Err(bad_path_value(cx, whole, reason));
            }
        };
        return file_url(cx, data, share, true, Some(host));
    }
    // node: "path.resolve strips trailing slashes so we must add them back"
    if (text.ends_with('/') || windows && text.ends_with('\\'))
        && !resolved.ends_with(std::path::MAIN_SEPARATOR)
    {
        resolved.push('/');
    }
    file_url(cx, data, &resolved, windows, None)
}

/// node's `ERR_INVALID_ARG_VALUE` for `path`.
fn bad_path_value<'s>(cx: &mut Cx<'s>, path: Local<'s, JsString>, reason: &str) -> Throw {
    let shown = match inspect_with(cx, path.into(), Local::undefined()) {
        Ok(shown) => shown,
        Err(t) => return t,
    };
    let mut text = units(&format!("The argument 'path' {reason}. Received "));
    let mut shown = units(&shown);
    let cut = shown.len() > 128;
    shown.truncate(128);
    text.append(&mut shown);
    push(&mut text, if cut { "..." } else { "" });
    coded(cx, Code::InvalidArgValue, &text, &[])
}

/// The URL of the resolved `path` (node's binding `PathToFileURL`).
fn file_url<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    path: &str,
    windows: bool,
    host: Option<&str>,
) -> JsResult<Local<'s>> {
    let base = match path_to_file_url(path.as_bytes(), windows, host.map(str::as_bytes)) {
        FileUrl::Url(url) => {
            let href = cx.new_string(url.href())?;
            let fields = fields_of(href.into(), url.components(), url.scheme_type());
            return Ok(new_url_object(cx, data, None, &fields)?.o.into());
        }
        FileUrl::BadPath => None,
        FileUrl::BadHost => host,
    };
    let input = cx.new_string(path)?;
    let base = match base {
        Some(base) => Some(cx.new_string(base)?),
        None => None,
    };
    Err(invalid_url(cx, input, base))
}

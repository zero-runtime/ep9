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
// Ported for ep9 from Node.js lib/url.js, lib/internal/url.js (fileURLToPathBuffer and protocol
// sets), src/node_url.cc (Format) and src/node_util.cc (IsInsideNodeModules) (v24.22.1).

//! The legacy half of `node:url` (`Url`, `parse`, `format`, `resolve`, `resolveObject`) and
//! `fileURLToPathBuffer` in Rust as tables of host functions (`ep9_vm::HostTable`): a port of
//! node v24.22.1's `lib/url.js` and `lib/internal/url.js` (MIT, THIRD-PARTY-LICENSE "Node.js").
//!
//! ```text
//!  Url          function_class (callable with or without `new`; writable `prototype`)
//!               instances have the 12 visible fields of node in order, built from a model object
//!               (`Cx::new_object_from`) when no prototype setter shadows any field
//!  url.parse    fast pure-Rust path for ASCII/Latin-1 strings when Url.prototype.{parse,parseHost,
//!               format} are untouched; full JS-step path for subclasses, proxies and replaced members
//!  url.format   WHATWG URL -> ep9_url::parse directly in Rust (no JS URL allocation);
//!               legacy object -> Url.prototype.format (fast path on model shape)
//! ```
//!
//! All 6 pattern checks of node's `lib/url.js` are plain hand-written scanners (no regular
//! expressions). No JS file runs for this module.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, ErrorKind, FlatStr, HostTable, IntrinsicId, JsKey, JsObject, JsResult, JsStr,
    JsString, Local, PropAttrs, PropertyDescriptor, Throw, ToPrimitiveHint,
};

use super::buffer::ViewBytes;
use super::buffer::check::old_kind;
use super::crypto::calls;
use super::errors::{self, Code, Text, Word};
use super::querystring::{
    NO_ESCAPE_AUTH, decode_uri_component_str, encode_str_value, enumerable_own_keys,
    is_all_untouched, parse_default, parse_default_tracked, parse_value_default, stringify_default,
};
use super::{get, process};

/// Stack trace file name for `lib/url.js` functions.
const FILE_URL: &str = "node:url";
/// Stack trace file name for `lib/internal/url.js` (`fileURLToPathBuffer`).
const FILE_INTERNAL_URL: &str = "node:internal/url";

/// The 12 visible own fields of a `Url` object, in node's exact order (`lib/url.js:76-89`).
const FIELD_NAMES: [&str; 12] = [
    "protocol", "slashes", "auth", "host", "port", "hostname", "hash", "search", "query",
    "pathname", "path", "href",
];

#[derive(Clone, Copy)]
#[repr(usize)]
enum UrlField {
    Protocol = 0,
    Slashes = 1,
    Auth = 2,
    Host = 3,
    Port = 4,
    Hostname = 5,
    Hash = 6,
    Search = 7,
    Query = 8,
    Pathname = 9,
    Path = 10,
    Href = 11,
}

const NUM_FIELDS: usize = 12;

/// Record slots (closure data of every host function of this module).
const KEEP: u64 = 0;
const WHATWG_URL: u64 = 1;
const URL_CTOR: u64 = 2;
const FIRST_PROTO: u64 = 3;
const LIKE_URL: u64 = 4;
const FREE_URL: u64 = 5;
const FIRST_PARSE: u64 = 6;
const FIRST_FORMAT: u64 = 7;
const FIRST_RESOLVE: u64 = 8;
const FIRST_RESOLVE_OBJ: u64 = 9;
const FIRST_PARSE_HOST: u64 = 10;
const KEY_PROTOTYPE: u64 = 11;
const KEY_PARSE: u64 = 12;
const KEY_FORMAT: u64 = 13;
const KEY_RESOLVE: u64 = 14;
const KEY_RESOLVE_OBJ: u64 = 15;
const KEY_PARSE_HOST: u64 = 16;
const WARNED_PARSE: u64 = 17;
const WARN_INVALID_PORT: u64 = 18;
const TO_LOWER_CASE: u64 = 19;
const EMPTY_STR: u64 = 20;
const SLASH_STR: u64 = 21;
const DOMAIN_TO_UNICODE: u64 = 22;
const FIELDS_START: u64 = 23;
const SLOTS: usize = FIELDS_START as usize + NUM_FIELDS;

/// Export keys returned by [`older_url`], in order.
const OLDER_KEYS: [&str; 6] = [
    "Url",
    "parse",
    "resolve",
    "resolveObject",
    "format",
    "fileURLToPathBuffer",
];

const HOSTNAME_MAX_LEN: usize = 255;

old_kind! {
    parse_fn => proto_parse;
    format_fn => proto_format;
    resolve_fn => proto_resolve;
    resolve_object_fn => proto_resolve_object;
    parse_host_fn => proto_parse_host;
    url_parse_fn => url_parse;
    url_resolve_fn => url_resolve;
    url_resolve_object_fn => url_resolve_object;
    url_format_fn => url_format;
    file_url_to_path_buffer_fn => file_url_to_path_buffer;
}

fn url_class_table(t: &mut HostTable) {
    t.file(FILE_URL);
    t.function_class("Url", 0, url_ctor);
    let all = PropAttrs::ALL;
    t.method("parse", 3, parse_fn).attrs(all).constructs();
    t.method("format", 0, format_fn).attrs(all).constructs();
    t.method("resolve", 1, resolve_fn).attrs(all).constructs();
    t.method("resolveObject", 1, resolve_object_fn)
        .attrs(all)
        .constructs();
    t.method("parseHost", 0, parse_host_fn)
        .attrs(all)
        .constructs();
}

fn exports_url_table(t: &mut HostTable) {
    t.file(FILE_URL);
    let all = PropAttrs::ALL;
    t.method("parse", 3, url_parse_fn)
        .named("urlParse")
        .attrs(all)
        .constructs();
    t.method("resolve", 2, url_resolve_fn)
        .named("urlResolve")
        .attrs(all)
        .constructs();
    t.method("resolveObject", 2, url_resolve_object_fn)
        .named("urlResolveObject")
        .attrs(all)
        .constructs();
    t.method("format", 2, url_format_fn)
        .named("urlFormat")
        .attrs(all)
        .constructs();
}

fn exports_internal_table(t: &mut HostTable) {
    t.file(FILE_INTERNAL_URL);
    t.method("fileURLToPathBuffer", 1, file_url_to_path_buffer_fn)
        .attrs(PropAttrs::ALL)
        .constructs();
}

#[inline(never)]
fn record_set<'s>(cx: &mut Cx<'s>, record: Local<'s>, i: u64, v: Local<'s>) -> JsResult<()> {
    if cx.set_dense_item(record, i, v) {
        return Ok(());
    }
    let Some(o) = record.as_object() else {
        return Err(calls::type_error(
            cx,
            "ep9_rt: url_legacy record is not an object",
        ));
    };
    cx.create_data_property_index_or_throw(o, i, v)
}

/// Builds the legacy half of `node:url` (`Url`, `parse`, `resolve`, `resolveObject`, `format`,
/// `fileURLToPathBuffer`) as host tables. `record` is the object made by `web/url/node_url.rs`
/// (which holds `URL` and `domainToUnicode`).
#[inline(never)]
pub(crate) fn older_url<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    record: Local<'s, JsObject>,
) -> JsResult<[(&'static str, Local<'s>); 6]> {
    let data = cx.new_record(&[Local::undefined(); SLOTS]);
    let data_v: Local<'s> = data.into();
    let whatwg_url = calls::read(cx, record.into(), "URL")?;
    let domain_to_unicode = calls::read(cx, record.into(), "domainToUnicode")?;
    let class = cx.new_host_class(url_class_table, data, None)?;
    let proto_val = calls::read(cx, class.into(), "prototype")?;
    let Some(proto) = proto_val.as_object() else {
        return Err(calls::type_error(cx, "ep9_rt: Url has no prototype"));
    };

    record_set(cx, data_v, KEEP, k.into())?;
    record_set(cx, data_v, WHATWG_URL, whatwg_url)?;
    record_set(cx, data_v, URL_CTOR, class.into())?;
    record_set(cx, data_v, FIRST_PROTO, proto.into())?;
    record_set(cx, data_v, WARNED_PARSE, Local::boolean(false))?;
    record_set(cx, data_v, WARN_INVALID_PORT, Local::boolean(true))?;
    let empty_s = calls::text(cx, "")?;
    record_set(cx, data_v, EMPTY_STR, empty_s)?;
    let slash_s = calls::text(cx, "/")?;
    record_set(cx, data_v, SLASH_STR, slash_s)?;
    record_set(cx, data_v, DOMAIN_TO_UNICODE, domain_to_unicode)?;

    let str_proto = cx.intrinsic(IntrinsicId::StringPrototype);
    let to_lower = calls::read(cx, str_proto.into(), "toLowerCase")?;
    record_set(cx, data_v, TO_LOWER_CASE, to_lower)?;

    for (slot, name) in [
        (KEY_PROTOTYPE, "prototype"),
        (KEY_PARSE, "parse"),
        (KEY_FORMAT, "format"),
        (KEY_RESOLVE, "resolve"),
        (KEY_RESOLVE_OBJ, "resolveObject"),
        (KEY_PARSE_HOST, "parseHost"),
    ] {
        let key = cx.key(name);
        record_set(cx, data_v, slot, key.into())?;
    }
    for (slot, name) in [
        (FIRST_PARSE, "parse"),
        (FIRST_FORMAT, "format"),
        (FIRST_RESOLVE, "resolve"),
        (FIRST_RESOLVE_OBJ, "resolveObject"),
        (FIRST_PARSE_HOST, "parseHost"),
    ] {
        let f = calls::read(cx, proto.into(), name)?;
        record_set(cx, data_v, slot, f)?;
    }

    let dummy = cx.key("protocol");
    let mut template_fields = [(dummy, Local::null()); NUM_FIELDS];
    for (i, &name) in FIELD_NAMES.iter().enumerate() {
        let key = cx.key(name);
        record_set(cx, data_v, FIELDS_START + i as u64, key.into())?;
        if let Some(slot) = template_fields.get_mut(i) {
            slot.0 = key;
        }
    }
    let like = cx.new_template(proto, &template_fields);
    record_set(cx, data_v, LIKE_URL, like.into())?;

    let holder = cx.new_object_with_proto(Local::null());
    cx.define_host_members(holder, exports_url_table, data)?;
    cx.define_host_members(holder, exports_internal_table, data)?;

    let out: [(&'static str, Local<'s>); 6] = [
        (OLDER_KEYS[0], class.into()),
        (OLDER_KEYS[1], calls::read(cx, holder.into(), "parse")?),
        (OLDER_KEYS[2], calls::read(cx, holder.into(), "resolve")?),
        (
            OLDER_KEYS[3],
            calls::read(cx, holder.into(), "resolveObject")?,
        ),
        (OLDER_KEYS[4], calls::read(cx, holder.into(), "format")?),
        (
            OLDER_KEYS[5],
            calls::read(cx, holder.into(), "fileURLToPathBuffer")?,
        ),
    ];
    Ok(out)
}

#[inline(never)]
fn truthy(cx: &Cx<'_>, v: Local<'_>) -> bool {
    cx.to_boolean(v)
}

#[inline(never)]
fn to_str<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    cx.to_string(v)
}

#[inline(never)]
fn put_key<'s>(cx: &mut Cx<'s>, o: Local<'s>, key: Local<'s, JsKey>, v: Local<'s>) -> JsResult<()> {
    cx.put(o, key, v)
}

#[inline(never)]
fn sub_str<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    from: usize,
    to: usize,
) -> JsResult<Local<'s, JsString>> {
    cx.substring(s, from, to)
}

#[inline(never)]
fn new_latin1<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> JsResult<Local<'s, JsString>> {
    cx.new_string_latin1(bytes)
}

/// Handle to the `url_legacy` module record.
#[derive(Clone, Copy)]
struct UrlLegacyLib<'s> {
    record: Local<'s>,
}

impl<'s> UrlLegacyLib<'s> {
    #[inline]
    fn of(cx: &Cx<'s>, args: &Args<'s>) -> UrlLegacyLib<'s> {
        UrlLegacyLib {
            record: cx.closure_data(args.callee()),
        }
    }

    #[inline(always)]
    fn slot(self, cx: &Cx<'s>, i: u64) -> Local<'s> {
        self.record
            .as_object()
            .and_then(|r| cx.dense_element(r, i))
            .unwrap_or(Local::undefined())
    }

    #[inline(never)]
    fn key(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Local<'s, JsKey>> {
        match cx.as_key(self.slot(cx, i)) {
            Some(k) => Ok(k),
            None => Err(calls::type_error(
                cx,
                "ep9_rt: url_legacy record has no key",
            )),
        }
    }

    #[inline(never)]
    fn field_key(self, cx: &mut Cx<'s>, f: UrlField) -> JsResult<Local<'s, JsKey>> {
        self.key(cx, FIELDS_START + f as u64)
    }

    #[inline(never)]
    fn keep(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        match self.slot(cx, KEEP).as_object() {
            Some(k) => Ok(k),
            None => Err(calls::type_error(
                cx,
                "ep9_rt: url_legacy record has no keep table",
            )),
        }
    }

    #[inline(always)]
    fn like_url(self, cx: &Cx<'s>) -> Option<Local<'s, JsObject>> {
        self.slot(cx, LIKE_URL).as_object()
    }

    /// True if writing the 12 fields on a new `Url` creates plain own data properties without
    /// triggering any prototype setter or read-only inherited property. Cached by `prototype_changes`.
    #[inline]
    fn is_free(self, cx: &mut Cx<'s>, model: Local<'s, JsObject>) -> bool {
        let seen = self.slot(cx, FREE_URL);
        let is_fresh = |now: u32| Local::number(f64::from(now)).is_same_bits(&seen);
        cx.prototype_changes().is_some_and(is_fresh) || self.check_free(cx, model)
    }

    #[inline(never)]
    fn check_free(self, cx: &mut Cx<'s>, model: Local<'s, JsObject>) -> bool {
        let Ok(above) = cx.get_prototype_of(model) else {
            return false;
        };
        if let Some(above) = above.as_object() {
            for i in 0..NUM_FIELDS {
                let Some(key) = cx.field_key(model, i) else {
                    return false;
                };
                if !cx.reads_undefined(above, key) {
                    return false;
                }
            }
        }
        if let Some(now) = cx.prototype_changes() {
            let _ = record_set(cx, self.record, FREE_URL, Local::number(f64::from(now)));
        }
        true
    }

    /// True when `Url.prototype` is still `FIRST_PROTO` and `parse`, `parseHost`, `format` on it
    /// are still our initial host functions.
    #[inline(never)]
    fn has_plain_parse_chain(self, cx: &mut Cx<'s>) -> JsResult<bool> {
        let Some(ctor) = self.slot(cx, URL_CTOR).as_object() else {
            return Ok(false);
        };
        let Some(proto) = self.slot(cx, FIRST_PROTO).as_object() else {
            return Ok(false);
        };
        let k_proto = self.key(cx, KEY_PROTOTYPE)?;
        let k_parse = self.key(cx, KEY_PARSE)?;
        let k_parse_host = self.key(cx, KEY_PARSE_HOST)?;
        let k_format = self.key(cx, KEY_FORMAT)?;
        Ok(cx.own_is_as(ctor, k_proto, proto, false)
            && cx.own_is_as(proto, k_parse, self.slot(cx, FIRST_PARSE), false)
            && cx.own_is_as(proto, k_parse_host, self.slot(cx, FIRST_PARSE_HOST), false)
            && cx.own_is_as(proto, k_format, self.slot(cx, FIRST_FORMAT), false))
    }

    /// Reads field `f` from `this`, using `field_of` when `this` has the `like_url` shape.
    #[inline(never)]
    fn get_field(self, cx: &mut Cx<'s>, this: Local<'s>, f: UrlField) -> JsResult<Local<'s>> {
        if let Some(like) = self.like_url(cx)
            && let Some(v) = cx.field_of(this, like, f as usize)
        {
            return Ok(v);
        }
        let key = self.field_key(cx, f)?;
        calls::read_key(cx, this, key)
    }

    /// Writes field `f` on `this`, using `set_field_of` when `this` has the `like_url` shape.
    #[inline(never)]
    fn set_field(
        self,
        cx: &mut Cx<'s>,
        this: Local<'s>,
        f: UrlField,
        v: Local<'s>,
    ) -> JsResult<()> {
        if let Some(like) = self.like_url(cx)
            && cx.set_field_of(this, like, f as usize, v)
        {
            return Ok(());
        }
        let key = self.field_key(cx, f)?;
        put_key(cx, this, key, v)
    }

    /// Creates a fresh `new Url()` with all 12 fields set to `null`.
    #[inline(never)]
    fn new_empty_url(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        if let Some(like) = self.like_url(cx)
            && let Some(ctor) = self.slot(cx, URL_CTOR).as_object()
            && let Some(proto) = self.slot(cx, FIRST_PROTO).as_object()
        {
            let k_proto = self.key(cx, KEY_PROTOTYPE)?;
            if cx.own_is_as(ctor, k_proto, proto, false)
                && self.is_free(cx, like)
                && let Some(o) = cx.new_object_from(like, &[Local::null(); NUM_FIELDS])
            {
                return Ok(o);
            }
        }
        let ctor = self.slot(cx, URL_CTOR);
        cx.construct(ctor, &[], ctor)
    }
}

// ---- Url constructor (lib/url.js:76-89) ----------------------------------------------------------

/// `Url()`: with `new` constructs an object with the 12 `null` fields; without `new` assigns
/// the 12 `null` fields onto `this` (`function_class` form, as in node).
#[inline(never)]
fn url_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let lib = UrlLegacyLib::of(cx, &args);
    let Some(target) = new_target.as_object() else {
        for i in 0..NUM_FIELDS {
            let key = lib.key(cx, FIELDS_START + i as u64)?;
            put_key(cx, this, key, Local::null())?;
        }
        return Ok(Local::undefined());
    };
    if target.is_same_bits(&args.callee())
        && let Some(like) = lib.like_url(cx)
        && let Some(proto) = lib.slot(cx, FIRST_PROTO).as_object()
    {
        let k_proto = lib.key(cx, KEY_PROTOTYPE)?;
        if cx.own_is_as(target, k_proto, proto, false)
            && lib.is_free(cx, like)
            && let Some(o) = cx.new_object_from(like, &[Local::null(); NUM_FIELDS])
        {
            return Ok(o.into());
        }
    }
    let o = cx.ordinary_create_from_constructor(target, IntrinsicId::ObjectPrototype)?;
    for i in 0..NUM_FIELDS {
        let key = lib.key(cx, FIELDS_START + i as u64)?;
        put_key(cx, o.into(), key, Local::null())?;
    }
    Ok(o.into())
}

// ---- protocol sets & hand-written scanners (no regexes) ------------------------------------------

#[inline]
fn is_hostless_protocol_bytes(s: &[u8]) -> bool {
    s == b"javascript" || s == b"javascript:"
}

#[inline(never)]
fn is_slashed_protocol_bytes(s: &[u8]) -> bool {
    matches!(
        s,
        b"http"
            | b"http:"
            | b"https"
            | b"https:"
            | b"ftp"
            | b"ftp:"
            | b"gopher"
            | b"gopher:"
            | b"file"
            | b"file:"
            | b"ws"
            | b"ws:"
            | b"wss"
            | b"wss:"
    )
}

#[inline(never)]
fn u16_to_ascii_buf(units: &[u16], buf: &mut [u8; 11]) -> Option<usize> {
    if units.len() > buf.len() {
        return None;
    }
    for (i, &c) in units.iter().enumerate() {
        if c >= 0x80 {
            return None;
        }
        if let Some(slot) = buf.get_mut(i) {
            *slot = c as u8;
        }
    }
    Some(units.len())
}

fn is_slashed_protocol_u16(units: &[u16]) -> bool {
    let mut buf = [0u8; 11];
    u16_to_ascii_buf(units, &mut buf)
        .is_some_and(|n| is_slashed_protocol_bytes(buf.get(..n).unwrap_or_default()))
}

fn is_hostless_protocol_u16(units: &[u16]) -> bool {
    let mut buf = [0u8; 11];
    u16_to_ascii_buf(units, &mut buf)
        .is_some_and(|n| is_hostless_protocol_bytes(buf.get(..n).unwrap_or_default()))
}

/// ECMAScript RegExp `\s` (WhiteSpace + LineTerminator).
#[inline]
fn is_js_whitespace(c: u16) -> bool {
    matches!(
        c,
        0x0009..=0x000D
            | 0x0020
            | 0x00A0
            | 0x1680
            | 0x2000..=0x200A
            | 0x2028
            | 0x2029
            | 0x202F
            | 0x205F
            | 0x3000
            | 0xFEFF
    )
}

#[inline]
fn is_trim_ws(c: u16) -> bool {
    c < 33 || c == 0x00A0 || c == 0xFEFF
}

/// Plain scanner for `/^[a-z0-9.+-]+:/i`. Returns end index (inclusive of `:`) on match.
#[inline(never)]
fn scan_protocol_u16(slice: &[u16]) -> Option<usize> {
    let mut i = 0;
    while let Some(&c) = slice.get(i) {
        if matches!(c, 0x30..=0x39 | 0x41..=0x5A | 0x61..=0x7A | 0x2E | 0x2B | 0x2D) {
            i += 1;
        } else if i > 0 && c == u16::from(b':') {
            return Some(i + 1);
        } else {
            return None;
        }
    }
    None
}

/// Plain scanner for `/:[0-9]*$/`. Returns start index of `:` on match.
#[inline(never)]
fn scan_port_suffix_u16(slice: &[u16]) -> Option<usize> {
    let mut i = slice.len();
    while i > 0 {
        let c = slice.get(i - 1).copied().unwrap_or(0);
        if (0x30..=0x39).contains(&c) {
            i -= 1;
        } else if c == u16::from(b':') {
            return Some(i - 1);
        } else {
            return None;
        }
    }
    None
}

#[inline(never)]
fn scan_port_suffix_js(units: JsStr<'_>) -> Option<usize> {
    match units {
        JsStr::Latin1(bytes) => {
            let mut i = bytes.len();
            while i > 0 {
                let b = bytes.get(i - 1).copied().unwrap_or(0);
                if b.is_ascii_digit() {
                    i -= 1;
                } else if b == b':' {
                    return Some(i - 1);
                } else {
                    return None;
                }
            }
            None
        }
        JsStr::Utf16(u) => scan_port_suffix_u16(u),
    }
}

/// Plain scanner for `/^\/\/[^@/]+@[^@/]+/`.
#[inline(never)]
fn matches_host_pattern_u16(slice: &[u16]) -> bool {
    if slice.len() < 5
        || slice.first() != Some(&u16::from(b'/'))
        || slice.get(1) != Some(&u16::from(b'/'))
    {
        return false;
    }
    let mut i = 2;
    while let Some(&c) = slice.get(i) {
        if c == u16::from(b'@') {
            break;
        }
        if c == u16::from(b'/') {
            return false;
        }
        i += 1;
    }
    if i == 2 || i + 1 >= slice.len() {
        return false;
    }
    let after = slice.get(i + 1).copied().unwrap_or(0);
    after != u16::from(b'@') && after != u16::from(b'/')
}

/// Plain scanner for `/^(\/\/?(?!\/)[^?\s]*)(\?[^\s]*)?$/`.
/// Returns `Some((group1_end, has_query))` on match.
#[inline(never)]
fn scan_simple_path_u16(slice: &[u16]) -> Option<(usize, bool)> {
    let len = slice.len();
    if len == 0 || slice.first() != Some(&u16::from(b'/')) {
        return None;
    }
    let start = if len >= 2 && slice.get(1) == Some(&u16::from(b'/')) {
        if len >= 3 && slice.get(2) == Some(&u16::from(b'/')) {
            return None;
        }
        2
    } else {
        1
    };
    let mut i = start;
    while let Some(&c) = slice.get(i) {
        if c == u16::from(b'?') {
            if slice
                .get(i + 1..)
                .unwrap_or_default()
                .iter()
                .any(|&u| is_js_whitespace(u))
            {
                return None;
            }
            return Some((i, true));
        }
        if is_js_whitespace(c) {
            return None;
        }
        i += 1;
    }
    Some((len, false))
}

/// Plain check for `forbiddenHostChars` / `forbiddenHostCharsIpv6`.
#[inline]
fn is_forbidden_host_char(c: u16, ipv6: bool) -> bool {
    if c > 0x7C {
        return false;
    }
    match c as u8 {
        0x00 | 0x09 | 0x0A | 0x0D | b' ' | b'#' | b'%' | b'/' | b'<' | b'>' | b'?' | b'@'
        | b'\\' | b'^' | b'|' => true,
        b':' | b'[' | b']' => !ipv6,
        _ => false,
    }
}

/// Escape text for RFC 2396 delimiters and unwise characters (`lib/url.js:741-754`).
#[inline]
fn auto_escape_code(c: u16) -> Option<&'static [u8; 3]> {
    match c {
        0x09 => Some(b"%09"),
        0x0A => Some(b"%0A"),
        0x0D => Some(b"%0D"),
        0x20 => Some(b"%20"),
        0x22 => Some(b"%22"),
        0x27 => Some(b"%27"),
        0x3C => Some(b"%3C"),
        0x3E => Some(b"%3E"),
        0x5C => Some(b"%5C"),
        0x5E => Some(b"%5E"),
        0x60 => Some(b"%60"),
        0x7B => Some(b"%7B"),
        0x7C => Some(b"%7C"),
        0x7D => Some(b"%7D"),
        _ => None,
    }
}

#[cold]
#[inline(never)]
fn auto_escape_u16(input: &[u16]) -> Option<Vec<u16>> {
    let first = input.iter().position(|&c| auto_escape_code(c).is_some())?;
    let mut out: Vec<u16> = Vec::with_capacity(input.len() + 16);
    out.extend_from_slice(input.get(..first).unwrap_or_default());
    for &c in input.get(first..).unwrap_or_default() {
        match auto_escape_code(c) {
            Some(esc) => {
                for &b in esc {
                    out.push(u16::from(b));
                }
            }
            None => out.push(c),
        }
    }
    Some(out)
}

#[inline]
fn is_ipv6_u16(s: &[u16]) -> bool {
    s.len() >= 2 && s.first() == Some(&u16::from(b'[')) && s.last() == Some(&u16::from(b']'))
}

// ---- warnings & errors ---------------------------------------------------------------------------

/// `src/node_util.cc` `IsInsideNodeModules(limit)`: whether the nearest JS frame with a file path
/// (ignoring `node:` and `<...>`), one of the first `limit`, is inside a `node_modules` folder.
pub(super) fn is_inside_node_modules(cx: &Cx<'_>, limit: usize) -> bool {
    let folders = [
        "/node_modules/",
        "\\node_modules\\",
        "/node_modules\\",
        "\\node_modules/",
    ];
    let (mut seen, mut inside) = (0, false);
    cx.each_running_file(|file| {
        seen += 1;
        let is_file = !file.starts_with("node:") && !file.starts_with('<');
        inside = is_file && folders.iter().any(|folder| file.contains(folder));
        !is_file && seen < limit
    });
    inside
}

#[cold]
#[inline(never)]
fn emit_dep0169<'s>(cx: &mut Cx<'s>, lib: UrlLegacyLib<'s>) -> JsResult<()> {
    if is_inside_node_modules(cx, 4) {
        return Ok(());
    }
    record_set(cx, lib.record, WARNED_PARSE, Local::boolean(true))?;
    let k = lib.keep(cx)?;
    let proc_obj = get(cx, k, "node:process")?;
    let emit = calls::read(cx, proc_obj, "emitWarning")?;
    let msg = calls::text(
        cx,
        "`url.parse()` behavior is not standardized and prone to \
         errors that have security implications. Use the WHATWG URL API \
         instead. CVEs are not issued for `url.parse()` vulnerabilities.",
    )?;
    let kind = calls::text(cx, "DeprecationWarning")?;
    let code = calls::text(cx, "DEP0169")?;
    calls::call_as(
        cx,
        emit,
        proc_obj,
        "process.emitWarning",
        &[msg, kind, code],
    )?;
    Ok(())
}

#[cold]
#[inline(never)]
fn emit_dep0170<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    url: Local<'s, JsString>,
) -> JsResult<()> {
    if lib.slot(cx, WARN_INVALID_PORT).as_bool() != Some(true) {
        return Ok(());
    }
    let k = lib.keep(cx)?;
    let proc_obj = get(cx, k, "node:process")?;
    let emit = calls::read(cx, proc_obj, "emitWarning")?;
    let p1 = cx.new_string("The URL ")?;
    let p2 = cx.new_string(" is invalid. Future versions of Node.js will throw an error.")?;
    let detail = cx.concat_all(&[p1, url, p2])?;
    let kind = calls::text(cx, "DeprecationWarning")?;
    let code = calls::text(cx, "DEP0170")?;
    calls::call_as(
        cx,
        emit,
        proc_obj,
        "process.emitWarning",
        &[detail.into(), kind, code],
    )?;
    record_set(cx, lib.record, WARN_INVALID_PORT, Local::boolean(false))?;
    Ok(())
}

/// Throws a NodeError of `code` with message `msg` and own property `input` before `message`
/// (exact own key order `['stack', 'code', 'input', 'message']`, matching node 24.22.1).
#[cold]
#[inline(never)]
fn throw_with_input<'s>(cx: &mut Cx<'s>, code: Code, msg: &str, input: Local<'s>) -> Throw {
    let make = |cx: &mut Cx<'s>| -> JsResult<Local<'s, JsObject>> {
        let message = cx.new_string(msg)?;
        let e = errors::new_error(cx, code, message)?;
        cx.delete(e, "message")?;
        cx.create_data_property_or_throw(e, "input", input)?;
        let hidden = PropertyDescriptor::data(message.into(), true, false, true);
        cx.define_property_or_throw(e, "message", hidden)?;
        Ok(e)
    };
    match make(cx) {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

#[cold]
#[inline(never)]
fn throw_invalid_arg_type<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    expected: &[&str],
    actual: Local<'s>,
) -> Throw {
    let words: Vec<Word<'_>> = expected
        .iter()
        .map(|&s| Word::from(s))
        .collect::<Vec<Word<'_>>>();
    errors::invalid_arg_type(cx, &Word::from(name), &words, actual)
}

// ---- urlParse (lib/url.js:340-357) ---------------------------------------------------------------

fn url_parse<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = UrlLegacyLib::of(cx, &args);
    url_parse_core(cx, lib, args.get(0), args.get(1), args.get(2))
}

fn url_parse_core<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    url: Local<'s>,
    parse_qs: Local<'s>,
    slashes_denote_host: Local<'s>,
) -> JsResult<Local<'s>> {
    if lib.slot(cx, WARNED_PARSE).as_bool() != Some(true) {
        emit_dep0169(cx, lib)?;
    }
    let ctor = lib.slot(cx, URL_CTOR);
    let is_url = match cx.known_instance(url, ctor) {
        Some(known) => known,
        None => cx.instance_of(url, ctor)?,
    };
    if is_url {
        return Ok(url);
    }

    // Ultra-fast path: string input + untouched Url.prototype.{parse,parseHost,format} + no
    // prototype setters on any of the 12 field names.
    if let Some(url_str) = url.as_string()
        && let Some(like) = lib.like_url(cx)
        && lib.is_free(cx, like)
        && lib.has_plain_parse_chain(cx)?
        && let Some(made) = parse_fast_latin1(
            cx,
            lib,
            like,
            url_str,
            truthy(cx, parse_qs),
            truthy(cx, slashes_denote_host),
        )?
    {
        return Ok(made);
    }

    let url_obj = lib.new_empty_url(cx)?;
    let k_parse = lib.key(cx, KEY_PARSE)?;
    let parse_method = calls::read_key(cx, url_obj.into(), k_parse)?;
    calls::call_as(
        cx,
        parse_method,
        url_obj.into(),
        "urlObject.parse",
        &[url, parse_qs, slashes_denote_host],
    )?;
    Ok(url_obj.into())
}

/// Zero-copy field descriptor for [`parse_fast_latin1`]: `Copy`, no heap allocations.
#[derive(Clone, Copy)]
enum FastSlice {
    Null,
    Slash,
    Span(usize, usize),
    SameAsInput,
    PlusSlash,
}

#[inline(never)]
fn fast_slice_to_js<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    flat: Local<'s, FlatStr>,
    url_str: Local<'s, JsString>,
    slice: FastSlice,
) -> JsResult<Local<'s>> {
    Ok(match slice {
        FastSlice::Null => Local::null(),
        FastSlice::Slash => lib.slot(cx, SLASH_STR),
        FastSlice::Span(a, b) if a == b => lib.slot(cx, EMPTY_STR),
        FastSlice::Span(a, b) => cx.json_string(flat, a, b).into(),
        FastSlice::SameAsInput => url_str.into(),
        FastSlice::PlusSlash => {
            let slash = lib.slot(cx, SLASH_STR);
            if let Some(sl) = slash.as_string() {
                cx.concat_all(&[url_str, sl])?.into()
            } else {
                js_append_ascii(cx, url_str.into(), "/")?.into()
            }
        }
    })
}

/// Scans a clean Latin-1 URL (no trim whitespace, no backslashes, no auto-escape chars, no
/// uppercase protocol/hostname, no IPv6/non-ASCII host) into 12 zero-copy spans. Returns `None`
/// for any edge case (falling back to [`proto_parse_core`]).
#[inline(never)]
fn scan_fast_latin1(
    raw: &[u8],
    slashes_denote_host: bool,
) -> Option<([FastSlice; NUM_FIELDS], Option<bool>, bool)> {
    let len = raw.len();
    if len == 0
        || is_trim_ws(u16::from(raw.first().copied().unwrap_or(0)))
        || is_trim_ws(u16::from(raw.last().copied().unwrap_or(0)))
    {
        return None;
    }

    // 1. Clean simple path (`/a/b?c=d`, `!slashes_denote_host`, no `@`, `#`, `\`, or whitespace).
    if !slashes_denote_host && raw.first() == Some(&b'/') {
        let start = if raw.get(1) == Some(&b'/') {
            if raw.get(2) == Some(&b'/') {
                return None;
            }
            2
        } else {
            1
        };
        let mut q_idx: Option<usize> = None;
        for (i, &b) in raw.iter().enumerate().skip(start) {
            if b == b'@' || b == b'#' || b == b'\\' || is_js_whitespace(u16::from(b)) {
                return None;
            }
            if b == b'?' && q_idx.is_none() {
                q_idx = Some(i);
            }
        }
        let mut fields = [FastSlice::Null; NUM_FIELDS];
        let g1_end = q_idx.unwrap_or(len);
        if let Some(s) = fields.get_mut(UrlField::Pathname as usize) {
            *s = FastSlice::Span(0, g1_end);
        }
        if let Some(q) = q_idx {
            if let Some(s) = fields.get_mut(UrlField::Search as usize) {
                *s = FastSlice::Span(q, len);
            }
            if let Some(s) = fields.get_mut(UrlField::Query as usize) {
                *s = FastSlice::Span(q + 1, len);
            }
        }
        if let Some(s) = fields.get_mut(UrlField::Path as usize) {
            *s = FastSlice::SameAsInput;
        }
        if let Some(s) = fields.get_mut(UrlField::Href as usize) {
            *s = FastSlice::SameAsInput;
        }
        return Some((fields, None, true));
    }

    // 2. Clean lowercase slashed URL: `proto://[auth@]host[:port](/... | EOF)`.
    let mut plen = 0usize;
    while let Some(&b) = raw.get(plen) {
        if matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'+' | b'-') {
            plen += 1;
        } else if plen > 0 && b == b':' {
            plen += 1;
            break;
        } else {
            return None;
        }
    }
    if plen == 0 || raw.get(plen - 1) != Some(&b':') {
        return None;
    }
    if !is_slashed_protocol_bytes(raw.get(..plen).unwrap_or_default())
        || raw.get(plen..plen + 2) != Some(b"//")
    {
        return None;
    }

    let after_slashes = plen + 2;
    let mut at_pos: Option<usize> = None;
    let mut host_end = len;
    for (off, &b) in raw
        .get(after_slashes..)
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let i = after_slashes + off;
        if matches!(b, b'/' | b'?' | b'#') {
            host_end = i;
            break;
        }
        if b == b'@' {
            if at_pos.is_some() {
                return None;
            }
            at_pos = Some(i);
            continue;
        }
        if !(0x21..0x7F).contains(&b)
            || matches!(
                b,
                b'"' | b'%'
                    | b'\''
                    | b';'
                    | b'<'
                    | b'>'
                    | b'['
                    | b'\\'
                    | b']'
                    | b'^'
                    | b'`'
                    | b'{'
                    | b'|'
                    | b'}'
            )
        {
            return None;
        }
    }

    let (auth_fs, host_start) = match at_pos {
        Some(at) => {
            let auth_b = raw.get(after_slashes..at).unwrap_or_default();
            if auth_b.is_empty()
                || auth_b
                    .iter()
                    .any(|&b| NO_ESCAPE_AUTH.get(usize::from(b)).copied().unwrap_or(0) == 0)
            {
                return None;
            }
            (FastSlice::Span(after_slashes, at), at + 1)
        }
        None => (FastSlice::Null, after_slashes),
    };

    // Split optional `:digits` port and validate lowercase ASCII hostname.
    let mut colon_pos: Option<usize> = None;
    for (off, &b) in raw
        .get(host_start..host_end)
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let i = host_start + off;
        if b == b':' {
            if colon_pos.is_some() {
                return None;
            }
            colon_pos = Some(i);
        } else if colon_pos.is_some() {
            if !b.is_ascii_digit() {
                return None;
            }
        } else if b.is_ascii_uppercase() {
            return None;
        }
    }
    let (hn_end, port_fs) = match colon_pos {
        Some(c) if c + 1 < host_end => (c, FastSlice::Span(c + 1, host_end)),
        Some(_) => return None,
        None => (host_end, FastSlice::Null),
    };
    let hn_len = hn_end.saturating_sub(host_start);
    if hn_len == 0 || hn_len > HOSTNAME_MAX_LEN {
        return None;
    }

    // Remainder: either EOF (adds `/`) or starts with `/` with no auto-escape chars.
    let (pathname_fs, search_fs, query_fs, hash_fs, path_fs, href_fs) = if host_end == len {
        (
            FastSlice::Slash,
            FastSlice::Null,
            FastSlice::Null,
            FastSlice::Null,
            FastSlice::Slash,
            FastSlice::PlusSlash,
        )
    } else {
        if raw.get(host_end) != Some(&b'/') {
            return None;
        }
        let mut q_idx: Option<usize> = None;
        let mut h_idx: Option<usize> = None;
        for (off, &b) in raw.get(host_end..).unwrap_or_default().iter().enumerate() {
            if auto_escape_code(u16::from(b)).is_some() {
                return None;
            }
            let i = host_end + off;
            if h_idx.is_none() {
                if b == b'#' {
                    h_idx = Some(i);
                } else if b == b'?' && q_idx.is_none() {
                    q_idx = Some(i);
                }
            }
        }
        let pn_end = q_idx.or(h_idx).unwrap_or(len);
        let path_end = h_idx.unwrap_or(len);
        let (sr, qr) = match q_idx {
            Some(q) => (
                FastSlice::Span(q, path_end),
                FastSlice::Span(q + 1, path_end),
            ),
            None => (FastSlice::Null, FastSlice::Null),
        };
        let hs = match h_idx {
            Some(h) => FastSlice::Span(h, len),
            None => FastSlice::Null,
        };
        (
            FastSlice::Span(host_end, pn_end),
            sr,
            qr,
            hs,
            FastSlice::Span(host_end, path_end),
            FastSlice::SameAsInput,
        )
    };

    Some((
        [
            FastSlice::Span(0, plen),
            FastSlice::Null,
            auth_fs,
            FastSlice::Span(host_start, host_end),
            port_fs,
            FastSlice::Span(host_start, hn_end),
            hash_fs,
            search_fs,
            query_fs,
            pathname_fs,
            path_fs,
            href_fs,
        ],
        Some(true),
        false,
    ))
}

/// Zero-allocation fast parse of a clean Latin-1 URL onto a fresh `Url` model object.
/// Returns `Ok(None)` for edge cases or touched `querystring` (delegating to [`proto_parse_core`]).
#[inline(never)]
fn parse_fast_latin1<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    like: Local<'s, JsObject>,
    url_str: Local<'s, JsString>,
    parse_qs: bool,
    slashes_denote_host: bool,
) -> JsResult<Option<Local<'s>>> {
    let flat = cx.flatten(url_str)?;
    let (fields, slashes, is_simple_path) = {
        let JsStr::Latin1(raw) = cx.json_units(flat) else {
            return Ok(None);
        };
        let Some(scanned) = scan_fast_latin1(raw, slashes_denote_host) else {
            return Ok(None);
        };
        scanned
    };

    let has_query = !matches!(
        fields.get(UrlField::Query as usize),
        Some(FastSlice::Null) | None
    );
    if parse_qs && (!is_simple_path || has_query) {
        let k = lib.keep(cx)?;
        if !is_all_untouched(cx, k)? {
            return Ok(None);
        }
    }

    let mut values = [Local::null(); NUM_FIELDS];
    let mut ran_js = false;
    let host_eq_hn = matches!(fields.get(UrlField::Port as usize), Some(FastSlice::Null));
    let path_eq_pn =
        !is_simple_path && matches!(fields.get(UrlField::Search as usize), Some(FastSlice::Null));

    for (i, &fs) in fields.iter().enumerate() {
        if i == UrlField::Slashes as usize {
            if let Some(slot) = values.get_mut(i) {
                *slot = slashes.map_or(Local::null(), Local::boolean);
            }
            continue;
        }
        if (i == UrlField::Hostname as usize && host_eq_hn)
            || (i == UrlField::Path as usize && path_eq_pn)
            || (i == UrlField::Href as usize && ran_js)
        {
            continue;
        }
        let js_v = if i == UrlField::Query as usize && parse_qs {
            if let Some(q_str) = fast_slice_to_js(cx, lib, flat, url_str, fs)?.as_string() {
                let k = lib.keep(cx)?;
                if is_simple_path {
                    parse_default(cx, k, q_str)?
                } else {
                    let (parsed, ran) = parse_default_tracked(cx, k, q_str)?;
                    ran_js = ran;
                    parsed
                }
            } else {
                cx.new_object_with_proto(Local::null()).into()
            }
        } else {
            fast_slice_to_js(cx, lib, flat, url_str, fs)?
        };
        if let Some(slot) = values.get_mut(i) {
            *slot = js_v;
        }
    }
    if host_eq_hn
        && let Some(&h) = values.get(UrlField::Host as usize)
        && let Some(slot) = values.get_mut(UrlField::Hostname as usize)
    {
        *slot = h;
    }
    if path_eq_pn
        && let Some(&pn) = values.get(UrlField::Pathname as usize)
        && let Some(slot) = values.get_mut(UrlField::Path as usize)
    {
        *slot = pn;
    }
    let Some(u) = cx.new_object_from(like, &values) else {
        return Ok(None);
    };
    if ran_js {
        // `querystring.parse` ran a JS hook (duplicate `.pop` or malformed `%` fallback
        // into `Buffer.toString`): run observable `this.format()` just like Node.
        let href = call_format(cx, lib, u.into(), "this.format")?;
        lib.set_field(cx, u.into(), UrlField::Href, href)?;
    }
    Ok(Some(u.into()))
}

// ---- shared string / JS helpers ------------------------------------------------------------------

#[inline(never)]
fn u16_to_js_str<'s>(cx: &mut Cx<'s>, units: &[u16]) -> JsResult<Local<'s, JsString>> {
    if units.is_empty() {
        return cx.new_string("");
    }
    cx.new_string_utf16(units)
}

#[inline(never)]
fn u16_to_js<'s>(cx: &mut Cx<'s>, units: &[u16]) -> JsResult<Local<'s>> {
    Ok(u16_to_js_str(cx, units)?.into())
}

#[inline(never)]
fn string_to_u16<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Vec<u16>> {
    let flat = cx.flatten(s)?;
    let len = cx.string_len(flat);
    let mut out: Vec<u16> = Vec::with_capacity(len);
    cx.push_code_units(flat, 0, len, &mut out);
    Ok(out)
}

/// JS string `+` when at least one side is already known to be a string: `ToPrimitive(Default)`
/// then `ToString` on any non-string operand, concatenated in order.
#[inline(never)]
fn js_str_add<'s>(
    cx: &mut Cx<'s>,
    lhs: Local<'s>,
    rhs: Local<'s>,
) -> JsResult<Local<'s, JsString>> {
    let ls = match lhs.as_string() {
        Some(s) => s,
        None => {
            let p = cx.to_primitive(lhs, ToPrimitiveHint::Default)?;
            to_str(cx, p)?
        }
    };
    let rs = match rhs.as_string() {
        Some(s) => s,
        None => {
            let p = cx.to_primitive(rhs, ToPrimitiveHint::Default)?;
            to_str(cx, p)?
        }
    };
    if cx.string_len(ls) == 0 {
        return Ok(rs);
    }
    if cx.string_len(rs) == 0 {
        return Ok(ls);
    }
    cx.concat_all(&[ls, rs])
}

#[inline(never)]
fn js_prepend_ascii<'s>(
    cx: &mut Cx<'s>,
    prefix: &str,
    rhs: Local<'s>,
) -> JsResult<Local<'s, JsString>> {
    let p = calls::text(cx, prefix)?;
    js_str_add(cx, p, rhs)
}

#[inline(never)]
fn js_append_ascii<'s>(
    cx: &mut Cx<'s>,
    lhs: Local<'s>,
    suffix: &str,
) -> JsResult<Local<'s, JsString>> {
    let s = calls::text(cx, suffix)?;
    js_str_add(cx, lhs, s)
}

#[inline]
fn is_empty_js_string(cx: &Cx<'_>, v: Local<'_>) -> bool {
    v.as_string().is_some_and(|s| cx.string_len(s) == 0)
}

/// Copies a short ASCII `JsString` (length <= 11) into `buf` without unrolling `code_unit_at`.
#[inline(never)]
fn ascii_str_buf<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    buf: &mut [u8; 11],
) -> JsResult<Option<usize>> {
    let len = cx.string_len(s);
    if len == 0 || len > buf.len() {
        return Ok(None);
    }
    let flat = cx.flatten(s)?;
    match cx.json_units(flat) {
        JsStr::Latin1(bytes) => {
            if !bytes.is_ascii() {
                return Ok(None);
            }
            if let Some(dst) = buf.get_mut(..len) {
                dst.copy_from_slice(bytes);
            }
            Ok(Some(len))
        }
        JsStr::Utf16(units) => Ok(u16_to_ascii_buf(units, buf)),
    }
}

/// Checks `slashedProtocol.has(v)` without coercion (exact `Set.prototype.has` semantics).
#[inline(never)]
fn is_slashed_proto_val<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    let Some(s) = v.as_string() else {
        return Ok(false);
    };
    let mut buf = [0u8; 11];
    Ok(ascii_str_buf(cx, s, &mut buf)?
        .is_some_and(|n| is_slashed_protocol_bytes(buf.get(..n).unwrap_or_default())))
}

/// Checks `hostlessProtocol.has(v)` without coercion.
#[inline(never)]
fn is_hostless_proto_val<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    let Some(s) = v.as_string() else {
        return Ok(false);
    };
    let mut buf = [0u8; 11];
    Ok(ascii_str_buf(cx, s, &mut buf)?
        .is_some_and(|n| is_hostless_protocol_bytes(buf.get(..n).unwrap_or_default())))
}

/// Checks `/^file:?$/` against `ToString(v)`.
#[inline(never)]
fn matches_file_proto_val<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    let s = to_str(cx, v)?;
    let mut buf = [0u8; 11];
    Ok(ascii_str_buf(cx, s, &mut buf)?.is_some_and(|n| {
        let bytes = buf.get(..n).unwrap_or_default();
        bytes == b"file" || bytes == b"file:"
    }))
}

/// True if `s` contains any forbidden host char (`ipv6` allows `:`, `[`, `]`), zero allocation.
#[inline(never)]
fn str_has_forbidden_host_char<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    ipv6: bool,
) -> JsResult<bool> {
    let flat = cx.flatten(s)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(bytes) => bytes
            .iter()
            .any(|&b| is_forbidden_host_char(u16::from(b), ipv6)),
        JsStr::Utf16(units) => units.iter().any(|&c| is_forbidden_host_char(c, ipv6)),
    })
}

/// True if `s` contains ASCII byte `a` or `b` (zero allocation).
#[inline(never)]
fn str_has_ascii_pair<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, a: u8, b: u8) -> JsResult<bool> {
    let flat = cx.flatten(s)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(bytes) => bytes.iter().any(|&c| c == a || c == b),
        JsStr::Utf16(units) => {
            let (ua, ub) = (u16::from(a), u16::from(b));
            units.iter().any(|&c| c == ua || c == ub)
        }
    })
}

/// ES `Object.assign(target, source)`.
#[inline(never)]
fn object_assign<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    target: Local<'s, JsObject>,
    source: Local<'s>,
) -> JsResult<()> {
    if source.is_undefined_or_null() {
        return Ok(());
    }
    if let Some(like) = lib.like_url(cx)
        && cx.field_of(source, like, 0).is_some()
        && cx.field_of(target, like, 0).is_some()
    {
        for i in 0..NUM_FIELDS {
            if let Some(v) = cx.field_of(source, like, i) {
                cx.set_field_of(target, like, i, v);
            }
        }
        return Ok(());
    }
    let from = cx.to_object(source)?;
    let keys = cx.own_property_keys(from)?;
    let len = cx.array_length(keys).unwrap_or(0);
    for i in 0..len {
        if (i & 1023) == 0 {
            cx.poll_interrupt()?;
        }
        let k = cx.get_index(keys, i)?;
        let key = cx.to_property_key(k)?;
        if cx
            .get_own_property(from, key)?
            .is_some_and(|d| d.enumerable == Some(true))
        {
            let v = calls::read_key(cx, from.into(), key)?;
            put_key(cx, target.into(), key, v)?;
        }
    }
    Ok(())
}

/// Lowercases a JS string using ASCII fast path or primordial `String.prototype.toLowerCase`.
#[inline(never)]
fn js_to_lower_case<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    s: Local<'s, JsString>,
) -> JsResult<Local<'s, JsString>> {
    let flat = cx.flatten(s)?;
    match cx.json_units(flat) {
        JsStr::Latin1(bytes) if bytes.iter().all(|&b| b < 0x80) => {
            if !bytes.iter().any(u8::is_ascii_uppercase) {
                return Ok(s);
            }
            let lowered = bytes.to_ascii_lowercase();
            return new_latin1(cx, &lowered);
        }
        JsStr::Utf16(units) if units.iter().all(|&c| c < 0x80) => {
            if !units.iter().any(|&c| (0x41..=0x5A).contains(&c)) {
                return Ok(s);
            }
            let lowered: Vec<u8> = units
                .iter()
                .map(|&c| (c as u8).to_ascii_lowercase())
                .collect::<Vec<u8>>();
            return new_latin1(cx, &lowered);
        }
        _ => {}
    }
    let to_lower = lib.slot(cx, TO_LOWER_CASE);
    let res = calls::call(cx, to_lower, s.into(), &[])?;
    to_str(cx, res)
}

/// Calls `obj.format()`, fast-pathing when `obj.format` is still our `format_fn`.
#[inline(never)]
fn call_format<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    obj: Local<'s>,
    label: &str,
) -> JsResult<Local<'s>> {
    let k_fmt = lib.key(cx, KEY_FORMAT)?;
    let fmt = calls::read_key(cx, obj, k_fmt)?;
    if cx.runs_host(fmt, format_fn) {
        return proto_format_core(cx, lib, obj);
    }
    calls::call_as(cx, fmt, obj, label, &[])
}

// ---- Url.prototype.parse (lib/url.js:387-731) ----------------------------------------------------

fn proto_parse<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = UrlLegacyLib::of(cx, &args);
    proto_parse_core(cx, lib, this, args.get(0), args.get(1), args.get(2))
}

#[inline(never)]
fn proto_parse_core<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    this: Local<'s>,
    url: Local<'s>,
    parse_qs_val: Local<'s>,
    slashes_denote_host_val: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(url_str) = url.as_string() else {
        return Err(throw_invalid_arg_type(cx, "url", &["string"], url));
    };
    let parse_qs = truthy(cx, parse_qs_val);
    let slashes_denote_host = truthy(cx, slashes_denote_host_val);

    // 1. Trim whitespace and convert `\` -> `/` before `?`/`#`.
    let (mut rest, has_hash, has_at, untouched) = {
        let flat = cx.flatten(url_str)?;
        let units = cx.json_units(flat);
        let len = units.len();
        let mut has_hash = false;
        let mut has_at = false;
        let mut start: Option<usize> = None;
        let mut end: Option<usize> = None;
        let mut in_ws = false;
        let mut split = false;
        let mut converted_bs = false;
        let mut out: Vec<u16> = Vec::new();
        let mut last_pos: usize = 0;

        for i in 0..len {
            let code = units.at(i);
            let is_ws = is_trim_ws(code);
            if start.is_none() {
                if is_ws {
                    continue;
                }
                start = Some(i);
                last_pos = i;
            } else if in_ws {
                if !is_ws {
                    end = None;
                    in_ws = false;
                }
            } else if is_ws {
                end = Some(i);
                in_ws = true;
            }
            if !split {
                match code {
                    0x40 => has_at = true,
                    0x23 => {
                        has_hash = true;
                        split = true;
                    }
                    0x3F => split = true,
                    0x5C => {
                        if !converted_bs {
                            out.reserve(len);
                            converted_bs = true;
                        }
                        for j in last_pos..i {
                            out.push(units.at(j));
                        }
                        out.push(u16::from(b'/'));
                        last_pos = i + 1;
                    }
                    _ => {}
                }
            } else if !has_hash && code == 0x23 {
                has_hash = true;
            }
        }

        let untouched = start == Some(0) && end.is_none() && !converted_bs;
        if let Some(s) = start {
            let e = end.unwrap_or(len);
            if !converted_bs {
                out.reserve(e.saturating_sub(s));
                for j in s..e {
                    out.push(units.at(j));
                }
            } else if last_pos < e {
                for j in last_pos..e {
                    out.push(units.at(j));
                }
            }
        }
        (out, has_hash, has_at, untouched)
    };

    // 2. Simple path fast check.
    if !slashes_denote_host
        && !has_hash
        && !has_at
        && let Some((g1_end, has_query)) = scan_simple_path_u16(&rest)
    {
        let rest_js: Local<'s> = if untouched {
            url_str.into()
        } else {
            u16_to_js(cx, &rest)?
        };
        lib.set_field(cx, this, UrlField::Path, rest_js)?;
        lib.set_field(cx, this, UrlField::Href, rest_js)?;
        let pn = u16_to_js(cx, rest.get(..g1_end).unwrap_or_default())?;
        lib.set_field(cx, this, UrlField::Pathname, pn)?;
        if has_query {
            let sr = u16_to_js(cx, rest.get(g1_end..).unwrap_or_default())?;
            lib.set_field(cx, this, UrlField::Search, sr)?;
            let cur_sr = lib.get_field(cx, this, UrlField::Search)?;
            let sr_str = to_str(cx, cur_sr)?;
            let sr_len = cx.string_len(sr_str);
            let q_slice = sub_str(cx, sr_str, 1.min(sr_len), sr_len)?;
            if parse_qs {
                let k = lib.keep(cx)?;
                let parsed = parse_default(cx, k, q_slice)?;
                lib.set_field(cx, this, UrlField::Query, parsed)?;
            } else {
                lib.set_field(cx, this, UrlField::Query, q_slice.into())?;
            }
        } else if parse_qs {
            lib.set_field(cx, this, UrlField::Search, Local::null())?;
            let empty_obj = cx.new_object_with_proto(Local::null());
            lib.set_field(cx, this, UrlField::Query, empty_obj.into())?;
        }
        return Ok(this);
    }

    // 3. Protocol.
    let mut proto_raw: Option<Vec<u16>> = None;
    let mut lower_proto: Vec<u16> = Vec::new();
    if let Some(plen) = scan_protocol_u16(&rest) {
        let raw_p = rest.get(..plen).unwrap_or_default().to_vec();
        lower_proto = raw_p
            .iter()
            .map(|&c| {
                if (0x41..=0x5A).contains(&c) {
                    c + 32
                } else {
                    c
                }
            })
            .collect::<Vec<u16>>();
        proto_raw = Some(raw_p);
        let lp_js = u16_to_js(cx, &lower_proto)?;
        lib.set_field(cx, this, UrlField::Protocol, lp_js)?;
        rest.drain(..plen);
    }

    // 4. Leading `//`.
    let mut slashes = false;
    if slashes_denote_host || proto_raw.is_some() || matches_host_pattern_u16(&rest) {
        slashes = rest.len() >= 2
            && rest.first() == Some(&u16::from(b'/'))
            && rest.get(1) == Some(&u16::from(b'/'));
        if slashes && !(proto_raw.is_some() && is_hostless_protocol_u16(&lower_proto)) {
            rest.drain(..2);
            lib.set_field(cx, this, UrlField::Slashes, Local::boolean(true))?;
        }
    }

    // 5. Auth, host, port, hostname.
    let has_proto_non_slashed = proto_raw
        .as_deref()
        .is_some_and(|p| !is_slashed_protocol_u16(p));
    if !is_hostless_protocol_u16(&lower_proto) && (slashes || has_proto_non_slashed) {
        let mut cleaned: Vec<u16> = Vec::with_capacity(rest.len());
        let mut at_sign: Option<usize> = None;
        let mut non_host: Option<usize> = None;
        let mut consumed: usize = 0;
        while let Some(&c) = rest.get(consumed) {
            consumed += 1;
            match c {
                0x09 | 0x0A | 0x0D => continue,
                0x20 | 0x22 | 0x25 | 0x27 | 0x3B | 0x3C | 0x3E | 0x5C | 0x5E | 0x60 | 0x7B
                | 0x7C | 0x7D => {
                    if non_host.is_none() {
                        non_host = Some(cleaned.len());
                    }
                    cleaned.push(c);
                }
                0x23 | 0x2F | 0x3F => {
                    if non_host.is_none() {
                        non_host = Some(cleaned.len());
                    }
                    cleaned.push(c);
                    break;
                }
                0x40 => {
                    at_sign = Some(cleaned.len());
                    non_host = None;
                    cleaned.push(c);
                }
                _ => cleaned.push(c),
            }
        }
        if consumed < rest.len() {
            cleaned.extend_from_slice(rest.get(consumed..).unwrap_or_default());
        }
        rest = cleaned;

        let mut start: usize = 0;
        if let Some(at) = at_sign {
            let auth_raw = u16_to_js_str(cx, rest.get(..at).unwrap_or_default())?;
            let decoded = match decode_uri_component_str(cx, auth_raw)? {
                Ok(s) => s,
                Err(()) => return Err(cx.throw_error(ErrorKind::UriError, "URI malformed")),
            };
            lib.set_field(cx, this, UrlField::Auth, decoded.into())?;
            start = at + 1;
        }
        if let Some(nh) = non_host {
            let h_js = u16_to_js(cx, rest.get(start..nh).unwrap_or_default())?;
            lib.set_field(cx, this, UrlField::Host, h_js)?;
            rest = rest.get(nh..).unwrap_or_default().to_vec();
        } else {
            let h_js = u16_to_js(cx, rest.get(start..).unwrap_or_default())?;
            lib.set_field(cx, this, UrlField::Host, h_js)?;
            rest.clear();
        }

        // `this.parseHost()`
        let k_parse_host = lib.key(cx, KEY_PARSE_HOST)?;
        let parse_host_prop = calls::read_key(cx, this, k_parse_host)?;
        if cx.runs_host(parse_host_prop, parse_host_fn) {
            proto_parse_host_core(cx, lib, this)?;
        } else {
            calls::call_as(cx, parse_host_prop, this, "this.parseHost", &[])?;
        }

        // Ensure `this.hostname` is a string.
        let mut hn_val = lib.get_field(cx, this, UrlField::Hostname)?;
        if !hn_val.is_string() {
            let empty = lib.slot(cx, EMPTY_STR);
            lib.set_field(cx, this, UrlField::Hostname, empty)?;
            hn_val = lib.get_field(cx, this, UrlField::Hostname)?;
        }
        let hn_str = match hn_val.as_string() {
            Some(s) => s,
            None => to_str(cx, hn_val)?,
        };
        let hn_units = string_to_u16(cx, hn_str)?;
        let ipv6 = is_ipv6_u16(&hn_units);

        // `getHostname`: split off invalid chars (`/`, `\`, `#`, `?`, `:`) into `rest`.
        if !ipv6 {
            for (i, &code) in hn_units.iter().enumerate() {
                if matches!(code, 0x2F | 0x5C | 0x23 | 0x3F | 0x3A) {
                    if code == 0x3A {
                        emit_dep0170(cx, lib, url_str)?;
                    }
                    let prefix = u16_to_js(cx, hn_units.get(..i).unwrap_or_default())?;
                    lib.set_field(cx, this, UrlField::Hostname, prefix)?;
                    let suffix = hn_units.get(i..).unwrap_or_default();
                    let mut new_rest: Vec<u16> = Vec::with_capacity(1 + suffix.len() + rest.len());
                    new_rest.push(u16::from(b'/'));
                    new_rest.extend_from_slice(suffix);
                    new_rest.extend_from_slice(&rest);
                    rest = new_rest;
                    break;
                }
            }
        }

        // Length cap & lowercase.
        let cur_hn = lib.get_field(cx, this, UrlField::Hostname)?;
        if let Some(cur_hn_str) = cur_hn.as_string() {
            if cx.string_len(cur_hn_str) > HOSTNAME_MAX_LEN {
                let empty = lib.slot(cx, EMPTY_STR);
                lib.set_field(cx, this, UrlField::Hostname, empty)?;
            } else {
                let lowered = js_to_lower_case(cx, lib, cur_hn_str)?;
                lib.set_field(cx, this, UrlField::Hostname, lowered.into())?;
            }
        } else {
            let len_v = calls::read(cx, cur_hn, "length")?;
            if len_v
                .as_number()
                .is_some_and(|n| n > HOSTNAME_MAX_LEN as f64)
            {
                let empty = lib.slot(cx, EMPTY_STR);
                lib.set_field(cx, this, UrlField::Hostname, empty)?;
            } else {
                let to_lower = calls::read(cx, cur_hn, "toLowerCase")?;
                let lowered = calls::call(cx, to_lower, cur_hn, &[])?;
                lib.set_field(cx, this, UrlField::Hostname, lowered)?;
            }
        }

        // IDNA / forbidden host chars (always validate post-setter observable `this.hostname`).
        let cur_hn = lib.get_field(cx, this, UrlField::Hostname)?;
        if !is_empty_js_string(cx, cur_hn) {
            if ipv6 {
                let s = to_str(cx, cur_hn)?;
                if str_has_forbidden_host_char(cx, s, true)? {
                    return Err(throw_with_input(
                        cx,
                        Code::InvalidUrl,
                        "Invalid URL",
                        url_str.into(),
                    ));
                }
            } else {
                let domain = super::string_arg(cx, cur_hn, "domain")?;
                let ascii = ep9_url::idna::to_ascii(domain.as_bytes()).unwrap_or_default();
                let ascii_js = calls::text(cx, &ascii)?;
                lib.set_field(cx, this, UrlField::Hostname, ascii_js)?;
                let after_hn = lib.get_field(cx, this, UrlField::Hostname)?;
                let invalid = if is_empty_js_string(cx, after_hn) {
                    true
                } else {
                    let after_hn2 = lib.get_field(cx, this, UrlField::Hostname)?;
                    let s = to_str(cx, after_hn2)?;
                    str_has_forbidden_host_char(cx, s, false)?
                };
                if invalid {
                    return Err(throw_with_input(
                        cx,
                        Code::InvalidUrl,
                        "Invalid URL",
                        url_str.into(),
                    ));
                }
            }
        }

        // `this.host = (this.hostname || '') + (this.port ? ':' + this.port : '')`.
        let port_val = lib.get_field(cx, this, UrlField::Port)?;
        let p_str: Local<'s> = if truthy(cx, port_val) {
            js_prepend_ascii(cx, ":", port_val)?.into()
        } else {
            lib.slot(cx, EMPTY_STR)
        };
        let hn_val2 = lib.get_field(cx, this, UrlField::Hostname)?;
        let h_part: Local<'s> = if truthy(cx, hn_val2) {
            hn_val2
        } else {
            lib.slot(cx, EMPTY_STR)
        };
        let full_host = js_str_add(cx, h_part, p_str)?;
        lib.set_field(cx, this, UrlField::Host, full_host.into())?;

        // Strip `[` and `]` from IPv6 hostname.
        if ipv6 {
            let cur_hn2 = lib.get_field(cx, this, UrlField::Hostname)?;
            let s = to_str(cx, cur_hn2)?;
            let slen = cx.string_len(s);
            let stripped = if slen >= 2 {
                sub_str(cx, s, 1, slen - 1)?.into()
            } else {
                lib.slot(cx, EMPTY_STR)
            };
            lib.set_field(cx, this, UrlField::Hostname, stripped)?;
            if rest.first() != Some(&u16::from(b'/')) {
                rest.insert(0, u16::from(b'/'));
            }
        }
    }

    // 6. Auto-escape post-host `rest` (unless `javascript:`).
    if !is_hostless_protocol_u16(&lower_proto)
        && let Some(esc) = auto_escape_u16(&rest)
    {
        rest = esc;
    }

    // 7. Split `#hash`, `?search`, `query`, `pathname`, `path`.
    let mut question_idx: Option<usize> = None;
    let mut hash_idx: Option<usize> = None;
    for (i, &code) in rest.iter().enumerate() {
        if code == u16::from(b'#') {
            let h_js = u16_to_js(cx, rest.get(i..).unwrap_or_default())?;
            lib.set_field(cx, this, UrlField::Hash, h_js)?;
            hash_idx = Some(i);
            break;
        } else if code == u16::from(b'?') && question_idx.is_none() {
            question_idx = Some(i);
        }
    }

    if let Some(q) = question_idx {
        let end = hash_idx.unwrap_or(rest.len());
        let sr = u16_to_js(cx, rest.get(q..end).unwrap_or_default())?;
        lib.set_field(cx, this, UrlField::Search, sr)?;
        let qv = u16_to_js(cx, rest.get(q + 1..end).unwrap_or_default())?;
        lib.set_field(cx, this, UrlField::Query, qv)?;
        if parse_qs {
            let k = lib.keep(cx)?;
            let cur_q = lib.get_field(cx, this, UrlField::Query)?;
            let parsed = parse_value_default(cx, k, cur_q)?;
            lib.set_field(cx, this, UrlField::Query, parsed)?;
        }
    } else if parse_qs {
        lib.set_field(cx, this, UrlField::Search, Local::null())?;
        let empty_obj = cx.new_object_with_proto(Local::null());
        lib.set_field(cx, this, UrlField::Query, empty_obj.into())?;
    }

    let use_q = question_idx.is_some_and(|q| hash_idx.is_none_or(|h| q < h));
    let first_idx = if use_q { question_idx } else { hash_idx };
    match first_idx {
        None => {
            if !rest.is_empty() {
                let pn = u16_to_js(cx, &rest)?;
                lib.set_field(cx, this, UrlField::Pathname, pn)?;
            }
        }
        Some(f) if f > 0 => {
            let pn = u16_to_js(cx, rest.get(..f).unwrap_or_default())?;
            lib.set_field(cx, this, UrlField::Pathname, pn)?;
        }
        Some(_) => {}
    }

    if is_slashed_protocol_u16(&lower_proto) {
        let hn = lib.get_field(cx, this, UrlField::Hostname)?;
        if truthy(cx, hn) {
            let pn = lib.get_field(cx, this, UrlField::Pathname)?;
            if !truthy(cx, pn) {
                let slash = lib.slot(cx, SLASH_STR);
                lib.set_field(cx, this, UrlField::Pathname, slash)?;
            }
        }
    }

    let pn_check = lib.get_field(cx, this, UrlField::Pathname)?;
    let has_path = if truthy(cx, pn_check) {
        true
    } else {
        let sr_check = lib.get_field(cx, this, UrlField::Search)?;
        truthy(cx, sr_check)
    };
    if has_path {
        let pn = lib.get_field(cx, this, UrlField::Pathname)?;
        let p_part: Local<'s> = if truthy(cx, pn) {
            pn
        } else {
            lib.slot(cx, EMPTY_STR)
        };
        let sr = lib.get_field(cx, this, UrlField::Search)?;
        let s_part: Local<'s> = if truthy(cx, sr) {
            sr
        } else {
            lib.slot(cx, EMPTY_STR)
        };
        let full_path = js_str_add(cx, p_part, s_part)?;
        lib.set_field(cx, this, UrlField::Path, full_path.into())?;
    }

    let href = call_format(cx, lib, this, "this.format")?;
    lib.set_field(cx, this, UrlField::Href, href)?;
    Ok(this)
}

// ---- Url.prototype.parseHost (lib/url.js:1166-1178) ----------------------------------------------

fn proto_parse_host<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = UrlLegacyLib::of(cx, &args);
    proto_parse_host_core(cx, lib, this)?;
    Ok(Local::undefined())
}

#[inline(never)]
fn proto_parse_host_core<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    this: Local<'s>,
) -> JsResult<()> {
    let host = lib.get_field(cx, this, UrlField::Host)?;
    if let Some(host_str) = host.as_string() {
        let flat = cx.flatten(host_str)?;
        let colon_pos = scan_port_suffix_js(cx.json_units(flat));
        let hlen = cx.string_len(host_str);
        let final_host = if let Some(colon) = colon_pos {
            if colon + 1 < hlen {
                let port_str = sub_str(cx, host_str, colon + 1, hlen)?;
                lib.set_field(cx, this, UrlField::Port, port_str.into())?;
            }
            sub_str(cx, host_str, 0, colon)?
        } else {
            host_str
        };
        if cx.string_len(final_host) > 0 {
            lib.set_field(cx, this, UrlField::Hostname, final_host.into())?;
        }
        return Ok(());
    }

    // Non-string `this.host`: `portPattern.exec(host)` converts via `ToString(host)`.
    let host_s = to_str(cx, host)?;
    let units = string_to_u16(cx, host_s)?;
    let final_host = if let Some(colon) = scan_port_suffix_u16(&units) {
        let port_len = units.len() - colon;
        if port_len > 1 {
            let port_js = u16_to_js(cx, units.get(colon + 1..).unwrap_or_default())?;
            lib.set_field(cx, this, UrlField::Port, port_js)?;
        }
        let slice_fn = calls::read(cx, host, "slice")?;
        let host_len_val = calls::read(cx, host, "length")?;
        let host_len_num = cx.to_number(host_len_val)?;
        let end = Local::number(host_len_num - port_len as f64);
        calls::call(cx, slice_fn, host, &[Local::int32(0), end])?
    } else {
        host
    };
    if truthy(cx, final_host) {
        lib.set_field(cx, this, UrlField::Hostname, final_host)?;
    }
    Ok(())
}

// ---- Url.prototype.format & urlFormat (lib/url.js:791-917) ---------------------------------------

#[inline(never)]
fn url_format<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = UrlLegacyLib::of(cx, &args);
    let url_arg = args.get(0);
    let options = args.get(1);

    let url_obj = if url_arg.is_string() {
        url_parse_core(cx, lib, url_arg, Local::undefined(), Local::undefined())?
    } else if !url_arg.is_object() || url_arg.is_callable() {
        return Err(throw_invalid_arg_type(
            cx,
            "urlObject",
            &["Object", "string"],
            url_arg,
        ));
    } else {
        let whatwg_url = lib.slot(cx, WHATWG_URL);
        let is_whatwg = match cx.known_instance(url_arg, whatwg_url) {
            Some(b) => b,
            None => cx.instance_of(url_arg, whatwg_url)?,
        };
        if is_whatwg {
            let mut fragment = true;
            let mut unicode = false;
            let mut search = true;
            let mut auth = true;
            if truthy(cx, options) {
                if !options.is_object() || options.is_callable() || cx.is_array_or_throw(options)? {
                    return Err(throw_invalid_arg_type(cx, "options", &["Object"], options));
                }
                if !calls::read(cx, options, "fragment")?.is_undefined_or_null() {
                    let v = calls::read(cx, options, "fragment")?;
                    fragment = truthy(cx, v);
                }
                if !calls::read(cx, options, "unicode")?.is_undefined_or_null() {
                    let v = calls::read(cx, options, "unicode")?;
                    unicode = truthy(cx, v);
                }
                if !calls::read(cx, options, "search")?.is_undefined_or_null() {
                    let v = calls::read(cx, options, "search")?;
                    search = truthy(cx, v);
                }
                if !calls::read(cx, options, "auth")?.is_undefined_or_null() {
                    let v = calls::read(cx, options, "auth")?;
                    auth = truthy(cx, v);
                }
            }
            let href_val = calls::read(cx, url_arg, "href")?;
            let href_str = match href_val.as_string() {
                Some(s) => s,
                None => to_str(cx, href_val)?,
            };
            return format_whatwg_href(cx, href_str, fragment, unicode, search, auth);
        }
        url_arg
    };

    // `return Url.prototype.format.call(urlObject);` — respects replaced `Url.prototype.format`.
    let k_proto = lib.key(cx, KEY_PROTOTYPE)?;
    let k_fmt = lib.key(cx, KEY_FORMAT)?;
    if let Some(ctor) = lib.slot(cx, URL_CTOR).as_object()
        && let Some(proto) = lib.slot(cx, FIRST_PROTO).as_object()
        && cx.own_is_as(ctor, k_proto, proto, false)
        && cx.own_is_as(proto, k_fmt, lib.slot(cx, FIRST_FORMAT), false)
    {
        return proto_format_core(cx, lib, url_obj);
    }
    let ctor = lib.slot(cx, URL_CTOR);
    let proto = calls::read_key(cx, ctor, k_proto)?;
    let fmt = calls::read_key(cx, proto, k_fmt)?;
    calls::call(cx, fmt, url_obj, &[])
}

/// Rust port of Node's `src/node_url.cc` `Format`: parses `href` directly with `ep9_url::parse`
/// (zero JS `URL` allocation). If `ep9_url::parse` fails (e.g. overridden invalid `href`),
/// returns `href` unchanged, matching Node 24.22.1.
#[inline(never)]
fn format_whatwg_href<'s>(
    cx: &mut Cx<'s>,
    href_str: Local<'s, JsString>,
    fragment: bool,
    unicode: bool,
    search: bool,
    auth: bool,
) -> JsResult<Local<'s>> {
    let href_rust = cx.to_rust_string(href_str)?;
    let Ok(mut u) = ep9_url::parse(href_rust.as_bytes(), None) else {
        return Ok(href_str.into());
    };
    if !fragment {
        u.clear_hash();
    }
    if !search {
        u.clear_search();
    }
    if !auth {
        u.set_username(b"");
        u.set_password(b"");
    }
    if unicode {
        let host = u.hostname();
        if !host.is_empty() {
            let c = u.components();
            let mut start = c.host_start as usize;
            let end = c.host_end as usize;
            if end > start && u.as_bytes().get(start) == Some(&b'@') {
                start += 1;
            }
            let uni = ep9_url::idna::to_unicode(host);
            if uni != host {
                let full = u.href();
                let mut out = String::with_capacity(full.len() + uni.len());
                out.push_str(full.get(..start).unwrap_or_default());
                out.push_str(&uni);
                out.push_str(full.get(end..).unwrap_or_default());
                return calls::text(cx, &out);
            }
        }
    }
    calls::text(cx, u.href())
}

fn proto_format<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = UrlLegacyLib::of(cx, &args);
    proto_format_core(cx, lib, this)
}

#[inline(never)]
fn val_len_f64<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    if let Some(s) = v.as_string() {
        return Ok(cx.string_len(s) as f64);
    }
    let len_v = calls::read(cx, v, "length")?;
    cx.to_number(len_v)
}

#[cold]
#[inline(never)]
fn escape_pathname_hash_q<'s>(
    cx: &mut Cx<'s>,
    pathname: Local<'s>,
    pn_s: Local<'s, JsString>,
) -> JsResult<Local<'s>> {
    let pn_units = string_to_u16(cx, pn_s)?;
    let len_num = val_len_f64(cx, pathname)?;
    let limit = if len_num.is_nan() || len_num <= 0.0 {
        0
    } else if len_num >= pn_units.len() as f64 {
        pn_units.len()
    } else {
        len_num.ceil() as usize
    };
    let mut out: Vec<u16> = Vec::with_capacity(pn_units.len() + 8);
    let mut last_pos: usize = 0;
    for i in 0..limit {
        if (i & 1023) == 0 {
            cx.poll_interrupt()?;
        }
        let code = pn_units.get(i).copied();
        if code == Some(u16::from(b'#')) || code == Some(u16::from(b'?')) {
            if i > last_pos {
                out.extend_from_slice(pn_units.get(last_pos..i).unwrap_or_default());
            }
            if code == Some(u16::from(b'#')) {
                out.extend_from_slice(&[b'%' as u16, b'2' as u16, b'3' as u16]);
            } else {
                out.extend_from_slice(&[b'%' as u16, b'3' as u16, b'F' as u16]);
            }
            last_pos = i + 1;
        }
    }
    if (last_pos as f64) < len_num {
        out.extend_from_slice(pn_units.get(last_pos..).unwrap_or_default());
    }
    u16_to_js(cx, &out)
}

#[cold]
#[inline(never)]
fn escape_search_hash<'s>(cx: &mut Cx<'s>, sr_s: Local<'s, JsString>) -> JsResult<Local<'s>> {
    let sr_units = string_to_u16(cx, sr_s)?;
    let mut out: Vec<u16> = Vec::with_capacity(sr_units.len() + 8);
    for &c in &sr_units {
        if c == u16::from(b'#') {
            out.extend_from_slice(&[b'%' as u16, b'2' as u16, b'3' as u16]);
        } else {
            out.push(c);
        }
    }
    u16_to_js(cx, &out)
}

/// `Url.prototype.format` preserving Node's exact property read order, read counts, and
/// non-string coercions (`lib/url.js:844-917`), using zero-allocation checks for plain strings
/// and `field_of` fast reads via `UrlLegacyLib::get_field`.
#[inline(never)]
fn proto_format_core<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    this: Local<'s>,
) -> JsResult<Local<'s>> {
    let empty = lib.slot(cx, EMPTY_STR);

    // 1. `auth`
    let auth_raw = lib.get_field(cx, this, UrlField::Auth)?;
    let auth: Local<'s> = if truthy(cx, auth_raw) {
        let enc = encode_str_value(cx, auth_raw, &NO_ESCAPE_AUTH)?;
        js_append_ascii(cx, enc, "@")?.into()
    } else {
        empty
    };

    // 2. `protocol`
    let proto_raw = lib.get_field(cx, this, UrlField::Protocol)?;
    let mut protocol: Local<'s> = if truthy(cx, proto_raw) {
        proto_raw
    } else {
        empty
    };
    if truthy(cx, protocol) {
        let idx = val_len_f64(cx, protocol)? - 1.0;
        let ps = to_str(cx, protocol)?;
        let char_idx = if idx.is_nan() { 0.0 } else { idx.trunc() };
        let last_ch = if char_idx >= 0.0 && char_idx < cx.string_len(ps) as f64 {
            let flat = cx.flatten(ps)?;
            cx.code_unit_at(flat, char_idx as usize)
        } else {
            None
        };
        if last_ch != Some(u16::from(b':')) {
            protocol = js_append_ascii(cx, protocol, ":")?.into();
        }
    }

    // 3. `pathname`, `hash`
    let pn_raw = lib.get_field(cx, this, UrlField::Pathname)?;
    let mut pathname: Local<'s> = if truthy(cx, pn_raw) { pn_raw } else { empty };
    let hs_raw = lib.get_field(cx, this, UrlField::Hash)?;
    let mut hash: Local<'s> = if truthy(cx, hs_raw) { hs_raw } else { empty };

    // 4. `host`, `hostname`, `port` (exact JS read order & count!)
    let mut host: Local<'s> = empty;
    let host_check = lib.get_field(cx, this, UrlField::Host)?;
    if truthy(cx, host_check) {
        let host_v = lib.get_field(cx, this, UrlField::Host)?;
        host = js_str_add(cx, auth, host_v)?.into();
    } else {
        let hn_check = lib.get_field(cx, this, UrlField::Hostname)?;
        if truthy(cx, hn_check) {
            let hn_v1 = lib.get_field(cx, this, UrlField::Hostname)?;
            let hn_s1 = to_str(cx, hn_v1)?;
            let has_colon = str_has_ascii_pair(cx, hn_s1, b':', b':')?;
            let wrap_brackets = if has_colon {
                let hn_v2 = lib.get_field(cx, this, UrlField::Hostname)?;
                let hn_s2 = to_str(cx, hn_v2)?;
                let slen = cx.string_len(hn_s2);
                let flat = cx.flatten(hn_s2)?;
                !(slen >= 2
                    && cx.code_unit_at(flat, 0) == Some(u16::from(b'['))
                    && cx.code_unit_at(flat, slen - 1) == Some(u16::from(b']')))
            } else {
                false
            };
            let hn_v3 = lib.get_field(cx, this, UrlField::Hostname)?;
            let host_body: Local<'s> = if wrap_brackets {
                let with_l = js_prepend_ascii(cx, "[", hn_v3)?;
                js_append_ascii(cx, with_l.into(), "]")?.into()
            } else {
                hn_v3
            };
            host = js_str_add(cx, auth, host_body)?.into();
            let port_check = lib.get_field(cx, this, UrlField::Port)?;
            if truthy(cx, port_check) {
                let port_v = lib.get_field(cx, this, UrlField::Port)?;
                let colon_port = js_prepend_ascii(cx, ":", port_v)?;
                host = js_str_add(cx, host, colon_port.into())?.into();
            }
        }
    }

    // 5. `query` & `search`
    let mut query: Local<'s> = empty;
    let q_check1 = lib.get_field(cx, this, UrlField::Query)?;
    if !q_check1.is_null() {
        let q_check2 = lib.get_field(cx, this, UrlField::Query)?;
        if q_check2.is_object() && !q_check2.is_callable() {
            let q_val = lib.get_field(cx, this, UrlField::Query)?;
            let k = lib.keep(cx)?;
            query = stringify_default(cx, k, q_val)?;
        }
    }
    let sr_raw = lib.get_field(cx, this, UrlField::Search)?;
    let mut search: Local<'s> = if truthy(cx, sr_raw) {
        sr_raw
    } else if truthy(cx, query) {
        js_prepend_ascii(cx, "?", query)?.into()
    } else {
        empty
    };

    // 6. Escape `#` and `?` in `pathname` (`indexOf.call(pathname, '#') !== -1 || ...`).
    let pn_s = to_str(cx, pathname)?;
    if str_has_ascii_pair(cx, pn_s, b'#', b'?')? {
        pathname = escape_pathname_hash_q(cx, pathname, pn_s)?;
    }

    // 7. Slashes (`if (this.slashes || slashedProtocol.has(protocol))`).
    let sl1 = lib.get_field(cx, this, UrlField::Slashes)?;
    if truthy(cx, sl1) || is_slashed_proto_val(cx, protocol)? {
        let sl2 = lib.get_field(cx, this, UrlField::Slashes)?;
        if truthy(cx, sl2) || truthy(cx, host) {
            if truthy(cx, pathname) {
                let ps = to_str(cx, pathname)?;
                let flat = cx.flatten(ps)?;
                if cx.code_unit_at(flat, 0) != Some(u16::from(b'/')) {
                    pathname = js_prepend_ascii(cx, "/", pathname)?.into();
                }
            }
            host = js_prepend_ascii(cx, "//", host)?.into();
        } else if val_len_f64(cx, protocol)? >= 4.0 {
            let ps = to_str(cx, protocol)?;
            let flat = cx.flatten(ps)?;
            if cx.code_unit_at(flat, 0) == Some(u16::from(b'f'))
                && cx.code_unit_at(flat, 1) == Some(u16::from(b'i'))
                && cx.code_unit_at(flat, 2) == Some(u16::from(b'l'))
                && cx.code_unit_at(flat, 3) == Some(u16::from(b'e'))
            {
                host = calls::text(cx, "//")?;
            }
        }
    }

    // 8. Escape `#` in `search`.
    let sr_s = to_str(cx, search)?;
    if str_has_ascii_pair(cx, sr_s, b'#', b'#')? {
        search = escape_search_hash(cx, sr_s)?;
    }

    // 9. Leading `#` on `hash`, leading `?` on `search`.
    if truthy(cx, hash) {
        let hs = to_str(cx, hash)?;
        let flat = cx.flatten(hs)?;
        if cx.code_unit_at(flat, 0) != Some(u16::from(b'#')) {
            hash = js_prepend_ascii(cx, "#", hash)?.into();
        }
    }
    if truthy(cx, search) {
        let ss = to_str(cx, search)?;
        let flat = cx.flatten(ss)?;
        if cx.code_unit_at(flat, 0) != Some(u16::from(b'?')) {
            search = js_prepend_ascii(cx, "?", search)?.into();
        }
    }

    if let (Some(p), Some(h), Some(pn), Some(sr), Some(hs)) = (
        protocol.as_string(),
        host.as_string(),
        pathname.as_string(),
        search.as_string(),
        hash.as_string(),
    ) {
        return Ok(cx.concat_all(&[p, h, pn, sr, hs])?.into());
    }
    let r1 = js_str_add(cx, protocol, host)?;
    let r2 = js_str_add(cx, r1.into(), pathname)?;
    let r3 = js_str_add(cx, r2.into(), search)?;
    let r4 = js_str_add(cx, r3.into(), hash)?;
    Ok(r4.into())
}

// ---- urlResolve, Url.prototype.resolve, urlResolveObject, Url.prototype.resolveObject ------------

#[inline(never)]
fn url_resolve<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = UrlLegacyLib::of(cx, &args);
    let parsed = url_parse_core(
        cx,
        lib,
        args.get(0),
        Local::boolean(false),
        Local::boolean(true),
    )?;
    let k_resolve = lib.key(cx, KEY_RESOLVE)?;
    let resolve_prop = calls::read_key(cx, parsed, k_resolve)?;
    if cx.runs_host(resolve_prop, resolve_fn) {
        return proto_resolve_core(cx, lib, parsed, args.get(1));
    }
    calls::call(cx, resolve_prop, parsed, &[args.get(1)])
}

fn proto_resolve<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = UrlLegacyLib::of(cx, &args);
    proto_resolve_core(cx, lib, this, args.get(0))
}

#[inline(never)]
fn proto_resolve_core<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    this: Local<'s>,
    relative: Local<'s>,
) -> JsResult<Local<'s>> {
    let k_ro = lib.key(cx, KEY_RESOLVE_OBJ)?;
    let ro_prop = calls::read_key(cx, this, k_ro)?;
    let parsed_rel = url_parse_core(
        cx,
        lib,
        relative,
        Local::boolean(false),
        Local::boolean(true),
    )?;
    let resolved = if cx.runs_host(ro_prop, resolve_object_fn) {
        proto_resolve_object_core(cx, lib, this, parsed_rel)?
    } else {
        calls::call_as(cx, ro_prop, this, "this.resolveObject", &[parsed_rel])?
    };
    call_format(cx, lib, resolved, "this.resolveObject(...).format")
}

#[inline(never)]
fn url_resolve_object<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let lib = UrlLegacyLib::of(cx, &args);
    let source = args.get(0);
    let relative = args.get(1);
    if !truthy(cx, source) {
        return Ok(relative);
    }
    let parsed = url_parse_core(cx, lib, source, Local::boolean(false), Local::boolean(true))?;
    let k_ro = lib.key(cx, KEY_RESOLVE_OBJ)?;
    let ro_prop = calls::read_key(cx, parsed, k_ro)?;
    if cx.runs_host(ro_prop, resolve_object_fn) {
        return proto_resolve_object_core(cx, lib, parsed, relative);
    }
    calls::call(cx, ro_prop, parsed, &[relative])
}

fn proto_resolve_object<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let lib = UrlLegacyLib::of(cx, &args);
    proto_resolve_object_core(cx, lib, this, args.get(0))
}

/// A path segment during `resolveObject`. Holds no `Local` (GC-safe); non-string `result.host`
/// or `relative.host` values stay on the Rust stack and are referenced by tag.
enum PathSeg {
    Units(Vec<u16>),
    SrcHost,
    RelHost,
}

impl PathSeg {
    #[inline]
    fn is_empty_str(&self) -> bool {
        matches!(self, PathSeg::Units(u) if u.is_empty())
    }

    #[inline]
    fn is_dot(&self) -> bool {
        matches!(self, PathSeg::Units(u) if u.as_slice() == [u16::from(b'.')])
    }

    #[inline]
    fn is_dotdot(&self) -> bool {
        matches!(self, PathSeg::Units(u) if u.as_slice() == [u16::from(b'.'), u16::from(b'.')])
    }

    #[inline]
    fn first_is_slash(&self) -> bool {
        matches!(self, PathSeg::Units(u) if u.first() == Some(&u16::from(b'/')))
    }

    #[inline]
    fn last_is_slash(&self) -> bool {
        matches!(self, PathSeg::Units(u) if u.last() == Some(&u16::from(b'/')))
    }
}

#[inline(never)]
fn seg_to_js<'s>(
    cx: &mut Cx<'s>,
    seg: &PathSeg,
    src_host: Local<'s>,
    rel_host: Local<'s>,
) -> JsResult<Local<'s>> {
    match seg {
        PathSeg::Units(u) => u16_to_js(cx, u),
        PathSeg::SrcHost => Ok(src_host),
        PathSeg::RelHost => Ok(rel_host),
    }
}

#[inline(never)]
fn seg_starts_with_slash<'s>(
    cx: &mut Cx<'s>,
    seg: &PathSeg,
    src_host: Local<'s>,
    rel_host: Local<'s>,
) -> JsResult<bool> {
    match seg {
        PathSeg::Units(u) => Ok(u.first() == Some(&u16::from(b'/'))),
        PathSeg::SrcHost => starts_with_slash(cx, src_host),
        PathSeg::RelHost => starts_with_slash(cx, rel_host),
    }
}

#[inline(never)]
fn split_u16_by_slash(units: &[u16]) -> Vec<Vec<u16>> {
    let mut parts: Vec<Vec<u16>> = Vec::new();
    let mut start: usize = 0;
    for (i, &c) in units.iter().enumerate() {
        if c == u16::from(b'/') {
            parts.push(units.get(start..i).unwrap_or_default().to_vec());
            start = i + 1;
        }
    }
    parts.push(units.get(start..).unwrap_or_default().to_vec());
    parts
}

#[inline(never)]
fn join_u16_with_slash_prefix(prefix_empties: usize, parts: &[Vec<u16>]) -> Vec<u16> {
    let total_segs = prefix_empties + parts.len();
    let total: usize =
        parts.iter().map(|s: &Vec<u16>| s.len()).sum::<usize>() + total_segs.saturating_sub(1);
    let mut out: Vec<u16> = Vec::with_capacity(total);
    for i in 0..prefix_empties {
        if i > 0 {
            out.push(u16::from(b'/'));
        }
    }
    for (i, seg) in parts.iter().enumerate() {
        if prefix_empties + i > 0 {
            out.push(u16::from(b'/'));
        }
        out.extend_from_slice(seg);
    }
    out
}

#[inline(never)]
fn join_path_segs<'s>(
    cx: &mut Cx<'s>,
    parts: &[PathSeg],
    src_host: Local<'s>,
    rel_host: Local<'s>,
) -> JsResult<Vec<u16>> {
    let mut out: Vec<u16> = Vec::with_capacity(parts.len() * 8);
    for (i, seg) in parts.iter().enumerate() {
        if i > 0 {
            out.push(u16::from(b'/'));
        }
        match seg {
            PathSeg::Units(u) => out.extend_from_slice(u),
            PathSeg::SrcHost => {
                let s = to_str(cx, src_host)?;
                out.extend_from_slice(&string_to_u16(cx, s)?);
            }
            PathSeg::RelHost => {
                let s = to_str(cx, rel_host)?;
                out.extend_from_slice(&string_to_u16(cx, s)?);
            }
        }
    }
    Ok(out)
}

fn empty_u16() -> Vec<u16> {
    let v: Vec<u16> = Vec::new();
    v
}

/// Evaluates `(v && v.split('/')) || []` (or `(v || '').split('/')` when `empty_as_one`),
/// invoking `.split('/')` on non-string truthy values just as Node's `lib/url.js` does.
#[inline(never)]
fn val_split_slash<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    v: Local<'s>,
    empty_as_one: bool,
) -> JsResult<Vec<Vec<u16>>> {
    if !truthy(cx, v) {
        let mut out: Vec<Vec<u16>> = Vec::new();
        if empty_as_one {
            out.push(empty_u16());
        }
        return Ok(out);
    }
    if let Some(s) = v.as_string() {
        let units = string_to_u16(cx, s)?;
        return Ok(split_u16_by_slash(&units));
    }
    let f = calls::read(cx, v, "split")?;
    let slash = lib.slot(cx, SLASH_STR);
    let arr = calls::call_as(cx, f, v, "pathname.split", &[slash])?;
    if !truthy(cx, arr) {
        let empty: Vec<Vec<u16>> = Vec::new();
        return Ok(empty);
    }
    let len_v = calls::read(cx, arr, "length")?;
    let len_n = cx.to_number(len_v)?;
    let len = if len_n.is_finite() && len_n > 0.0 {
        len_n as u64
    } else {
        0
    };
    let mut out: Vec<Vec<u16>> = Vec::with_capacity(len.min(64) as usize);
    for i in 0..len {
        if (i & 1023) == 0 {
            cx.poll_interrupt()?;
        }
        let pk = cx.to_property_key(Local::number(i as f64))?;
        let item = calls::read_key(cx, arr, pk)?;
        let s = to_str(cx, item)?;
        out.push(string_to_u16(cx, s)?);
    }
    Ok(out)
}

#[inline(never)]
fn val_split_segs<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    v: Local<'s>,
) -> JsResult<Vec<PathSeg>> {
    let raw = val_split_slash(cx, lib, v, false)?;
    let out: Vec<PathSeg> = raw
        .into_iter()
        .map(PathSeg::Units)
        .collect::<Vec<PathSeg>>();
    Ok(out)
}

/// Evaluates `v && v.charAt(0) === '/'`, calling `.charAt(0)` on non-string truthy values.
#[inline(never)]
fn starts_with_slash<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    if !truthy(cx, v) {
        return Ok(false);
    }
    if let Some(s) = v.as_string() {
        let flat = cx.flatten(s)?;
        return Ok(cx.code_unit_at(flat, 0) == Some(u16::from(b'/')));
    }
    let f = calls::read(cx, v, "charAt")?;
    let res = calls::call_as(cx, f, v, "pathname.charAt", &[Local::int32(0)])?;
    let Some(s) = res.as_string() else {
        return Ok(false);
    };
    let flat = cx.flatten(s)?;
    Ok(cx.string_len(s) == 1 && cx.code_unit_at(flat, 0) == Some(u16::from(b'/')))
}

#[inline(never)]
fn split_auth_in_host<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    result: Local<'s>,
) -> JsResult<()> {
    let host = lib.get_field(cx, result, UrlField::Host)?;
    if !truthy(cx, host) {
        return Ok(());
    }
    if let Some(hs) = host.as_string() {
        let units = string_to_u16(cx, hs)?;
        if let Some(at) = units.iter().position(|&c| c == u16::from(b'@'))
            && at > 0
        {
            let auth_part = u16_to_js(cx, units.get(..at).unwrap_or_default())?;
            let rest_start = at + 1;
            let next_at = units
                .get(rest_start..)
                .unwrap_or_default()
                .iter()
                .position(|&c| c == u16::from(b'@'))
                .map(|p| rest_start + p)
                .unwrap_or(units.len());
            let host_part = u16_to_js(cx, units.get(rest_start..next_at).unwrap_or_default())?;
            lib.set_field(cx, result, UrlField::Auth, auth_part)?;
            lib.set_field(cx, result, UrlField::Hostname, host_part)?;
            lib.set_field(cx, result, UrlField::Host, host_part)?;
        }
        return Ok(());
    }
    // Non-string truthy `result.host`: `result.host.indexOf('@') > 0 && result.host.split('@')`.
    let at_s = calls::text(cx, "@")?;
    let idx_fn = calls::read(cx, host, "indexOf")?;
    let idx_v = calls::call_as(cx, idx_fn, host, "result.host.indexOf", &[at_s])?;
    if cx.to_number(idx_v)? > 0.0 {
        let split_fn = calls::read(cx, host, "split")?;
        let parts = calls::call_as(cx, split_fn, host, "result.host.split", &[at_s])?;
        if truthy(cx, parts) {
            let shift_fn = calls::read(cx, parts, "shift")?;
            let auth_part = calls::call_as(cx, shift_fn, parts, "authInHost.shift", &[])?;
            lib.set_field(cx, result, UrlField::Auth, auth_part)?;
            let host_part = calls::call_as(cx, shift_fn, parts, "authInHost.shift", &[])?;
            lib.set_field(cx, result, UrlField::Hostname, host_part)?;
            lib.set_field(cx, result, UrlField::Host, host_part)?;
        }
    }
    Ok(())
}

#[inline(never)]
fn finish_resolve<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    result: Local<'s>,
) -> JsResult<Local<'s>> {
    let href = call_format(cx, lib, result, "result.format")?;
    lib.set_field(cx, result, UrlField::Href, href)?;
    Ok(result)
}

#[inline(never)]
fn set_path_from_parts<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    result: Local<'s>,
    check_non_null: bool,
) -> JsResult<()> {
    let r_pn = lib.get_field(cx, result, UrlField::Pathname)?;
    let r_sr = lib.get_field(cx, result, UrlField::Search)?;
    let needed = if check_non_null {
        !r_pn.is_null() || !r_sr.is_null()
    } else {
        truthy(cx, r_pn) || truthy(cx, r_sr)
    };
    if needed {
        let empty = lib.slot(cx, EMPTY_STR);
        let p_part = if truthy(cx, r_pn) { r_pn } else { empty };
        let s_part = if truthy(cx, r_sr) { r_sr } else { empty };
        let path_js = js_str_add(cx, p_part, s_part)?;
        lib.set_field(cx, result, UrlField::Path, path_js.into())?;
    }
    Ok(())
}

/// Port of `Url.prototype.resolveObject` (`lib/url.js:932-1164`).
#[inline(never)]
fn proto_resolve_object_core<'s>(
    cx: &mut Cx<'s>,
    lib: UrlLegacyLib<'s>,
    this: Local<'s>,
    mut relative: Local<'s>,
) -> JsResult<Local<'s>> {
    if relative.is_string() {
        let rel = lib.new_empty_url(cx)?;
        let k_parse = lib.key(cx, KEY_PARSE)?;
        let parse_prop = calls::read_key(cx, rel.into(), k_parse)?;
        if cx.runs_host(parse_prop, parse_fn) {
            proto_parse_core(
                cx,
                lib,
                rel.into(),
                relative,
                Local::boolean(false),
                Local::boolean(true),
            )?;
        } else {
            calls::call(
                cx,
                parse_prop,
                rel.into(),
                &[relative, Local::boolean(false), Local::boolean(true)],
            )?;
        }
        relative = rel.into();
    }

    let result_obj = lib.new_empty_url(cx)?;
    let result: Local<'s> = result_obj.into();
    object_assign(cx, lib, result_obj, this)?;

    let empty = lib.slot(cx, EMPTY_STR);

    // Hash is always overridden, even when `relative.href === ''`.
    let rel_hash = lib.get_field(cx, relative, UrlField::Hash)?;
    lib.set_field(cx, result, UrlField::Hash, rel_hash)?;

    let rel_href = lib.get_field(cx, relative, UrlField::Href)?;
    if is_empty_js_string(cx, rel_href) {
        return finish_resolve(cx, lib, result);
    }

    // Protocol-relative `//foo/bar`: copy snapshotted `Object.keys(relative)` (except `'protocol'`)
    // through a staging plain object, then `Object.assign(result, staging)` (so an own enumerable
    // `__proto__: null` mutates `staging`'s prototype instead of stripping `result`'s `Url.prototype`).
    let rel_slashes = lib.get_field(cx, relative, UrlField::Slashes)?;
    let rel_proto = lib.get_field(cx, relative, UrlField::Protocol)?;
    if truthy(cx, rel_slashes) && !truthy(cx, rel_proto) {
        let rel_obj = cx.to_object(relative)?;
        let keys = enumerable_own_keys(cx, rel_obj)?;
        let len = cx.array_length(keys).unwrap_or(0);
        let proto_key = lib.field_key(cx, UrlField::Protocol)?;
        let staging = cx.new_object();
        for i in 0..len {
            if (i & 1023) == 0 {
                cx.poll_interrupt()?;
            }
            let k = cx.get_index(keys, i)?;
            if !cx.is_strictly_equal(k, proto_key) {
                let key = cx.to_property_key(k)?;
                let v = calls::read_key(cx, rel_obj.into(), key)?;
                put_key(cx, staging.into(), key, v)?;
            }
        }
        object_assign(cx, lib, result_obj, staging.into())?;
        let res_proto = lib.get_field(cx, result, UrlField::Protocol)?;
        let res_hn = lib.get_field(cx, result, UrlField::Hostname)?;
        let res_pn = lib.get_field(cx, result, UrlField::Pathname)?;
        if is_slashed_proto_val(cx, res_proto)? && truthy(cx, res_hn) && !truthy(cx, res_pn) {
            let slash = lib.slot(cx, SLASH_STR);
            lib.set_field(cx, result, UrlField::Pathname, slash)?;
            lib.set_field(cx, result, UrlField::Path, slash)?;
        }
        return finish_resolve(cx, lib, result);
    }

    // Cross-protocol resolution.
    let res_proto_init = lib.get_field(cx, result, UrlField::Protocol)?;
    if truthy(cx, rel_proto) && !cx.is_strictly_equal(rel_proto, res_proto_init) {
        if !is_slashed_proto_val(cx, rel_proto)? {
            object_assign(cx, lib, result_obj, relative)?;
            return finish_resolve(cx, lib, result);
        }
        lib.set_field(cx, result, UrlField::Protocol, rel_proto)?;
        let rel_host = lib.get_field(cx, relative, UrlField::Host)?;
        if !truthy(cx, rel_host)
            && !matches_file_proto_val(cx, rel_proto)?
            && !is_hostless_proto_val(cx, rel_proto)?
        {
            let rel_pn = lib.get_field(cx, relative, UrlField::Pathname)?;
            let rel_path = val_split_slash(cx, lib, rel_pn, true)?;
            let mut rel_head: usize = 0;
            while let Some(seg) = rel_path.get(rel_head) {
                if (rel_head & 1023) == 0 {
                    cx.poll_interrupt()?;
                }
                rel_head += 1;
                let seg_js = u16_to_js(cx, seg)?;
                lib.set_field(cx, relative, UrlField::Host, seg_js)?;
                if !seg.is_empty() {
                    break;
                }
            }
            let rh_chk = lib.get_field(cx, relative, UrlField::Host)?;
            if !truthy(cx, rh_chk) {
                lib.set_field(cx, relative, UrlField::Host, empty)?;
            }
            let rhn_chk = lib.get_field(cx, relative, UrlField::Hostname)?;
            if !truthy(cx, rhn_chk) {
                lib.set_field(cx, relative, UrlField::Hostname, empty)?;
            }
            let tail = rel_path.get(rel_head..).unwrap_or_default();
            let mut prefix_empties: usize = 0;
            if tail.first().is_none_or(|s| !s.is_empty()) {
                prefix_empties += 1;
            }
            if prefix_empties + tail.len() < 2 {
                prefix_empties += 1;
            }
            let joined = join_u16_with_slash_prefix(prefix_empties, tail);
            let pn_js = u16_to_js(cx, &joined)?;
            lib.set_field(cx, result, UrlField::Pathname, pn_js)?;
        } else {
            let rel_pn = lib.get_field(cx, relative, UrlField::Pathname)?;
            lib.set_field(cx, result, UrlField::Pathname, rel_pn)?;
        }
        let rel_sr = lib.get_field(cx, relative, UrlField::Search)?;
        let rel_q = lib.get_field(cx, relative, UrlField::Query)?;
        let rel_h2 = lib.get_field(cx, relative, UrlField::Host)?;
        let rel_auth = lib.get_field(cx, relative, UrlField::Auth)?;
        let rel_hn = lib.get_field(cx, relative, UrlField::Hostname)?;
        let rel_port = lib.get_field(cx, relative, UrlField::Port)?;
        lib.set_field(cx, result, UrlField::Search, rel_sr)?;
        lib.set_field(cx, result, UrlField::Query, rel_q)?;
        lib.set_field(
            cx,
            result,
            UrlField::Host,
            if truthy(cx, rel_h2) { rel_h2 } else { empty },
        )?;
        lib.set_field(cx, result, UrlField::Auth, rel_auth)?;
        lib.set_field(
            cx,
            result,
            UrlField::Hostname,
            if truthy(cx, rel_hn) { rel_hn } else { rel_h2 },
        )?;
        lib.set_field(cx, result, UrlField::Port, rel_port)?;

        set_path_from_parts(cx, lib, result, false)?;
        let res_sl_chk = lib.get_field(cx, result, UrlField::Slashes)?;
        if !truthy(cx, res_sl_chk) {
            let r_sl = lib.get_field(cx, relative, UrlField::Slashes)?;
            lib.set_field(cx, result, UrlField::Slashes, r_sl)?;
        }
        return finish_resolve(cx, lib, result);
    }

    // Same-protocol / relative-path resolution.
    let res_pn = lib.get_field(cx, result, UrlField::Pathname)?;
    let rel_host_init = lib.get_field(cx, relative, UrlField::Host)?;
    let rel_pn = lib.get_field(cx, relative, UrlField::Pathname)?;
    let res_host_init = lib.get_field(cx, result, UrlField::Host)?;

    let is_source_abs = starts_with_slash(cx, res_pn)?;
    let is_rel_abs = truthy(cx, rel_host_init) || starts_with_slash(cx, rel_pn)?;
    let mut must_end_abs =
        is_rel_abs || is_source_abs || (truthy(cx, res_host_init) && truthy(cx, rel_pn));
    let remove_all_dots = must_end_abs;

    let mut src_path = val_split_segs(cx, lib, res_pn)?;
    let mut rel_path = val_split_segs(cx, lib, rel_pn)?;
    let mut host_val_src = Local::undefined();
    let mut host_val_rel = Local::undefined();

    let res_proto_now = lib.get_field(cx, result, UrlField::Protocol)?;
    let no_leading_slashes = truthy(cx, res_proto_now) && !is_slashed_proto_val(cx, res_proto_now)?;

    if no_leading_slashes {
        lib.set_field(cx, result, UrlField::Hostname, empty)?;
        lib.set_field(cx, result, UrlField::Port, Local::null())?;
        let rh = lib.get_field(cx, result, UrlField::Host)?;
        if truthy(cx, rh) {
            let seg = if let Some(s) = rh.as_string() {
                PathSeg::Units(string_to_u16(cx, s)?)
            } else {
                host_val_src = rh;
                PathSeg::SrcHost
            };
            if src_path.first().is_some_and(PathSeg::is_empty_str) {
                if let Some(first) = src_path.first_mut() {
                    *first = seg;
                }
            } else {
                src_path.insert(0, seg);
            }
        }
        lib.set_field(cx, result, UrlField::Host, empty)?;
        let rel_p_chk = lib.get_field(cx, relative, UrlField::Protocol)?;
        if truthy(cx, rel_p_chk) {
            lib.set_field(cx, relative, UrlField::Hostname, Local::null())?;
            lib.set_field(cx, relative, UrlField::Port, Local::null())?;
            lib.set_field(cx, result, UrlField::Auth, Local::null())?;
            let rel_h = lib.get_field(cx, relative, UrlField::Host)?;
            if truthy(cx, rel_h) {
                let seg = if let Some(s) = rel_h.as_string() {
                    PathSeg::Units(string_to_u16(cx, s)?)
                } else {
                    host_val_rel = rel_h;
                    PathSeg::RelHost
                };
                if rel_path.first().is_some_and(PathSeg::is_empty_str) {
                    if let Some(first) = rel_path.first_mut() {
                        *first = seg;
                    }
                } else {
                    rel_path.insert(0, seg);
                }
            }
            lib.set_field(cx, relative, UrlField::Host, Local::null())?;
        }
        must_end_abs = must_end_abs
            && (rel_path.first().is_some_and(PathSeg::is_empty_str)
                || src_path.first().is_some_and(PathSeg::is_empty_str));
    }

    if is_rel_abs {
        let rel_h = lib.get_field(cx, relative, UrlField::Host)?;
        if truthy(cx, rel_h) || is_empty_js_string(cx, rel_h) {
            let res_h = lib.get_field(cx, result, UrlField::Host)?;
            if !cx.is_strictly_equal(res_h, rel_h) {
                lib.set_field(cx, result, UrlField::Auth, Local::null())?;
            }
            lib.set_field(cx, result, UrlField::Host, rel_h)?;
            let rel_port = lib.get_field(cx, relative, UrlField::Port)?;
            lib.set_field(cx, result, UrlField::Port, rel_port)?;
        }
        let rel_hn = lib.get_field(cx, relative, UrlField::Hostname)?;
        if truthy(cx, rel_hn) || is_empty_js_string(cx, rel_hn) {
            let res_hn = lib.get_field(cx, result, UrlField::Hostname)?;
            if !cx.is_strictly_equal(res_hn, rel_hn) {
                lib.set_field(cx, result, UrlField::Auth, Local::null())?;
            }
            lib.set_field(cx, result, UrlField::Hostname, rel_hn)?;
        }
        let rel_sr = lib.get_field(cx, relative, UrlField::Search)?;
        let rel_q = lib.get_field(cx, relative, UrlField::Query)?;
        lib.set_field(cx, result, UrlField::Search, rel_sr)?;
        lib.set_field(cx, result, UrlField::Query, rel_q)?;
        src_path = rel_path;
    } else if !rel_path.is_empty() {
        src_path.pop();
        src_path.extend(rel_path);
        let rel_sr = lib.get_field(cx, relative, UrlField::Search)?;
        let rel_q = lib.get_field(cx, relative, UrlField::Query)?;
        lib.set_field(cx, result, UrlField::Search, rel_sr)?;
        lib.set_field(cx, result, UrlField::Query, rel_q)?;
    } else {
        let rel_sr = lib.get_field(cx, relative, UrlField::Search)?;
        if !rel_sr.is_undefined_or_null() {
            if no_leading_slashes {
                let first_seg = if src_path.is_empty() {
                    Local::undefined()
                } else {
                    let s = src_path.remove(0);
                    seg_to_js(cx, &s, host_val_src, host_val_rel)?
                };
                lib.set_field(cx, result, UrlField::Host, first_seg)?;
                lib.set_field(cx, result, UrlField::Hostname, first_seg)?;
                split_auth_in_host(cx, lib, result)?;
            }
            lib.set_field(cx, result, UrlField::Search, rel_sr)?;
            let rel_q = lib.get_field(cx, relative, UrlField::Query)?;
            lib.set_field(cx, result, UrlField::Query, rel_q)?;
            set_path_from_parts(cx, lib, result, true)?;
            return finish_resolve(cx, lib, result);
        }
    }

    if src_path.is_empty() {
        lib.set_field(cx, result, UrlField::Pathname, Local::null())?;
        let r_sr = lib.get_field(cx, result, UrlField::Search)?;
        if truthy(cx, r_sr) {
            let p_js = js_prepend_ascii(cx, "/", r_sr)?;
            lib.set_field(cx, result, UrlField::Path, p_js.into())?;
        } else {
            lib.set_field(cx, result, UrlField::Path, Local::null())?;
        }
        return finish_resolve(cx, lib, result);
    }

    let has_trailing_slash = {
        let last_is_dot = src_path.last().is_some_and(|s| s.is_dot() || s.is_dotdot());
        let last_is_empty = src_path.last().is_some_and(PathSeg::is_empty_str);
        let res_h = lib.get_field(cx, result, UrlField::Host)?;
        let rel_h = lib.get_field(cx, relative, UrlField::Host)?;
        ((truthy(cx, res_h) || truthy(cx, rel_h) || src_path.len() > 1) && last_is_dot)
            || last_is_empty
    };

    // Single O(n) reverse pass for `.` and `..` resolution, then prepend remaining `up` `".."`s.
    let mut up: usize = 0;
    let mut kept_rev: Vec<PathSeg> = Vec::with_capacity(src_path.len());
    for seg in src_path.into_iter().rev() {
        if seg.is_dot() {
            continue;
        } else if seg.is_dotdot() {
            up += 1;
        } else if up > 0 {
            up -= 1;
        } else {
            kept_rev.push(seg);
        }
    }
    let prefix_up = if !must_end_abs && !remove_all_dots {
        up
    } else {
        0
    };
    let mut resolved: Vec<PathSeg> = Vec::with_capacity(prefix_up + kept_rev.len() + 2);
    if prefix_up > 0 {
        let dotdot: [u16; 2] = [u16::from(b'.'), u16::from(b'.')];
        for _ in 0..prefix_up {
            resolved.push(PathSeg::Units(dotdot.to_vec()));
        }
    }
    resolved.extend(kept_rev.into_iter().rev());
    src_path = resolved;

    if must_end_abs
        && src_path.first().is_none_or(|s| !s.is_empty_str())
        && match src_path.first() {
            Some(s) => !seg_starts_with_slash(cx, s, host_val_src, host_val_rel)?,
            None => true,
        }
    {
        src_path.insert(0, PathSeg::Units(empty_u16()));
    }

    if has_trailing_slash {
        let ends_slash = (src_path.len() > 1 && src_path.last().is_some_and(PathSeg::is_empty_str))
            || src_path.last().is_some_and(PathSeg::last_is_slash);
        if !ends_slash {
            src_path.push(PathSeg::Units(empty_u16()));
        }
    }

    let is_absolute = match src_path.first() {
        Some(s) if s.is_empty_str() || s.first_is_slash() => true,
        Some(s) => seg_starts_with_slash(cx, s, host_val_src, host_val_rel)?,
        None => false,
    };

    if no_leading_slashes {
        let host_js = if is_absolute || src_path.is_empty() {
            empty
        } else {
            let seg = src_path.remove(0);
            seg_to_js(cx, &seg, host_val_src, host_val_rel)?
        };
        lib.set_field(cx, result, UrlField::Host, host_js)?;
        lib.set_field(cx, result, UrlField::Hostname, host_js)?;
        split_auth_in_host(cx, lib, result)?;
    }

    let res_h_now = lib.get_field(cx, result, UrlField::Host)?;
    if !must_end_abs && truthy(cx, res_h_now) && !src_path.is_empty() {
        must_end_abs = true;
    }

    if must_end_abs && !is_absolute {
        src_path.insert(0, PathSeg::Units(empty_u16()));
    }

    if src_path.is_empty() {
        lib.set_field(cx, result, UrlField::Pathname, Local::null())?;
        lib.set_field(cx, result, UrlField::Path, Local::null())?;
    } else {
        let joined = join_path_segs(cx, &src_path, host_val_src, host_val_rel)?;
        let pn_js = u16_to_js(cx, &joined)?;
        lib.set_field(cx, result, UrlField::Pathname, pn_js)?;
    }

    set_path_from_parts(cx, lib, result, true)?;

    let rel_auth = lib.get_field(cx, relative, UrlField::Auth)?;
    let final_auth = if truthy(cx, rel_auth) {
        rel_auth
    } else {
        lib.get_field(cx, result, UrlField::Auth)?
    };
    lib.set_field(cx, result, UrlField::Auth, final_auth)?;

    let res_sl_end = lib.get_field(cx, result, UrlField::Slashes)?;
    if !truthy(cx, res_sl_end) {
        let r_sl = lib.get_field(cx, relative, UrlField::Slashes)?;
        lib.set_field(cx, result, UrlField::Slashes, r_sl)?;
    }

    finish_resolve(cx, lib, result)
}

// ---- fileURLToPathBuffer (lib/internal/url.js) ---------------------------------------------------

#[inline]
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

/// WHATWG percent-decode on bytes (`lib/internal/url.js` `percentDecode`).
#[inline(never)]
fn percent_decode_bytes(input: &[u8]) -> Vec<u8> {
    let len = input.len();
    let mut out: Vec<u8> = Vec::with_capacity(len);
    let mut i: usize = 0;
    while i < len {
        let b = input.get(i).copied().unwrap_or(0);
        if b == b'%'
            && let Some(hi) = input.get(i + 1).copied().and_then(hex_nibble)
            && let Some(lo) = input.get(i + 2).copied().and_then(hex_nibble)
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    out
}

/// Node's duck-typed `isURL(self)` (`lib/internal/url.js`): accepts `URL` instances and objects
/// with truthy `href`/`protocol` and `undefined` `auth`/`path` (rejects legacy `Url` instances).
#[inline(never)]
fn looks_like_url<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    if v.is_undefined_or_null() {
        return Ok(false);
    }
    for key in ["href", "protocol"] {
        let part = calls::read(cx, v, key)?;
        if !truthy(cx, part) {
            return Ok(false);
        }
    }
    for key in ["auth", "path"] {
        if !calls::read(cx, v, key)?.is_undefined() {
            return Ok(false);
        }
    }
    Ok(true)
}

#[inline(never)]
fn buffer_from_bytes<'s>(
    cx: &mut Cx<'s>,
    buf_ctor: Local<'s>,
    buf_from: Local<'s>,
    bytes: &[u8],
) -> JsResult<Local<'s>> {
    let ab_proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let ab = cx.allocate_array_buffer(ab_proto, bytes.len() as u64, None)?;
    if !bytes.is_empty() {
        cx.write_buffer_bytes(ab, 0, bytes)?;
    }
    let byte_len = Local::number(bytes.len() as f64);
    calls::call(
        cx,
        buf_from,
        buf_ctor,
        &[ab.into(), Local::int32(0), byte_len],
    )
}

/// `fileURLToPathBuffer(path, options = {})` (`lib/internal/url.js`).
#[inline(never)]
fn file_url_to_path_buffer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let lib = UrlLegacyLib::of(cx, &args);
    let path_arg = args.get(0);
    let options = args.get(1);

    let windows_val = if options.is_undefined_or_null() {
        Local::undefined()
    } else {
        calls::read(cx, options, "windows")?
    };
    let windows = if windows_val.is_undefined_or_null() {
        cfg!(windows)
    } else {
        truthy(cx, windows_val)
    };

    let url_val: Local<'s> = if path_arg.is_string() {
        let whatwg_url = lib.slot(cx, WHATWG_URL);
        calls::construct(cx, whatwg_url, &[path_arg])?
    } else if looks_like_url(cx, path_arg)? {
        path_arg
    } else {
        return Err(throw_invalid_arg_type(
            cx,
            "path",
            &["string", "URL"],
            path_arg,
        ));
    };

    let proto = calls::read(cx, url_val, "protocol")?;
    let is_file = match proto.as_string() {
        Some(s) if cx.string_len(s) == 5 => {
            let f = cx.flatten(s)?;
            cx.code_unit_at(f, 0) == Some(u16::from(b'f'))
                && cx.code_unit_at(f, 1) == Some(u16::from(b'i'))
                && cx.code_unit_at(f, 2) == Some(u16::from(b'l'))
                && cx.code_unit_at(f, 3) == Some(u16::from(b'e'))
                && cx.code_unit_at(f, 4) == Some(u16::from(b':'))
        }
        _ => false,
    };
    if !is_file {
        let mut text = Text::new();
        text.push("The URL must be of scheme file");
        return Err(errors::throw(cx, Code::InvalidUrlScheme, text));
    }

    let k = lib.keep(cx)?;
    let hostname = calls::read(cx, url_val, "hostname")?;
    let no_host = is_empty_js_string(cx, hostname);

    if !windows && !no_host {
        return Err(errors::throw_with(
            cx,
            Code::InvalidFileUrlHost,
            &[process::platform()],
        ));
    }

    // Shared Buffer.from(pathname, 'utf8') -> percentDecode -> Buffer (Win32 swaps `/` -> `\`).
    let buf_mod = get(cx, k, "node:buffer")?;
    let buf_ctor = calls::read(cx, buf_mod, "Buffer")?;
    let buf_from = calls::read(cx, buf_ctor, "from")?;
    let mut pathname = calls::read(cx, url_val, "pathname")?;
    if windows {
        let pn_str = to_str(cx, pathname)?;
        let mut pn_units = string_to_u16(cx, pn_str)?;
        for c in &mut pn_units {
            if *c == u16::from(b'/') {
                *c = u16::from(b'\\');
            }
        }
        pathname = u16_to_js(cx, &pn_units)?;
    }
    let utf8 = calls::text(cx, "utf8")?;
    let raw_buf = calls::call(cx, buf_from, buf_ctor, &[pathname, utf8])?;
    let raw_bytes = ViewBytes::of(cx, raw_buf)?.read(cx)?;
    let decoded = percent_decode_bytes(&raw_bytes);
    let decoded_buf = buffer_from_bytes(cx, buf_ctor, buf_from, &decoded)?;

    if !windows {
        return Ok(decoded_buf);
    }

    if !no_host {
        let dtu = lib.slot(cx, DOMAIN_TO_UNICODE);
        let dom_js = calls::call(cx, dtu, Local::undefined(), &[hostname])?;
        let ascii = calls::text(cx, "ascii")?;
        let slashes_s = calls::text(cx, "\\\\")?;
        let prefix = calls::call(cx, buf_from, buf_ctor, &[slashes_s, ascii])?;
        let domain_buf = calls::call(cx, buf_from, buf_ctor, &[dom_js, utf8])?;
        let list = cx.create_array_from_list(&[prefix, domain_buf, decoded_buf])?;
        let buf_concat = calls::read(cx, buf_ctor, "concat")?;
        return calls::call(cx, buf_concat, buf_ctor, &[list.into()]);
    }

    let letter = decoded.get(1).copied().unwrap_or(0) | 0x20;
    let sep = decoded.get(2).copied().unwrap_or(0);
    if !letter.is_ascii_lowercase() || sep != b':' {
        return Err(throw_with_input(
            cx,
            Code::InvalidFileUrlPath,
            "File URL path must be absolute",
            url_val,
        ));
    }
    let sub = calls::read(cx, decoded_buf, "subarray")?;
    calls::call(cx, sub, decoded_buf, &[Local::int32(1)])
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
    use crate::runtime::Runtime;

    fn run_fast_paths(code: &str, fast: bool) -> String {
        let out: Arc<Mutex<Vec<u8>>> = Arc::default();
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_owned(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&out)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        };
        let status = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let mut rt = Runtime::new(opts).expect("runtime");
                rt.isolate()
                    .with_cx(|cx| {
                        // Pre-load `node:buffer` and `process` (`node:events`) before disabling
                        // human fast paths (their first-load record setup uses unchecked
                        // `set_dense_item`).
                        let g = cx.global();
                        let _ = cx.get(g, "Buffer")?;
                        let _ = cx.get(g, "process")?;
                        cx.set_human_fast_paths(fast);
                        Ok(())
                    })
                    .unwrap_or_else(|e| panic!("uncaught: {}", e.message));
                rt.run_main()
            })
            .unwrap()
            .join()
            .expect("no panic");
        let text: String =
            String::from_utf8_lossy(&out.lock().unwrap_or_else(PoisonError::into_inner))
                .into_owned();
        assert_eq!(status, 0, "fast={fast}: {text}");
        text
    }

    /// `node:url` legacy and `node:querystring` populate their closure records safely even when
    /// `Cx::set_human_fast_paths(false)` disables `Cx::set_dense_item`.
    #[test]
    fn human_fast_paths_off_url_and_qs() {
        let code = "\
const url = require('node:url');\n\
const qs = require('node:querystring');\n\
let warns = 0;\n\
process.emitWarning = (_m, _t, c) => { if (c === 'DEP0169' || c === 'DEP0170') warns++; };\n\
const u = url.parse('http://example.com:80/a?x=1&y=2', true);\n\
const u2 = url.parse('http://a:b:c/d');\n\
const u3 = url.parse('http://a:b:c/e');\n\
console.log(u.host, u.query.x, u.query.y, url.format(u), url.resolve('http://a/b/c', '../d'));\n\
console.log(u2.hostname, u3.hostname, warns, qs.stringify({ a: 'b c', d: [1, 2] }), JSON.stringify(qs.parse('a=1&b=2')));\n\
console.log(url.fileURLToPathBuffer('file:///a%20b', { windows: false }).toString());\n";
        let on = run_fast_paths(code, true);
        let off = run_fast_paths(code, false);
        assert_eq!(off, on);
        assert_eq!(
            off,
            "example.com:80 1 2 http://example.com:80/a?x=1&y=2 http://a/d\n\
             a a 2 a=b%20c&d=1&d=2 {\"a\":\"1\",\"b\":\"2\"}\n\
             /a b\n"
        );
    }
}

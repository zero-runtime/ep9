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
// Ported for ep9 from Node.js lib/querystring.js and lib/internal/querystring.js (v24.22.1).

//! `node:querystring` in Rust as a table of host functions (`ep9_vm::HostTable`): a port of
//! node v24.22.1's `lib/querystring.js` and `lib/internal/querystring.js` (MIT,
//! THIRD-PARTY-LICENSE "Node.js").
//!
//! ```text
//!  exports  { unescapeBuffer, unescape, escape, stringify, encode, parse, decode }
//!  record   [K, exports, first_unescape, first_escape, first_unescape_buf, first_parse,
//!            first_stringify, keys.., first_pop]
//!  parse    reads exports.unescape at each call; fast path when untouched & default sep/eq
//!  stringify reads exports.escape at each call; fast path via own_enumerable_fields
//!  unescape strict UTF-8 percent-decode in Rust; on failure calls exports.unescapeBuffer(s, d).toString()
//! ```
//!
//! No JS file runs for this module. `url_legacy.rs` shares [`encode_str_value`],
//! [`decode_uri_component_str`], [`parse_default`] and [`stringify_default`].
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, FlatStr, HostTable, JsKey, JsObject, JsResult, JsStr, JsString, Local, OwnKind,
    PropAttrs, ToPrimitiveHint,
};

use super::buffer::ViewBytes;
use super::buffer::check::{self, old_kind};
use super::crypto::calls;
use super::errors::{self, Code};
use super::get;
use crate::keep;

/// Stack trace file name, matching node.
const FILE: &str = "node:querystring";

/// Record slots (closure data of every exported host function).
const KEEP: u64 = 0;
const EXPORTS: u64 = 1;
const FIRST_UNESCAPE: u64 = 2;
const FIRST_ESCAPE: u64 = 3;
const FIRST_UNESCAPE_BUF: u64 = 4;
const FIRST_PARSE: u64 = 5;
const FIRST_STRINGIFY: u64 = 6;
const KEY_UNESCAPE: u64 = 7;
const KEY_ESCAPE: u64 = 8;
const KEY_UNESCAPE_BUF: u64 = 9;
const KEY_PARSE: u64 = 10;
const KEY_STRINGIFY: u64 = 11;
const KEY_MAX_KEYS: u64 = 12;
const KEY_DECODE_URI: u64 = 13;
const KEY_ENCODE_URI: u64 = 14;
const KEY_POP: u64 = 15;
const EMPTY: u64 = 16;
const AMP: u64 = 17;
const EQ: u64 = 18;
const SLOTS: usize = 19;

/// Characters that do not need escaping in `querystring.escape` (`lib/querystring.js:229`):
/// `! ' ( ) * - . 0-9 A-Z _ a-z ~`.
pub(super) const NO_ESCAPE_QS: [u8; 128] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 0x00 - 0x0F
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 0x10 - 0x1F
    0, 1, 0, 0, 0, 0, 0, 1, 1, 1, 1, 0, 0, 1, 1, 0, // 0x20 - 0x2F
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, // 0x30 - 0x3F
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, // 0x40 - 0x4F
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 1, // 0x50 - 0x5F
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, // 0x60 - 0x6F
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 1, 0, // 0x70 - 0x7F
];

/// Characters that do not need escaping in `url.format` auth (`lib/url.js:833`):
/// same as [`NO_ESCAPE_QS`] plus `:`.
pub(super) const NO_ESCAPE_AUTH: [u8; 128] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 0x00 - 0x0F
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 0x10 - 0x1F
    0, 1, 0, 0, 0, 0, 0, 1, 1, 1, 1, 0, 0, 1, 1, 0, // 0x20 - 0x2F
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, // 0x30 - 0x3F
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, // 0x40 - 0x4F
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 1, // 0x50 - 0x5F
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, // 0x60 - 0x6F
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 1, 0, // 0x70 - 0x7F
];

old_kind! {
    unescape_buffer_fn => unescape_buffer;
    unescape_fn => qs_unescape;
    escape_fn => qs_escape;
    stringify_fn => stringify;
    parse_fn => parse;
}

fn exports_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.method("unescapeBuffer", 2, unescape_buffer_fn)
        .attrs(all)
        .constructs();
    t.method("unescape", 2, unescape_fn)
        .named("qsUnescape")
        .attrs(all)
        .constructs();
    t.method("escape", 1, escape_fn)
        .named("qsEscape")
        .attrs(all)
        .constructs();
    t.method("stringify", 4, stringify_fn)
        .attrs(all)
        .constructs();
    t.same("encode", "stringify").attrs(all);
    t.method("parse", 4, parse_fn).attrs(all).constructs();
    t.same("decode", "parse").attrs(all);
}

#[inline(never)]
fn record_set<'s>(cx: &mut Cx<'s>, record: Local<'s>, i: u64, v: Local<'s>) -> JsResult<()> {
    if cx.set_dense_item(record, i, v) {
        return Ok(());
    }
    let Some(o) = record.as_object() else {
        return Err(calls::type_error(
            cx,
            "ep9_rt: querystring record is not an object",
        ));
    };
    cx.create_data_property_index_or_throw(o, i, v)
}

/// Makes the exports of `node:querystring`.
#[inline(never)]
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let record = cx.new_record(&[Local::undefined(); SLOTS]);
    let rec_val: Local<'s> = record.into();
    let exports = cx.new_object();
    cx.define_host_members(exports, exports_table, record)?;
    record_set(cx, rec_val, KEEP, k.into())?;
    record_set(cx, rec_val, EXPORTS, exports.into())?;
    for (slot, name) in [
        (FIRST_UNESCAPE, "unescape"),
        (FIRST_ESCAPE, "escape"),
        (FIRST_UNESCAPE_BUF, "unescapeBuffer"),
        (FIRST_PARSE, "parse"),
        (FIRST_STRINGIFY, "stringify"),
    ] {
        let f = calls::read(cx, exports.into(), name)?;
        record_set(cx, rec_val, slot, f)?;
    }
    for (slot, name) in [
        (KEY_UNESCAPE, "unescape"),
        (KEY_ESCAPE, "escape"),
        (KEY_UNESCAPE_BUF, "unescapeBuffer"),
        (KEY_PARSE, "parse"),
        (KEY_STRINGIFY, "stringify"),
        (KEY_MAX_KEYS, "maxKeys"),
        (KEY_DECODE_URI, "decodeURIComponent"),
        (KEY_ENCODE_URI, "encodeURIComponent"),
        (KEY_POP, "pop"),
    ] {
        let key = cx.key(name);
        record_set(cx, rec_val, slot, key.into())?;
    }
    let empty_s = calls::text(cx, "")?;
    record_set(cx, rec_val, EMPTY, empty_s)?;
    let amp_s = calls::text(cx, "&")?;
    record_set(cx, rec_val, AMP, amp_s)?;
    let eq_s = calls::text(cx, "=")?;
    record_set(cx, rec_val, EQ, eq_s)?;
    Ok(exports.into())
}

/// Handle to the `node:querystring` module record.
#[derive(Clone, Copy)]
struct QsLib<'s> {
    record: Local<'s>,
}

impl<'s> QsLib<'s> {
    #[inline]
    fn of(cx: &Cx<'s>, args: &Args<'s>) -> QsLib<'s> {
        QsLib {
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
                "ep9_rt: querystring record has no key",
            )),
        }
    }

    #[inline(never)]
    fn exports(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        match self.slot(cx, EXPORTS).as_object() {
            Some(o) => Ok(o),
            None => Err(calls::type_error(
                cx,
                "ep9_rt: querystring record has no exports",
            )),
        }
    }

    #[inline(never)]
    fn keep(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        match self.slot(cx, KEEP).as_object() {
            Some(o) => Ok(o),
            None => Err(calls::type_error(
                cx,
                "ep9_rt: querystring record has no keep table",
            )),
        }
    }

    /// Reads `QueryString.<member>` with a zero-lookup fast path when untouched.
    #[inline(never)]
    fn read_member(
        self,
        cx: &mut Cx<'s>,
        key_slot: u64,
        first_slot: u64,
    ) -> JsResult<(Local<'s>, bool)> {
        let exports = self.exports(cx)?;
        let key = self.key(cx, key_slot)?;
        let first = self.slot(cx, first_slot);
        if cx.own_is_as(exports, key, first, false) {
            return Ok((first, true));
        }
        let v = calls::read_key(cx, exports.into(), key)?;
        let is_first = v.is_same_bits(&first);
        Ok((v, is_first))
    }
}

// ---- shared helpers for url_legacy.rs ------------------------------------------------------------

/// Calls `querystring.parse(s)` with default `sep`/`eq`/`options`, respecting user replacement
/// of `require('querystring').parse` and `require('querystring').unescape`.
#[inline(never)]
pub(super) fn parse_default<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    s: Local<'s, JsString>,
) -> JsResult<Local<'s>> {
    Ok(parse_default_tracked(cx, k, s)?.0)
}

/// Like [`parse_default`], also reporting whether any user JS hook could have executed during
/// parsing (duplicate key `.pop` lookup, malformed `%` fallback into `Buffer.toString`, or a
/// replaced `querystring.parse` / `querystring.unescape`).
#[inline(never)]
pub(super) fn parse_default_tracked<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    s: Local<'s, JsString>,
) -> JsResult<(Local<'s>, bool)> {
    let qs = get(cx, k, "node:querystring")?;
    let parse_prop = calls::read(cx, qs, "parse")?;
    if cx.runs_host(parse_prop, parse_fn) {
        let lib = QsLib {
            record: cx.closure_data(parse_prop),
        };
        let mut ran_js = false;
        let res = parse_str_default(cx, lib, s, &mut ran_js)?;
        return Ok((res, ran_js));
    }
    Ok((calls::call(cx, parse_prop, qs, &[s.into()])?, true))
}

/// Calls `querystring.parse(v)` for an arbitrary JS value `v` (used when a setter transformed
/// `this.query` to a non-string before `parseQueryString` runs).
#[inline(never)]
pub(super) fn parse_value_default<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(s) = v.as_string() {
        return parse_default(cx, k, s);
    }
    let qs = get(cx, k, "node:querystring")?;
    let parse_prop = calls::read(cx, qs, "parse")?;
    if cx.runs_host(parse_prop, parse_fn) {
        return Ok(cx.new_object_with_proto(Local::null()).into());
    }
    calls::call(cx, parse_prop, qs, &[v])
}

/// Calls `querystring.stringify(obj)` with default `sep`/`eq`/`options`, respecting user
/// replacement of `require('querystring').stringify` and `require('querystring').escape`.
#[inline(never)]
pub(super) fn stringify_default<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    obj: Local<'s>,
) -> JsResult<Local<'s>> {
    let qs = get(cx, k, "node:querystring")?;
    let stringify_prop = calls::read(cx, qs, "stringify")?;
    if cx.runs_host(stringify_prop, stringify_fn) {
        let lib = QsLib {
            record: cx.closure_data(stringify_prop),
        };
        let amp = lib.slot(cx, AMP);
        let eq = lib.slot(cx, EQ);
        return stringify_core(cx, lib, obj, amp, eq, Local::undefined());
    }
    calls::call(cx, stringify_prop, qs, &[obj])
}

/// True when `node:querystring` either has not been loaded yet or still has ALL 5 of its
/// initial own data properties (`stringify`, `escape`, `parse`, `unescape`, `unescapeBuffer`),
/// checked WITHOUT invoking any JS getter.
#[inline(never)]
pub(super) fn is_all_untouched<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<bool> {
    let Some(qs_val) = keep::mods_get(cx, k, "node:querystring")? else {
        return Ok(true);
    };
    let Some(qs) = qs_val.as_object() else {
        return Ok(false);
    };
    let Some(desc) = cx.get_own_property(qs, "stringify")? else {
        return Ok(false);
    };
    let Some(stringify_prop) = desc.value else {
        return Ok(false);
    };
    if !cx.runs_host(stringify_prop, stringify_fn) {
        return Ok(false);
    }
    let lib = QsLib {
        record: cx.closure_data(stringify_prop),
    };
    for (k_slot, f_slot) in [
        (KEY_STRINGIFY, FIRST_STRINGIFY),
        (KEY_ESCAPE, FIRST_ESCAPE),
        (KEY_PARSE, FIRST_PARSE),
        (KEY_UNESCAPE, FIRST_UNESCAPE),
        (KEY_UNESCAPE_BUF, FIRST_UNESCAPE_BUF),
    ] {
        let key = lib.key(cx, k_slot)?;
        let first = lib.slot(cx, f_slot);
        if !cx.own_is_as(qs, key, first, false) {
            return Ok(false);
        }
    }
    Ok(true)
}

// ---- encodeStr (lib/internal/querystring.js:68-137) ----------------------------------------------

#[inline(always)]
fn hex_digit(nibble: u8) -> u8 {
    let n = nibble & 0x0F;
    if n < 10 { b'0' + n } else { b'A' + (n - 10) }
}

#[inline]
fn push_hex(b: u8, out: &mut Vec<u8>) {
    let esc = [b'%', hex_digit(b >> 4), hex_digit(b)];
    out.extend_from_slice(&esc);
}

/// Percent-encodes one non-ASCII UTF-16 code unit `c` (with optional following unit `next`
/// for surrogate pairs) into `out`. Returns `Ok(true)` if `next` was consumed, `Ok(false)` if
/// only `c` was consumed, or `Err(())` for a trailing surrogate (`ERR_INVALID_URI`).
#[inline(never)]
fn push_non_ascii_utf8_hex(c: u16, next: Option<u16>, out: &mut Vec<u8>) -> Result<bool, ()> {
    let (bytes, len, consumed_next) = if c < 0x800 {
        (
            [0xC0 | ((c >> 6) as u8), 0x80 | ((c & 0x3F) as u8), 0, 0],
            2usize,
            false,
        )
    } else if !(0xD800..0xE000).contains(&c) {
        (
            [
                0xE0 | ((c >> 12) as u8),
                0x80 | (((c >> 6) & 0x3F) as u8),
                0x80 | ((c & 0x3F) as u8),
                0,
            ],
            3,
            false,
        )
    } else {
        let Some(c2) = next else {
            return Err(());
        };
        let cp = 0x10000 + (((u32::from(c) & 0x3FF) << 10) | (u32::from(c2) & 0x3FF));
        (
            [
                0xF0 | ((cp >> 18) as u8),
                0x80 | (((cp >> 12) & 0x3F) as u8),
                0x80 | (((cp >> 6) & 0x3F) as u8),
                0x80 | ((cp & 0x3F) as u8),
            ],
            4,
            true,
        )
    };
    for &b in bytes.get(..len).unwrap_or_default() {
        push_hex(b, out);
    }
    Ok(consumed_next)
}

#[inline(always)]
fn is_no_escape(table: &[u8; 128], b: u8) -> bool {
    table.get(usize::from(b)).copied() == Some(1)
}

/// VM maximum string length (`crates/ep9_vm/src/string.rs`).
const MAX_STRING_LEN: usize = (1 << 29) - 24;

/// Maximum buffered output bytes in [`stringify_fast`] before delegating to the rope-based slow path.
const MAX_FAST_OUT: usize = 256 * 1024;

enum EncodeErr {
    InvalidUri,
    TooLong,
}

#[cold]
#[inline(never)]
fn throw_encode_err(cx: &mut Cx<'_>, err: EncodeErr) -> ep9_vm::Throw {
    match err {
        EncodeErr::InvalidUri => throw_invalid_uri(cx),
        EncodeErr::TooLong => cx.throw_range_error("Invalid string length"),
    }
}

/// Percent-encodes `units` according to `table` into `out` (appends only when returning `Ok(true)`).
/// Returns `Ok(false)` if no character needed escaping, `Ok(true)` if escaped bytes were appended
/// to `out`, `Err(EncodeErr::InvalidUri)` for a trailing surrogate (`ERR_INVALID_URI`), or
/// `Err(EncodeErr::TooLong)` past [`MAX_STRING_LEN`].
///
/// Exact match with Node's `encodeStr` (`lib/internal/querystring.js:68-137`), including
/// surrogate arithmetic (`0xD800..=0xDFFF` paired with next unit masked by `0x3FF`).
#[inline(never)]
fn encode_str_units(
    units: JsStr<'_>,
    table: &[u8; 128],
    out: &mut Vec<u8>,
) -> Result<bool, EncodeErr> {
    match units {
        JsStr::Latin1(bytes) => {
            let Some(first) = bytes
                .iter()
                .position(|&b| b >= 0x80 || !is_no_escape(table, b))
            else {
                return Ok(false);
            };
            if out.len().saturating_add(bytes.len()) > MAX_STRING_LEN {
                return Err(EncodeErr::TooLong);
            }
            out.reserve(bytes.len().min(MAX_STRING_LEN - out.len()));
            if let Some(prefix) = bytes.get(..first) {
                out.extend_from_slice(prefix);
            }
            for &b in bytes.get(first..).unwrap_or_default() {
                if b < 0x80 {
                    if is_no_escape(table, b) {
                        out.push(b);
                    } else {
                        push_hex(b, out);
                    }
                } else {
                    let _ = push_non_ascii_utf8_hex(u16::from(b), None, out);
                }
                if out.len() > MAX_STRING_LEN {
                    return Err(EncodeErr::TooLong);
                }
            }
            Ok(true)
        }
        JsStr::Utf16(slice) => {
            let Some(first) = slice
                .iter()
                .position(|&c| c >= 0x80 || !is_no_escape(table, c as u8))
            else {
                return Ok(false);
            };
            if out.len().saturating_add(slice.len()) > MAX_STRING_LEN {
                return Err(EncodeErr::TooLong);
            }
            out.reserve(slice.len().min(MAX_STRING_LEN - out.len()));
            for &c in slice.get(..first).unwrap_or_default() {
                out.push(c as u8);
            }
            let mut i = first;
            let len = slice.len();
            while i < len {
                let c = slice.get(i).copied().unwrap_or(0);
                if c < 0x80 {
                    let b = c as u8;
                    if is_no_escape(table, b) {
                        out.push(b);
                    } else {
                        push_hex(b, out);
                    }
                    i += 1;
                } else {
                    let next = slice.get(i + 1).copied();
                    let Ok(consumed_next) = push_non_ascii_utf8_hex(c, next, out) else {
                        return Err(EncodeErr::InvalidUri);
                    };
                    i += if consumed_next { 2 } else { 1 };
                }
                if out.len() > MAX_STRING_LEN {
                    return Err(EncodeErr::TooLong);
                }
            }
            Ok(true)
        }
    }
}

/// Appends the percent-encoded ASCII bytes of `units` directly to `out` (always appends, even if
/// nothing needed escaping). Used by `stringify` fast path.
fn append_encoded_units(
    units: JsStr<'_>,
    table: &[u8; 128],
    out: &mut Vec<u8>,
) -> Result<(), EncodeErr> {
    if !encode_str_units(units, table, out)? {
        if out.len().saturating_add(units.len()) > MAX_STRING_LEN {
            return Err(EncodeErr::TooLong);
        }
        match units {
            JsStr::Latin1(bytes) => out.extend_from_slice(bytes),
            JsStr::Utf16(slice) => {
                out.reserve(slice.len());
                for &c in slice {
                    out.push(c as u8);
                }
            }
        }
    }
    Ok(())
}

#[cold]
#[inline(never)]
fn throw_invalid_uri(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    errors::throw_with(cx, Code::InvalidUri, &[])
}

/// Node's `encodeStr(value, noEscapeTable, hexTable)` for any JS value.
/// Used by `qsEscape` and `url_legacy::format` (`auth`).
pub(super) fn encode_str_value<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    table: &[u8; 128],
) -> JsResult<Local<'s>> {
    if let Some(s) = v.as_string() {
        if cx.string_len(s) == 0 {
            return Ok(v);
        }
        let flat = cx.flatten(s)?;
        let mut out: Vec<u8> = Vec::new();
        let res = encode_str_units(cx.json_units(flat), table, &mut out);
        return match res {
            Ok(false) => Ok(v),
            Ok(true) => Ok(cx.new_string_latin1(&out)?.into()),
            Err(e) => Err(throw_encode_err(cx, e)),
        };
    }
    encode_str_non_string(cx, v, table)
}

#[cold]
#[inline(never)]
fn encode_str_non_string<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    table: &[u8; 128],
) -> JsResult<Local<'s>> {
    let len_val = cx.get_v(v, "length")?;
    if len_val.as_number() == Some(0.0) {
        return Ok(cx.new_string("")?.into());
    }
    let len = check::compared(cx, len_val)?;
    if len.is_nan() || len <= 0.0 {
        return Ok(v);
    }
    let s = cx.to_string(v)?;
    let flat = cx.flatten(s)?;
    let str_len = cx.string_len(s);
    let mut units: Vec<u16> = Vec::with_capacity(str_len);
    cx.push_code_units(flat, 0, str_len, &mut units);
    let mut out: Vec<u8> = Vec::new();
    let mut last_pos: usize = 0;
    let mut i: usize = 0;
    'outer: while (i as f64) < len {
        if i & 4095 == 4095 {
            cx.poll_interrupt()?;
        }
        let mut unit = units.get(i).copied();
        while let Some(c) = unit
            && c < 0x80
        {
            if !is_no_escape(table, c as u8) {
                for &p in units.get(last_pos..i).unwrap_or_default() {
                    out.push(p as u8);
                }
                last_pos = i + 1;
                push_hex(c as u8, &mut out);
            }
            i += 1;
            if (i as f64) == len {
                break 'outer;
            }
            if i & 4095 == 4095 {
                cx.poll_interrupt()?;
            }
            unit = units.get(i).copied();
        }
        for &p in units.get(last_pos..i).unwrap_or_default() {
            out.push(p as u8);
        }
        // Out-of-bounds (`None` -> JS `NaN`) enters the surrogate branch with `c1 = 0` (`0xD800 & 0x3FF == 0`).
        let c = unit.unwrap_or(0xD800);
        let next = if ((i + 1) as f64) < len {
            Some(units.get(i + 1).copied().unwrap_or(0))
        } else {
            None
        };
        let Ok(consumed_next) = push_non_ascii_utf8_hex(c, next, &mut out) else {
            return Err(throw_invalid_uri(cx));
        };
        i += if consumed_next { 2 } else { 1 };
        last_pos = i;
        if out.len() > (1usize << 29) - 24 {
            return Err(cx.throw_range_error("Invalid string length"));
        }
    }
    if last_pos == 0 {
        return Ok(v);
    }
    if (last_pos as f64) < len {
        let mut tail: Vec<u16> = Vec::with_capacity(out.len() + str_len.saturating_sub(last_pos));
        for &b in &out {
            tail.push(u16::from(b));
        }
        tail.extend_from_slice(units.get(last_pos..).unwrap_or_default());
        return Ok(cx.new_string_utf16(&tail)?.into());
    }
    Ok(cx.new_string_latin1(&out)?.into())
}

// ---- strict decodeURIComponent (ECMA-262 19.2.6.2) -----------------------------------------------

#[inline(always)]
fn unhex(c: u16) -> Option<u8> {
    match c {
        0x30..=0x39 => Some((c - 0x30) as u8),
        0x41..=0x46 => Some((c - 0x41 + 10) as u8),
        0x61..=0x66 => Some((c - 0x61 + 10) as u8),
        _ => None,
    }
}

#[inline(always)]
fn hex_byte(hi: u16, lo: u16) -> Option<u8> {
    Some((unhex(hi)? << 4) | unhex(lo)?)
}

enum DecodedUnits {
    Latin1(Vec<u8>),
    Utf16(Vec<u16>),
}

/// Decodes `%XX` UTF-8 escapes according to ECMAScript `decodeURIComponent`.
/// Returns `Ok(None)` when no `%` is present, `Ok(Some(..))` on success, `Err(())` on invalid URI.
fn decode_uri_units(units: JsStr<'_>) -> Result<Option<DecodedUnits>, ()> {
    let len = units.len();
    let first_pct = match units {
        JsStr::Latin1(bytes) => bytes.iter().position(|&b| b == b'%'),
        JsStr::Utf16(slice) => slice.iter().position(|&c| c == u16::from(b'%')),
    };
    let Some(first) = first_pct else {
        return Ok(None);
    };
    let unit_at = |idx: usize| -> Option<u16> {
        match units {
            JsStr::Latin1(bytes) => bytes.get(idx).map(|&b| u16::from(b)),
            JsStr::Utf16(slice) => slice.get(idx).copied(),
        }
    };
    let mut latin1: Option<Vec<u8>> = match units {
        JsStr::Latin1(bytes) => {
            let mut v: Vec<u8> = Vec::with_capacity(len);
            v.extend_from_slice(bytes.get(..first).unwrap_or_default());
            Some(v)
        }
        JsStr::Utf16(_) => None,
    };
    let mut utf16: Vec<u16> = match units {
        JsStr::Latin1(_) => {
            let empty: Vec<u16> = Vec::new();
            empty
        }
        JsStr::Utf16(slice) => {
            let mut v: Vec<u16> = Vec::with_capacity(len);
            v.extend_from_slice(slice.get(..first).unwrap_or_default());
            v
        }
    };
    let push_unit = |u: u16, latin1: &mut Option<Vec<u8>>, utf16: &mut Vec<u16>| {
        if let Some(buf) = latin1.as_mut() {
            if u <= 0xFF {
                buf.push(u as u8);
                return;
            }
            utf16.reserve(buf.len() + 16);
            for &b in buf.iter() {
                utf16.push(u16::from(b));
            }
            *latin1 = None;
        }
        utf16.push(u);
    };
    let mut k = first;
    while k < len {
        let c = unit_at(k).unwrap_or(0);
        if c != u16::from(b'%') {
            push_unit(c, &mut latin1, &mut utf16);
            k += 1;
            continue;
        }
        let (Some(h1), Some(h2)) = (unit_at(k + 1), unit_at(k + 2)) else {
            return Err(());
        };
        let Some(b0) = hex_byte(h1, h2) else {
            return Err(());
        };
        k += 3;
        if b0 < 0x80 {
            push_unit(u16::from(b0), &mut latin1, &mut utf16);
            continue;
        }
        let n: usize = match b0 {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => return Err(()),
        };
        let mut seq = [0u8; 4];
        seq[0] = b0;
        for slot in seq.get_mut(1..n).unwrap_or_default() {
            if unit_at(k) != Some(u16::from(b'%')) {
                return Err(());
            }
            let (Some(a), Some(b)) = (unit_at(k + 1), unit_at(k + 2)) else {
                return Err(());
            };
            let Some(byte) = hex_byte(a, b) else {
                return Err(());
            };
            if byte & 0xC0 != 0x80 {
                return Err(());
            }
            *slot = byte;
            k += 3;
        }
        let Ok(text) = core::str::from_utf8(seq.get(..n).unwrap_or_default()) else {
            return Err(());
        };
        let Some(ch) = text.chars().next() else {
            return Err(());
        };
        let mut pair = [0u16; 2];
        for u in ch.encode_utf16(&mut pair) {
            push_unit(*u, &mut latin1, &mut utf16);
        }
    }
    Ok(Some(match latin1 {
        Some(buf) => DecodedUnits::Latin1(buf),
        None => DecodedUnits::Utf16(utf16),
    }))
}

/// Fast zero-allocation stack-buffer `%XX` decode for short Latin-1 byte slices (`len <= 256`).
/// Returns `Ok(None)` if no `%` is present, `Ok(Some(out_len))` if decoded into `buf[..out_len]`,
/// `Err(true)` if a decoded code point exceeds `0xFF` (needs UTF-16 fallback), or `Err(false)` on
/// malformed URI.
#[inline]
fn decode_uri_latin1_stack(
    bytes: &[u8],
    plus_to_space: bool,
    buf: &mut [u8; 256],
) -> Result<Option<usize>, bool> {
    let len = bytes.len();
    let mut first = len;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'%' || (plus_to_space && b == b'+') {
            first = i;
            break;
        }
    }
    if first == len {
        return Ok(None);
    }
    if let (Some(dst), Some(src)) = (buf.get_mut(..first), bytes.get(..first)) {
        dst.copy_from_slice(src);
    }
    let mut out_len = first;
    let mut k = first;
    while k < len {
        let b = bytes.get(k).copied().unwrap_or(0);
        if b != b'%' {
            if let Some(slot) = buf.get_mut(out_len) {
                *slot = if plus_to_space && b == b'+' { b' ' } else { b };
            }
            out_len += 1;
            k += 1;
            continue;
        }
        let (Some(&h1), Some(&h2)) = (bytes.get(k + 1), bytes.get(k + 2)) else {
            return Err(false);
        };
        let Some(b0) = hex_byte(u16::from(h1), u16::from(h2)) else {
            return Err(false);
        };
        k += 3;
        if b0 < 0x80 {
            if let Some(slot) = buf.get_mut(out_len) {
                *slot = b0;
            }
            out_len += 1;
            continue;
        }
        // Only 2-byte UTF-8 sequences `0xC2..=0xC3` decode to Latin-1 (`0x80..=0xFF`);
        // anything else either is invalid or needs UTF-16 (`Err(true)` -> general path).
        if !(0xC2..=0xC3).contains(&b0) {
            return Err(true);
        }
        if bytes.get(k) != Some(&b'%') {
            return Err(false);
        }
        let (Some(&a1), Some(&a2)) = (bytes.get(k + 1), bytes.get(k + 2)) else {
            return Err(false);
        };
        let Some(b1) = hex_byte(u16::from(a1), u16::from(a2)) else {
            return Err(false);
        };
        if b1 & 0xC0 != 0x80 {
            return Err(false);
        }
        k += 3;
        let cp = ((b0 & 0x1F) << 6) | (b1 & 0x3F);
        if let Some(slot) = buf.get_mut(out_len) {
            *slot = cp;
        }
        out_len += 1;
    }
    Ok(Some(out_len))
}

/// Decodes `%XX` UTF-8 escapes in `s` (`decodeURIComponent`). Returns `Ok(Err(()))` on malformed URI.
pub(super) fn decode_uri_component_str<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
) -> JsResult<Result<Local<'s, JsString>, ()>> {
    let flat = cx.flatten(s)?;
    if let JsStr::Latin1(bytes) = cx.json_units(flat)
        && bytes.len() <= 256
    {
        let mut stack = [0u8; 256];
        match decode_uri_latin1_stack(bytes, false, &mut stack) {
            Ok(None) => return Ok(Ok(s)),
            Ok(Some(n)) => {
                return Ok(Ok(cx.new_string_latin1(stack.get(..n).unwrap_or_default())?));
            }
            Err(false) => return Ok(Err(())),
            Err(true) => {}
        }
    }
    let decoded = decode_uri_units(cx.json_units(flat));
    match decoded {
        Ok(None) => Ok(Ok(s)),
        Ok(Some(DecodedUnits::Latin1(buf))) => Ok(Ok(cx.new_string_latin1(&buf)?)),
        Ok(Some(DecodedUnits::Utf16(buf))) => Ok(Ok(cx.new_string_utf16(&buf)?)),
        Err(()) => Ok(Err(())),
    }
}

// ---- unescapeBuffer (lib/querystring.js:173-214) -------------------------------------------------

/// Decodes `%XX` bytes (and optionally `+` -> ` `) from `units` into `out`.
/// Returns `true` if any valid `%XX` sequence was decoded (`hasHex`).
fn unescape_buffer_units(units: JsStr<'_>, decode_spaces: bool, out: &mut Vec<u8>) -> bool {
    let len = units.len();
    out.reserve(len);
    let max_len = len.saturating_sub(2);
    let unit_at = |idx: usize| -> u16 {
        match units {
            JsStr::Latin1(bytes) => bytes.get(idx).map_or(0, |&b| u16::from(b)),
            JsStr::Utf16(slice) => slice.get(idx).copied().unwrap_or(0),
        }
    };
    let mut index = 0;
    let mut has_hex = false;
    while index < len {
        let mut cur = unit_at(index);
        if cur == u16::from(b'+') && decode_spaces {
            out.push(b' ');
            index += 1;
            continue;
        }
        if cur == u16::from(b'%') && index < max_len {
            index += 1;
            cur = unit_at(index);
            let Some(hi) = unhex(cur) else {
                out.push(b'%');
                continue;
            };
            index += 1;
            let next = unit_at(index);
            let Some(lo) = unhex(next) else {
                out.push(b'%');
                index -= 1;
                out.push(cur as u8);
                index += 1;
                continue;
            };
            has_hex = true;
            cur = u16::from((hi << 4) | lo);
        }
        out.push(cur as u8);
        index += 1;
    }
    has_hex
}

fn unescape_buffer<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = QsLib::of(cx, &args);
    unescape_buffer_core(cx, lib, args.get(0), args.get(1))
}

#[inline(never)]
fn unescape_buffer_core<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    s: Local<'s>,
    decode_spaces_val: Local<'s>,
) -> JsResult<Local<'s>> {
    let decode_spaces = cx.to_boolean(decode_spaces_val);
    let k = lib.keep(cx)?;
    let buf_mod = get(cx, k, "node:buffer")?;
    let buffer_ctor = calls::read(cx, buf_mod, "Buffer")?;
    // Node reads `Buffer.allocUnsafe` before evaluating its argument `s.length`.
    let alloc_unsafe = calls::read(cx, buffer_ctor, "allocUnsafe")?;
    let len_val = if let Some(js_str) = s.as_string() {
        Local::number(cx.string_len(js_str) as f64)
    } else {
        calls::read(cx, s, "length")?
    };
    let out = calls::call(cx, alloc_unsafe, buffer_ctor, &[len_val])?;

    if let Some(js_str) = s.as_string()
        && let Some(span) = ViewBytes::of_uint8(cx, out)?
        && span.room() >= cx.string_len(js_str)
    {
        let flat = cx.flatten(js_str)?;
        let mut bytes: Vec<u8> = Vec::new();
        let has_hex = unescape_buffer_units(cx.json_units(flat), decode_spaces, &mut bytes);
        let out_len = bytes.len();
        span.part(0, out_len as u64).write(cx, &bytes)?;
        if has_hex {
            let slice = calls::read(cx, out, "slice")?;
            return calls::call(
                cx,
                slice,
                out,
                &[Local::int32(0), Local::number(out_len as f64)],
            );
        }
        return Ok(out);
    }

    unescape_buffer_slow(cx, s, decode_spaces, out)
}

#[cold]
#[inline(never)]
fn write_out_idx<'s>(cx: &mut Cx<'s>, out: Local<'s>, idx: u64, val: Local<'s>) -> JsResult<()> {
    if let Some(o) = out.as_object() {
        cx.set_index(o, idx, val, true)?;
        Ok(())
    } else {
        let pk = cx.to_property_key(Local::number(idx as f64))?;
        cx.put(out, pk, val)
    }
}

#[cold]
#[inline(never)]
fn read_unit_at<'s>(cx: &mut Cx<'s>, s: Local<'s>, idx: usize) -> JsResult<Option<u16>> {
    let js_str = match s.as_string() {
        Some(st) => st,
        None => cx.to_string(s)?,
    };
    let flat = cx.flatten(js_str)?;
    Ok(cx.code_unit_at(flat, idx))
}

#[cold]
#[inline(never)]
fn unescape_buffer_slow<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s>,
    decode_spaces: bool,
    out: Local<'s>,
) -> JsResult<Local<'s>> {
    let len2 = calls::read(cx, s, "length")?;
    let max_len = check::compared(cx, len2)? - 2.0;
    let mut index: usize = 0;
    let mut out_index: u64 = 0;
    let mut has_hex = false;
    loop {
        if index & 4095 == 4095 {
            cx.poll_interrupt()?;
        }
        let cur_len = calls::read(cx, s, "length")?;
        let cur_len_num = check::compared(cx, cur_len)?;
        if cur_len_num.is_nan() || (index as f64) >= cur_len_num {
            break;
        }
        let unit_opt = read_unit_at(cx, s, index)?;
        let mut current = unit_opt.map_or(f64::NAN, f64::from);
        if unit_opt == Some(u16::from(b'+')) && decode_spaces {
            write_out_idx(cx, out, out_index, Local::int32(32))?;
            out_index += 1;
            index += 1;
            continue;
        }
        if unit_opt == Some(u16::from(b'%')) && (index as f64) < max_len {
            index += 1;
            let hi_opt = read_unit_at(cx, s, index)?;
            current = hi_opt.map_or(f64::NAN, f64::from);
            let Some(hi) = hi_opt.and_then(unhex) else {
                write_out_idx(cx, out, out_index, Local::int32(37))?;
                out_index += 1;
                continue;
            };
            index += 1;
            let lo_opt = read_unit_at(cx, s, index)?;
            let Some(lo) = lo_opt.and_then(unhex) else {
                write_out_idx(cx, out, out_index, Local::int32(37))?;
                out_index += 1;
                index -= 1;
                write_out_idx(cx, out, out_index, Local::number(current))?;
                out_index += 1;
                index += 1;
                continue;
            };
            has_hex = true;
            current = f64::from((hi << 4) | lo);
        }
        write_out_idx(cx, out, out_index, Local::number(current))?;
        out_index += 1;
        index += 1;
    }
    if has_hex {
        let slice = calls::read(cx, out, "slice")?;
        return calls::call(
            cx,
            slice,
            out,
            &[Local::int32(0), Local::number(out_index as f64)],
        );
    }
    Ok(out)
}

// ---- qsUnescape (lib/querystring.js:221-227) -----------------------------------------------------

fn qs_unescape<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let s = args.get(0);
    if let Some(js_str) = s.as_string()
        && let Ok(text) = decode_uri_component_str(cx, js_str)?
    {
        return Ok(text.into());
    }
    let lib = QsLib::of(cx, &args);
    qs_unescape_core(cx, lib, s, args.get(1))
}

fn qs_unescape_core<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    s: Local<'s>,
    decode_spaces: Local<'s>,
) -> JsResult<Local<'s>> {
    let decoded = match s.as_string() {
        Some(js_str) => decode_uri_component_str(cx, js_str)?,
        None => match cx.to_string(s) {
            Ok(js_str) => decode_uri_component_str(cx, js_str)?,
            Err(t) => {
                // Re-throw termination; catch any normal JS throw (e.g., Symbol -> TypeError)
                // and fall back to QueryString.unescapeBuffer(s, decodeSpaces).toString().
                cx.catch_exception(t)?;
                Err(())
            }
        },
    };
    if let Ok(text) = decoded {
        return Ok(text.into());
    }
    qs_unescape_fallback(cx, lib, s, decode_spaces)
}

#[cold]
#[inline(never)]
fn qs_unescape_fallback<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    s: Local<'s>,
    decode_spaces: Local<'s>,
) -> JsResult<Local<'s>> {
    let (ub, is_first) = lib.read_member(cx, KEY_UNESCAPE_BUF, FIRST_UNESCAPE_BUF)?;
    let buf = if is_first {
        unescape_buffer_core(cx, lib, s, decode_spaces)?
    } else {
        let exports = lib.exports(cx)?;
        calls::call(cx, ub, exports.into(), &[s, decode_spaces])?
    };
    let to_str = calls::read(cx, buf, "toString")?;
    calls::call(cx, to_str, buf, &[])
}

// ---- qsEscape (lib/querystring.js:249-259) -------------------------------------------------------

fn qs_escape<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let v = args.get(0);
    let s = if v.is_string() {
        v
    } else if v.is_object() && !v.is_callable() {
        // `typeof str === 'object'` (note: `null` is object too; `String(null)` == `"null"`).
        cx.to_string(v)?.into()
    } else if v.is_null() {
        cx.new_string("null")?.into()
    } else {
        // `str += ''`: ToPrimitive(Default) then ToString (throws TypeError for Symbol).
        let prim = cx.to_primitive(v, ToPrimitiveHint::Default)?;
        cx.to_string(prim)?.into()
    };
    encode_str_value(cx, s, &NO_ESCAPE_QS)
}

// ---- stringify (lib/querystring.js:265-364) ------------------------------------------------------

fn stringify<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = QsLib::of(cx, &args);
    let sep = if cx.to_boolean(args.get(1)) {
        args.get(1)
    } else {
        lib.slot(cx, AMP)
    };
    let eq = if cx.to_boolean(args.get(2)) {
        args.get(2)
    } else {
        lib.slot(cx, EQ)
    };
    stringify_core(cx, lib, args.get(0), sep, eq, args.get(3))
}

fn stringify_core<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    obj: Local<'s>,
    sep: Local<'s>,
    eq: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let (mut encode, mut is_default) = lib.read_member(cx, KEY_ESCAPE, FIRST_ESCAPE)?;
    if cx.to_boolean(options) {
        let key_enc = lib.key(cx, KEY_ENCODE_URI)?;
        let opt_enc = cx.get_v(options, key_enc)?;
        if opt_enc.is_callable() {
            encode = cx.get_v(options, key_enc)?;
            is_default = encode.is_same_bits(&lib.slot(cx, FIRST_ESCAPE));
        }
    }
    let Some(obj_obj) = obj.as_object().filter(|_| !obj.is_callable()) else {
        return Ok(lib.slot(cx, EMPTY));
    };

    if is_default
        && let (Some(sep_s), Some(eq_s)) = (sep.as_string(), eq.as_string())
        && let Some(res) = stringify_fast(cx, lib, obj_obj, sep_s, eq_s)?
    {
        return Ok(res);
    }

    stringify_slow(cx, lib, obj_obj, sep, eq, encode, is_default)
}

/// Fast path for `stringify` when `encode` is default `qsEscape`, `sep` and `eq` are ASCII
/// strings, and `obj` is a fast-shape plain object with <= 16 own enumerable string keys.
#[inline(never)]
fn stringify_fast<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    obj: Local<'s, JsObject>,
    sep: Local<'s, JsString>,
    eq: Local<'s, JsString>,
) -> JsResult<Option<Local<'s>>> {
    let key_dummy = lib.key(cx, KEY_ESCAPE)?;
    let mut fields = [(key_dummy, Local::undefined()); 16];
    let Some(n) = cx.own_enumerable_fields(obj, &mut fields) else {
        return Ok(None);
    };
    if n == 0 {
        return Ok(Some(lib.slot(cx, EMPTY)));
    }
    // Keep output pure ASCII/Latin-1 with short sep/eq (<= 8 bytes) in the fast path.
    let flat_sep = cx.flatten(sep)?;
    let flat_eq = cx.flatten(eq)?;
    let mut sep_stack = [0u8; 8];
    let mut eq_stack = [0u8; 8];
    let (sep_len, eq_len) = {
        let (JsStr::Latin1(sb), JsStr::Latin1(eb)) =
            (cx.json_units(flat_sep), cx.json_units(flat_eq))
        else {
            return Ok(None);
        };
        if sb.len() > sep_stack.len()
            || eb.len() > eq_stack.len()
            || !sb.is_ascii()
            || !eb.is_ascii()
        {
            return Ok(None);
        }
        if let Some(dst) = sep_stack.get_mut(..sb.len()) {
            dst.copy_from_slice(sb);
        }
        if let Some(dst) = eq_stack.get_mut(..eb.len()) {
            dst.copy_from_slice(eb);
        }
        (sb.len(), eb.len())
    };
    let sep_bytes = sep_stack.get(..sep_len).unwrap_or_default();
    let eq_bytes = eq_stack.get(..eq_len).unwrap_or_default();

    let mut out: Vec<u8> = Vec::with_capacity(n * 16);
    let mut key_buf: Vec<u8> = Vec::new();

    for &(k, v) in fields.get(..n).unwrap_or_default() {
        // Encode key into `key_buf` + `eq_bytes`.
        key_buf.clear();
        let Some(ks) = k.value().as_string() else {
            return Ok(None);
        };
        if out.len().saturating_add(cx.string_len(ks)) > MAX_FAST_OUT {
            return Ok(None);
        }
        let flat_k = cx.flatten(ks)?;
        if let Err(e) = append_encoded_units(cx.json_units(flat_k), &NO_ESCAPE_QS, &mut key_buf) {
            return Err(throw_encode_err(cx, e));
        }
        key_buf.extend_from_slice(eq_bytes);
        if out.len().saturating_add(key_buf.len()) > MAX_FAST_OUT {
            return Ok(None);
        }

        if cx.is_array(v) {
            let Some(arr) = v.as_object() else {
                return Ok(None);
            };
            let Some(vlen) = cx.dense_length(arr) else {
                return Ok(None);
            };
            if vlen == 0 {
                continue;
            }
            for j in 0..vlen {
                if j & 4095 == 4095 {
                    cx.poll_interrupt()?;
                }
                if cx.dense_element(arr, j).is_none() {
                    return Ok(None);
                }
            }
            for j in 0..vlen {
                if j & 4095 == 4095 {
                    cx.poll_interrupt()?;
                }
                let elem = cx.dense_element(arr, j).unwrap_or(Local::undefined());
                let elem_min = elem.as_string().map_or(0, |s| cx.string_len(s));
                if out
                    .len()
                    .saturating_add(sep_bytes.len())
                    .saturating_add(key_buf.len())
                    .saturating_add(elem_min)
                    > MAX_FAST_OUT
                {
                    return Ok(None);
                }
                if !out.is_empty() {
                    out.extend_from_slice(sep_bytes);
                }
                out.extend_from_slice(&key_buf);
                append_encoded_primitive(cx, elem, &mut out)?;
                if out.len() > MAX_FAST_OUT {
                    return Ok(None);
                }
            }
        } else if v.is_object() && cx.is_proxy(v) {
            return Ok(None);
        } else {
            let v_min = v.as_string().map_or(0, |s| cx.string_len(s));
            if out
                .len()
                .saturating_add(sep_bytes.len())
                .saturating_add(key_buf.len())
                .saturating_add(v_min)
                > MAX_FAST_OUT
            {
                return Ok(None);
            }
            if !out.is_empty() {
                out.extend_from_slice(sep_bytes);
            }
            out.extend_from_slice(&key_buf);
            append_encoded_primitive(cx, v, &mut out)?;
            if out.len() > MAX_FAST_OUT {
                return Ok(None);
            }
        }
    }

    Ok(Some(cx.new_string_latin1(&out)?.into()))
}

/// Appends `encodeStringified(v, qsEscape)` (always ASCII) into `out`.
#[inline(never)]
fn append_encoded_primitive<'s>(cx: &mut Cx<'s>, v: Local<'s>, out: &mut Vec<u8>) -> JsResult<()> {
    if let Some(s) = v.as_string() {
        if cx.string_len(s) == 0 {
            return Ok(());
        }
        let flat = cx.flatten(s)?;
        if let Err(e) = append_encoded_units(cx.json_units(flat), &NO_ESCAPE_QS, out) {
            return Err(throw_encode_err(cx, e));
        }
        return Ok(());
    }
    if let Some(i) = v.as_int32() {
        push_i32(i, out);
        return Ok(());
    }
    if let Some(n) = v.as_number() {
        if !n.is_finite() {
            return Ok(());
        }
        let s = cx.to_string(v)?;
        let flat = cx.flatten(s)?;
        if n.abs() < 1e21 {
            if let JsStr::Latin1(bytes) = cx.json_units(flat) {
                out.extend_from_slice(bytes);
            }
        } else if let Err(e) = append_encoded_units(cx.json_units(flat), &NO_ESCAPE_QS, out) {
            return Err(throw_encode_err(cx, e));
        }
        return Ok(());
    }
    if let Some(b) = v.as_bool() {
        out.extend_from_slice(if b { b"true" } else { b"false" });
        return Ok(());
    }
    if cx.is_bigint(v) {
        let s = cx.bigint_to_string(v, 10)?;
        let flat = cx.flatten(s)?;
        if let JsStr::Latin1(bytes) = cx.json_units(flat) {
            out.extend_from_slice(bytes);
        }
    }
    Ok(())
}

#[inline]
fn push_i32(n: i32, out: &mut Vec<u8>) {
    let mut buf = [0u8; 12];
    let mut pos = buf.len();
    let neg = n < 0;
    let mut u = n.unsigned_abs();
    loop {
        pos -= 1;
        if let Some(slot) = buf.get_mut(pos) {
            *slot = b'0' + (u % 10) as u8;
        }
        u /= 10;
        if u == 0 {
            break;
        }
    }
    if neg {
        pos -= 1;
        if let Some(slot) = buf.get_mut(pos) {
            *slot = b'-';
        }
    }
    out.extend_from_slice(buf.get(pos..).unwrap_or_default());
}

/// Collects own enumerable string keys of `obj` (`Object.keys(obj)`).
#[inline(never)]
pub(super) fn enumerable_own_keys<'s>(
    cx: &mut Cx<'s>,
    obj: Local<'s, JsObject>,
) -> JsResult<Local<'s, ep9_vm::JsArray>> {
    if let Some(keys) = cx.own_enumerable(obj, OwnKind::Keys)? {
        return Ok(keys);
    }
    let all = cx.own_property_keys(obj)?;
    let out = cx.new_array();
    let len = cx.array_length(all).unwrap_or(0);
    let mut write = 0u64;
    for i in 0..len {
        if i & 4095 == 4095 {
            cx.poll_interrupt()?;
        }
        let k = cx.get_index(all, i)?;
        if !k.is_string() {
            continue;
        }
        let pk = cx.to_property_key(k)?;
        if cx
            .get_own_property(obj, pk)?
            .is_some_and(|d| d.enumerable == Some(true))
        {
            cx.create_data_property_index_or_throw(out, write, k)?;
            write += 1;
        }
    }
    Ok(out)
}

#[cold]
#[inline(never)]
fn stringify_slow<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    obj: Local<'s, JsObject>,
    sep: Local<'s>,
    eq: Local<'s>,
    encode: Local<'s>,
    is_default: bool,
) -> JsResult<Local<'s>> {
    let keys = enumerable_own_keys(cx, obj)?;
    let len = cx.array_length(keys).unwrap_or(0);
    let mut fields = cx.new_string("")?;
    for i in 0..len {
        if i & 1023 == 1023 {
            cx.poll_interrupt()?;
        }
        let k = cx.get_index(keys, i)?;
        let pk = cx.to_property_key(k)?;
        let v = cx.get(obj, pk)?;
        let ks_raw = convert_value(cx, lib, k, encode, is_default)?;
        let ks = js_add(cx, ks_raw, eq)?;

        if cx.is_array_or_throw(v)? {
            let v_obj = cx.to_object(v)?;
            let vlen_val = calls::read(cx, v_obj.into(), "length")?;
            if vlen_val.as_number() == Some(0.0) {
                continue;
            }
            if cx.string_len(fields) > 0 {
                fields = append_js_val(cx, fields, sep)?;
            }
            let fixed_vlen = vlen_val.as_number();
            let mut j = 0u64;
            loop {
                let vlen = match fixed_vlen {
                    Some(n) => n,
                    None => check::compared(cx, vlen_val)?,
                };
                if vlen.is_nan() || (j as f64) >= vlen {
                    break;
                }
                if j & 1023 == 1023 {
                    cx.poll_interrupt()?;
                }
                if j > 0 {
                    fields = append_js_val(cx, fields, sep)?;
                }
                fields = append_js_val(cx, fields, ks)?;
                let item = cx.get_index(v_obj, j)?;
                let enc_item = convert_value(cx, lib, item, encode, is_default)?;
                fields = append_js_val(cx, fields, enc_item)?;
                j += 1;
            }
        } else {
            if cx.string_len(fields) > 0 {
                fields = append_js_val(cx, fields, sep)?;
            }
            fields = append_js_val(cx, fields, ks)?;
            let enc_v = convert_value(cx, lib, v, encode, is_default)?;
            fields = append_js_val(cx, fields, enc_v)?;
        }
    }
    Ok(fields.into())
}

/// `encodeStringified` (when `is_default`) or `encodeStringifiedCustom`.
fn convert_value<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    v: Local<'s>,
    encode: Local<'s>,
    is_default: bool,
) -> JsResult<Local<'s>> {
    if is_default {
        if let Some(s) = v.as_string() {
            if cx.string_len(s) == 0 {
                return Ok(lib.slot(cx, EMPTY));
            }
            return encode_str_value(cx, v, &NO_ESCAPE_QS);
        }
        if let Some(n) = v.as_number() {
            if !n.is_finite() {
                return Ok(lib.slot(cx, EMPTY));
            }
            let s = cx.to_string(v)?;
            if n.abs() < 1e21 {
                return Ok(s.into());
            }
            return encode_str_value(cx, s.into(), &NO_ESCAPE_QS);
        }
        if cx.is_bigint(v) {
            return Ok(cx.bigint_to_string(v, 10)?.into());
        }
        if let Some(b) = v.as_bool() {
            return Ok(cx.new_string(if b { "true" } else { "false" })?.into());
        }
        return Ok(lib.slot(cx, EMPTY));
    }
    // `encodeStringifiedCustom`: `encode(stringifyPrimitive(v))`
    let prim = stringify_primitive(cx, lib, v)?;
    cx.call(encode, Local::undefined(), &[prim])
}

fn stringify_primitive<'s>(cx: &mut Cx<'s>, lib: QsLib<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    if v.is_string() {
        return Ok(v);
    }
    if let Some(n) = v.as_number()
        && n.is_finite()
    {
        return Ok(cx.to_string(v)?.into());
    }
    if cx.is_bigint(v) {
        return Ok(cx.bigint_to_string(v, 10)?.into());
    }
    if let Some(b) = v.as_bool() {
        return Ok(cx.new_string(if b { "true" } else { "false" })?.into());
    }
    Ok(lib.slot(cx, EMPTY))
}

/// JS `a + b` when `a` is already a string (`fields += rhs`).
fn append_js_val<'s>(
    cx: &mut Cx<'s>,
    lhs: Local<'s, JsString>,
    rhs: Local<'s>,
) -> JsResult<Local<'s, JsString>> {
    let rhs_s = match rhs.as_string() {
        Some(s) => s,
        None => {
            let p = cx.to_primitive(rhs, ToPrimitiveHint::Default)?;
            cx.to_string(p)?
        }
    };
    if cx.string_len(rhs_s) == 0 {
        return Ok(lhs);
    }
    if cx.string_len(lhs) == 0 {
        return Ok(rhs_s);
    }
    cx.string_concat(lhs, rhs_s)
}

/// Signed decimal integer addition for arbitrary-precision BigInt fallback (`a + b`).
#[cold]
#[inline(never)]
fn add_signed_decimal(a: &str, b: &str) -> String {
    let (aneg, ad) = match a.strip_prefix('-') {
        Some(rest) => (true, rest.as_bytes()),
        None => (false, a.as_bytes()),
    };
    let (bneg, bd) = match b.strip_prefix('-') {
        Some(rest) => (true, rest.as_bytes()),
        None => (false, b.as_bytes()),
    };
    let cmp_mag = |x: &[u8], y: &[u8]| x.len().cmp(&y.len()).then_with(|| x.cmp(y));
    let mut digits: Vec<u8> = Vec::with_capacity(ad.len().max(bd.len()) + 2);
    let neg: bool;
    if aneg == bneg {
        neg = aneg;
        let (mut i, mut j, mut carry) = (ad.len(), bd.len(), 0u8);
        while i > 0 || j > 0 || carry > 0 {
            let da = if i > 0 {
                i -= 1;
                ad.get(i).copied().unwrap_or(b'0') - b'0'
            } else {
                0
            };
            let db = if j > 0 {
                j -= 1;
                bd.get(j).copied().unwrap_or(b'0') - b'0'
            } else {
                0
            };
            let s = da + db + carry;
            digits.push(b'0' + (s % 10));
            carry = s / 10;
        }
    } else {
        let (hi, lo, sign) = match cmp_mag(ad, bd) {
            core::cmp::Ordering::Equal => return String::from("0"),
            core::cmp::Ordering::Greater => (ad, bd, aneg),
            core::cmp::Ordering::Less => (bd, ad, bneg),
        };
        neg = sign;
        let (mut i, mut j, mut borrow) = (hi.len(), lo.len(), 0i8);
        while i > 0 {
            i -= 1;
            let da = (hi.get(i).copied().unwrap_or(b'0') - b'0') as i8 - borrow;
            let db = if j > 0 {
                j -= 1;
                (lo.get(j).copied().unwrap_or(b'0') - b'0') as i8
            } else {
                0
            };
            let diff = if da < db {
                borrow = 1;
                da + 10 - db
            } else {
                borrow = 0;
                da - db
            };
            digits.push(b'0' + diff as u8);
        }
        while digits.len() > 1 && digits.last() == Some(&b'0') {
            digits.pop();
        }
    }
    if neg {
        digits.push(b'-');
    }
    digits.reverse();
    String::from_utf8(digits).unwrap_or_else(|_| String::from("0"))
}

/// JS `a + b` for arbitrary values (`ks += eq`).
#[inline(never)]
fn js_add<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<Local<'s>> {
    if let (Some(sa), Some(sb)) = (a.as_string(), b.as_string()) {
        return Ok(cx.string_concat(sa, sb)?.into());
    }
    let pa = cx.to_primitive(a, ToPrimitiveHint::Default)?;
    let pb = cx.to_primitive(b, ToPrimitiveHint::Default)?;
    if pa.is_string() || pb.is_string() {
        let sa = cx.to_string(pa)?;
        let sb = cx.to_string(pb)?;
        return Ok(cx.string_concat(sa, sb)?.into());
    }
    let la_bi = cx.is_bigint(pa);
    let lb_bi = cx.is_bigint(pb);
    if la_bi && lb_bi {
        if let (Some(x), Some(y)) = (cx.bigint_to_i128(pa), cx.bigint_to_i128(pb))
            && let Some(sum) = x.checked_add(y)
        {
            return cx.bigint_from_i128(sum);
        }
        let sa = cx.bigint_to_string(pa, 10)?;
        let sb = cx.bigint_to_string(pb, 10)?;
        let ra = cx.to_rust_string(sa)?;
        let rb = cx.to_rust_string(sb)?;
        let sum_str = calls::text(cx, &add_signed_decimal(&ra, &rb))?;
        return cx.to_bigint(sum_str);
    }
    if la_bi || lb_bi {
        return Err(calls::type_error(
            cx,
            "Cannot mix BigInt and other types, use explicit conversions",
        ));
    }
    let na = cx.to_number(pa)?;
    let nb = cx.to_number(pb)?;
    Ok(Local::number(na + nb))
}

// ---- parse (lib/querystring.js:410-569) ----------------------------------------------------------

fn parse<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = QsLib::of(cx, &args);
    let qs = args.get(0);
    let obj = cx.new_object_with_proto(Local::null());
    let Some(qs_str) = qs.as_string() else {
        return Ok(obj.into());
    };
    if cx.string_len(qs_str) == 0 {
        return Ok(obj.into());
    }

    let sep_arg = args.get(1);
    let eq_arg = args.get(2);
    let options = args.get(3);

    // Fast path: default sep ('&'), default eq ('='), no options.
    if !cx.to_boolean(sep_arg) && !cx.to_boolean(eq_arg) && !cx.to_boolean(options) {
        let mut ran_js = false;
        return parse_into_default(cx, lib, obj, qs_str, &mut ran_js);
    }

    let sep_codes: Vec<u16> = if !cx.to_boolean(sep_arg) {
        vec_of_one(u16::from(b'&'))
    } else {
        string_to_units(cx, sep_arg)?
    };
    let eq_codes: Vec<u16> = if !cx.to_boolean(eq_arg) {
        vec_of_one(u16::from(b'='))
    } else {
        string_to_units(cx, eq_arg)?
    };

    let mut pairs = PairLimit::Num(1000.0);
    if cx.to_boolean(options) {
        let key_mk = lib.key(cx, KEY_MAX_KEYS)?;
        let mk = calls::read_key(cx, options, key_mk)?;
        if mk.is_number() {
            let mk2 = calls::read_key(cx, options, key_mk)?;
            if check::compared(cx, mk2)? > 0.0 {
                let mk3 = calls::read_key(cx, options, key_mk)?;
                pairs = match mk3.as_number() {
                    Some(n) => PairLimit::Num(n),
                    None => PairLimit::Raw(mk3),
                };
            } else {
                pairs = PairLimit::Num(-1.0);
            }
        }
    }

    let (mut decode, mut is_default) = lib.read_member(cx, KEY_UNESCAPE, FIRST_UNESCAPE)?;
    if cx.to_boolean(options) {
        let key_dec = lib.key(cx, KEY_DECODE_URI)?;
        let opt_dec = calls::read_key(cx, options, key_dec)?;
        if opt_dec.is_callable() {
            decode = calls::read_key(cx, options, key_dec)?;
            is_default = decode.is_same_bits(&lib.slot(cx, FIRST_UNESCAPE));
        }
    }

    if is_default
        && sep_codes.as_slice() == [u16::from(b'&')]
        && eq_codes.as_slice() == [u16::from(b'=')]
    {
        let mut ran_js = false;
        parse_default_amp_eq(cx, lib, obj, qs_str, pairs, &mut ran_js)?;
        return Ok(obj.into());
    }

    parse_general(
        cx,
        lib,
        obj,
        qs_str,
        &sep_codes,
        &eq_codes,
        pairs,
        decode,
        !is_default,
    )?;
    Ok(obj.into())
}

/// Deferred `--pairs === 0` counter: keeps non-number `options.maxKeys` uncoerced until a
/// separator actually triggers `--pairs` (matching `lib/querystring.js:427,469,482`).
enum PairLimit<'s> {
    Num(f64),
    Raw(Local<'s>),
}

impl<'s> PairLimit<'s> {
    #[inline]
    fn step(&mut self, cx: &mut Cx<'s>) -> JsResult<bool> {
        match *self {
            PairLimit::Num(ref mut n) => {
                *n -= 1.0;
                Ok(*n == 0.0)
            }
            PairLimit::Raw(v) => self.step_raw(cx, v),
        }
    }

    #[cold]
    #[inline(never)]
    fn step_raw(&mut self, cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
        let num = cx.to_numeric(v)?;
        if cx.is_bigint(num) {
            // BigInt `--pairs` yields a BigInt, which is never strictly `=== 0` (Number).
            *self = PairLimit::Num(-1.0);
            return Ok(false);
        }
        let n = num.as_number().unwrap_or(f64::NAN) - 1.0;
        *self = PairLimit::Num(n);
        Ok(n == 0.0)
    }
}

#[inline]
fn vec_of_one(u: u16) -> Vec<u16> {
    let v: Vec<u16> = vec![u];
    v
}

/// `String(v)` to UTF-16 code units (handles primitive `Symbol` via `SymbolDescriptiveString`).
#[inline(never)]
fn string_to_units<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<u16>> {
    let s = match v.as_symbol() {
        Some(sym) => cx.descriptive_string(sym)?,
        None => cx.to_string(v)?,
    };
    let len = cx.string_len(s);
    let flat = cx.flatten(s)?;
    let mut out: Vec<u16> = Vec::with_capacity(len);
    cx.push_code_units(flat, 0, len, &mut out);
    Ok(out)
}

/// Entry for `url_legacy.rs`: `querystring.parse(s)` with default args.
fn parse_str_default<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    qs_str: Local<'s, JsString>,
    ran_js: &mut bool,
) -> JsResult<Local<'s>> {
    let obj = cx.new_object_with_proto(Local::null());
    if cx.string_len(qs_str) == 0 {
        return Ok(obj.into());
    }
    parse_into_default(cx, lib, obj, qs_str, ran_js)
}

fn parse_into_default<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    obj: Local<'s, JsObject>,
    qs_str: Local<'s, JsString>,
    ran_js: &mut bool,
) -> JsResult<Local<'s>> {
    let (decode, is_default) = lib.read_member(cx, KEY_UNESCAPE, FIRST_UNESCAPE)?;
    if is_default {
        parse_default_amp_eq(cx, lib, obj, qs_str, PairLimit::Num(1000.0), ran_js)?;
    } else {
        *ran_js = true;
        parse_general(
            cx,
            lib,
            obj,
            qs_str,
            &[u16::from(b'&')],
            &[u16::from(b'=')],
            PairLimit::Num(1000.0),
            decode,
            true,
        )?;
    }
    Ok(obj.into())
}

/// A scanned piece (key or value) from a single pair, holding no borrow of the flat string.
enum Piece {
    /// Direct slice `from..to` of `flat`, containing neither `+` nor valid `%XX`.
    Span(usize, usize),
    /// Materialized text (contained `+`, or multi-segment, or valid `%XX` to decode).
    Latin1(Vec<u8>),
    Utf16(Vec<u16>),
}

impl Piece {
    fn is_empty(&self) -> bool {
        match self {
            Piece::Span(a, b) => a == b,
            Piece::Latin1(v) => v.is_empty(),
            Piece::Utf16(v) => v.is_empty(),
        }
    }
}

/// Scanned result of one `&`-delimited pair in the default `&`/`=` fast scanner.
struct FastPair {
    next_pos: usize,
    at_sep: bool,
    empty_skip: bool,
    k_start: usize,
    k_end: usize,
    k_plus: bool,
    k_pct: bool,
    v_start: usize,
    v_end: usize,
    v_plus: bool,
    v_pct: bool,
}

/// Scans one `&`/`=` pair starting at `pos` in a Latin-1 byte slice (no GC points).
#[inline(never)]
fn scan_amp_eq_latin1(slice: &[u8], pos: usize) -> Option<FastPair> {
    let len = slice.len();
    if pos >= len {
        return None;
    }
    let mut i = pos;
    let mut eq_at: Option<usize> = None;
    let mut k_plus = false;
    let mut k_pct = false;
    let mut v_plus = false;
    let mut v_pct = false;
    let mut enc_check: u8 = 0;

    while let Some(&b) = slice.get(i) {
        if b == b'&' {
            if eq_at.is_none() && i == pos {
                return Some(FastPair {
                    next_pos: i + 1,
                    at_sep: true,
                    empty_skip: true,
                    k_start: 0,
                    k_end: 0,
                    k_plus: false,
                    k_pct: false,
                    v_start: 0,
                    v_end: 0,
                    v_plus: false,
                    v_pct: false,
                });
            }
            let (k_start, k_end, v_start, v_end) = match eq_at {
                Some(eq) => (pos, eq, eq + 1, i),
                None => (pos, i, i, i),
            };
            return Some(FastPair {
                next_pos: i + 1,
                at_sep: true,
                empty_skip: false,
                k_start,
                k_end,
                k_plus,
                k_pct,
                v_start,
                v_end,
                v_plus,
                v_pct,
            });
        }
        if eq_at.is_none() {
            if b == b'=' {
                eq_at = Some(i);
                enc_check = 0;
                i += 1;
                continue;
            }
            if !k_pct {
                if b == b'%' {
                    enc_check = 1;
                    i += 1;
                    continue;
                } else if enc_check > 0 {
                    if unhex(u16::from(b)).is_some() {
                        enc_check = enc_check.saturating_add(1);
                        if enc_check == 3 {
                            k_pct = true;
                        }
                        i += 1;
                        continue;
                    }
                    enc_check = 0;
                }
            }
            if b == b'+' {
                k_plus = true;
                i += 1;
                continue;
            }
            // Exact match with Node `lib/querystring.js:526-540`: once `k_pct` is already true,
            // subsequent `%XX` sequences in the key fall through to the `!v_pct` check!
            if !v_pct {
                if b == b'%' {
                    enc_check = 1;
                } else if enc_check > 0 {
                    if unhex(u16::from(b)).is_some() {
                        enc_check = enc_check.saturating_add(1);
                        if enc_check == 3 {
                            v_pct = true;
                        }
                    } else {
                        enc_check = 0;
                    }
                }
            }
        } else if b == b'+' {
            v_plus = true;
        } else if !v_pct {
            if b == b'%' {
                enc_check = 1;
            } else if enc_check > 0 {
                if unhex(u16::from(b)).is_some() {
                    enc_check = enc_check.saturating_add(1);
                    if enc_check == 3 {
                        v_pct = true;
                    }
                } else {
                    enc_check = 0;
                }
            }
        }
        i += 1;
    }

    // End of string.
    let (k_start, k_end, v_start, v_end) = match eq_at {
        Some(eq) => (pos, eq, eq + 1, len),
        None => (pos, len, len, len),
    };
    Some(FastPair {
        next_pos: len,
        at_sep: false,
        empty_skip: false,
        k_start,
        k_end,
        k_plus,
        k_pct,
        v_start,
        v_end,
        v_plus,
        v_pct,
    })
}

/// Fast path for `qs.parse` with default `&`, `=`, and default `qs.unescape`.
#[inline(never)]
fn parse_default_amp_eq<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    obj: Local<'s, JsObject>,
    qs_str: Local<'s, JsString>,
    mut pairs: PairLimit<'s>,
    ran_js: &mut bool,
) -> JsResult<()> {
    let flat = cx.flatten(qs_str)?;
    if matches!(cx.json_units(flat), JsStr::Utf16(_)) {
        *ran_js = true;
        return parse_general(
            cx,
            lib,
            obj,
            qs_str,
            &[u16::from(b'&')],
            &[u16::from(b'=')],
            pairs,
            lib.slot(cx, FIRST_UNESCAPE),
            false,
        );
    }
    let mut pos: usize = 0;
    let mut count: u32 = 0;
    loop {
        if count & 255 == 255 {
            cx.poll_interrupt()?;
        }
        let JsStr::Latin1(bytes) = cx.json_units(flat) else {
            break;
        };
        let Some(p) = scan_amp_eq_latin1(bytes, pos) else {
            break;
        };
        pos = p.next_pos;
        if p.empty_skip {
            if pairs.step(cx)? {
                return Ok(());
            }
            count += 1;
            continue;
        }
        let key = make_decoded_key(cx, lib, flat, p.k_start, p.k_end, p.k_plus, p.k_pct, ran_js)?;
        let val = make_decoded_val(cx, lib, flat, p.v_start, p.v_end, p.v_plus, p.v_pct, ran_js)?;
        insert_key_val(cx, lib, obj, key, val, ran_js)?;
        if p.at_sep && pairs.step(cx)? {
            return Ok(());
        }
        count += 1;
    }
    Ok(())
}

/// Builds a `JsKey` from `flat[start..end]` with `+` -> ` ` and optional `%XX` decode.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn make_decoded_key<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    flat: Local<'s, FlatStr>,
    start: usize,
    end: usize,
    has_plus: bool,
    has_pct: bool,
    ran_js: &mut bool,
) -> JsResult<Local<'s, JsKey>> {
    if !has_plus && !has_pct {
        return Ok(cx.json_key(flat, start, end));
    }
    let s = make_decoded_val(cx, lib, flat, start, end, has_plus, has_pct, ran_js)?;
    cx.to_property_key(s)
}

/// Builds a `JsString` (as `Local`) from `flat[start..end]` with `+` -> ` ` and optional `%XX` decode.
#[allow(clippy::too_many_arguments)]
fn make_decoded_val<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    flat: Local<'s, FlatStr>,
    start: usize,
    end: usize,
    has_plus: bool,
    has_pct: bool,
    ran_js: &mut bool,
) -> JsResult<Local<'s>> {
    if start == end {
        return Ok(lib.slot(cx, EMPTY));
    }
    if !has_plus && !has_pct {
        return Ok(cx.json_string(flat, start, end).into());
    }
    // Zero-allocation stack fast path for short Latin-1 pieces (`<= 256` bytes).
    if let JsStr::Latin1(bytes) = cx.json_units(flat)
        && let Some(sub) = bytes.get(start..end)
        && sub.len() <= 256
    {
        let mut stack = [0u8; 256];
        if !has_pct {
            for (dst, &b) in stack.iter_mut().zip(sub.iter()) {
                *dst = if b == b'+' { b' ' } else { b };
            }
            return Ok(cx
                .new_string_latin1(stack.get(..sub.len()).unwrap_or_default())?
                .into());
        }
        match decode_uri_latin1_stack(sub, has_plus, &mut stack) {
            Ok(None) => return Ok(cx.json_string(flat, start, end).into()),
            Ok(Some(n)) => {
                return Ok(cx
                    .new_string_latin1(stack.get(..n).unwrap_or_default())?
                    .into());
            }
            Err(_) => {}
        }
    }
    make_decoded_val_heap(cx, lib, flat, start, end, has_plus, has_pct, ran_js)
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn make_decoded_val_heap<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    flat: Local<'s, FlatStr>,
    start: usize,
    end: usize,
    has_plus: bool,
    has_pct: bool,
    ran_js: &mut bool,
) -> JsResult<Local<'s>> {
    let replaced: Vec<u8> = match cx.json_units(flat) {
        JsStr::Latin1(bytes) => {
            let sub = bytes.get(start..end).unwrap_or_default();
            let mut v: Vec<u8> = Vec::with_capacity(sub.len());
            if has_plus {
                for &b in sub {
                    v.push(if b == b'+' { b' ' } else { b });
                }
            } else {
                v.extend_from_slice(sub);
            }
            v
        }
        JsStr::Utf16(_) => return Ok(lib.slot(cx, EMPTY)),
    };
    if !has_pct {
        return Ok(cx.new_string_latin1(&replaced)?.into());
    }
    match decode_uri_units(JsStr::Latin1(&replaced)) {
        Ok(None) => Ok(cx.new_string_latin1(&replaced)?.into()),
        Ok(Some(DecodedUnits::Latin1(v))) => Ok(cx.new_string_latin1(&v)?.into()),
        Ok(Some(DecodedUnits::Utf16(v))) => Ok(cx.new_string_utf16(&v)?.into()),
        Err(()) => {
            *ran_js = true;
            // Malformed URI: Node's `qsUnescape(s, undefined)` calls
            // `QueryString.unescapeBuffer(s, undefined).toString()`.
            let raw: Local<'s> = cx.new_string_latin1(&replaced)?.into();
            match qs_unescape_fallback(cx, lib, raw, Local::undefined()) {
                Ok(v) => Ok(v),
                Err(t) => {
                    cx.catch_exception(t)?;
                    let (u, is_first) = lib.read_member(cx, KEY_UNESCAPE, FIRST_UNESCAPE)?;
                    if is_first {
                        qs_unescape_core(cx, lib, raw, Local::boolean(true))
                    } else {
                        let exports = lib.exports(cx)?;
                        calls::call(cx, u, exports.into(), &[raw, Local::boolean(true)])
                    }
                }
            }
        }
    }
}

/// Inserts `(key, val)` into `obj` (null-prototype), matching Node's `addKeyVal` (`lib/querystring.js:383`).
#[inline]
fn insert_key_val<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    obj: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
    val: Local<'s>,
    ran_js: &mut bool,
) -> JsResult<()> {
    let cur = cx.get(obj, key)?;
    if cur.is_undefined() {
        return cx.put_own(obj, key, val);
    }
    *ran_js = true;
    insert_key_val_dup(cx, lib, obj, key, cur, val)
}

#[cold]
#[inline(never)]
fn insert_key_val_dup<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    obj: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
    cur: Local<'s>,
    val: Local<'s>,
) -> JsResult<()> {
    let key_pop = lib.key(cx, KEY_POP)?;
    let pop = calls::read_key(cx, cur, key_pop)?;
    if cx.to_boolean(pop) {
        if let Some(arr) = cur.as_array()
            && let Some(len) = cx.array_length(arr)
        {
            cx.set_index(arr, len, val, true)?;
            return Ok(());
        }
        let len_val = calls::read(cx, cur, "length")?;
        let pk = cx.to_property_key(len_val)?;
        cx.put(cur, pk, val)?;
    } else {
        let list = cx.create_array_from_list(&[cur, val])?;
        cx.create_data_property_or_throw(obj, key, list)?;
    }
    Ok(())
}

/// General scanner for arbitrary multi-char `sep`/`eq` or custom `decodeURIComponent`,
/// following Node's `lib/querystring.js:445-555` state machine character-by-character.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn parse_general<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    obj: Local<'s, JsObject>,
    qs_str: Local<'s, JsString>,
    sep_codes: &[u16],
    eq_codes: &[u16],
    mut pairs: PairLimit<'s>,
    decode: Local<'s>,
    custom_decode: bool,
) -> JsResult<()> {
    let flat = cx.flatten(qs_str)?;

    let mut pos: usize = 0;
    let total_len = cx.string_len(qs_str);
    let mut count: u32 = 0;
    let mut unused_ran = false;

    loop {
        if count & 255 == 255 {
            cx.poll_interrupt()?;
        }
        let scanned =
            scan_general_pair(cx.json_units(flat), pos, sep_codes, eq_codes, custom_decode);
        let Some((next_pos, pair)) = scanned else {
            break;
        };
        pos = next_pos;
        match pair {
            GeneralPair::EmptySkip => {
                if pairs.step(cx)? {
                    return Ok(());
                }
            }
            GeneralPair::Entry {
                key,
                val,
                key_encoded,
                val_encoded,
                at_sep,
            } => {
                let mut key_v = piece_to_js(cx, flat, key)?;
                let mut val_v = piece_to_js(cx, flat, val)?;
                if key_encoded && key_v.as_string().is_none_or(|s| cx.string_len(s) > 0) {
                    key_v = decode_str_general(cx, lib, key_v, decode, custom_decode)?;
                }
                if val_encoded && val_v.as_string().is_none_or(|s| cx.string_len(s) > 0) {
                    val_v = decode_str_general(cx, lib, val_v, decode, custom_decode)?;
                }
                let pk = cx.to_property_key(key_v)?;
                insert_key_val(cx, lib, obj, pk, val_v, &mut unused_ran)?;
                if at_sep && pairs.step(cx)? {
                    return Ok(());
                }
            }
        }
        count += 1;
        if pos >= total_len {
            break;
        }
    }
    Ok(())
}

enum GeneralPair {
    EmptySkip,
    Entry {
        key: Piece,
        val: Piece,
        key_encoded: bool,
        val_encoded: bool,
        at_sep: bool,
    },
}

/// Appends slice `from..to` of `units` into `Piece`.
#[inline(never)]
fn push_piece_slice(piece: &mut Piece, units: JsStr<'_>, from: usize, to: usize) {
    if from >= to {
        return;
    }
    if piece.is_empty() {
        *piece = Piece::Span(from, to);
        return;
    }
    materialize_piece(piece, units);
    let mut promote: Option<Vec<u16>> = None;
    match (&mut *piece, units) {
        (Piece::Latin1(v), JsStr::Latin1(b)) => {
            v.extend_from_slice(b.get(from..to).unwrap_or_default());
        }
        (Piece::Utf16(v), JsStr::Latin1(b)) => {
            for &byte in b.get(from..to).unwrap_or_default() {
                v.push(u16::from(byte));
            }
        }
        (Piece::Utf16(v), JsStr::Utf16(u)) => {
            v.extend_from_slice(u.get(from..to).unwrap_or_default());
        }
        (Piece::Latin1(v), JsStr::Utf16(u)) => {
            let mut wide: Vec<u16> = Vec::with_capacity(v.len() + (to - from));
            for &b in v.iter() {
                wide.push(u16::from(b));
            }
            wide.extend_from_slice(u.get(from..to).unwrap_or_default());
            promote = Some(wide);
        }
        (Piece::Span(_, _), _) => {}
    }
    if let Some(wide) = promote {
        *piece = Piece::Utf16(wide);
    }
}

#[inline(never)]
fn push_piece_ascii(piece: &mut Piece, units: JsStr<'_>, ascii: &[u8]) {
    materialize_piece(piece, units);
    match piece {
        Piece::Latin1(v) => v.extend_from_slice(ascii),
        Piece::Utf16(v) => {
            for &b in ascii {
                v.push(u16::from(b));
            }
        }
        Piece::Span(_, _) => {}
    }
}

fn materialize_piece(piece: &mut Piece, units: JsStr<'_>) {
    if let Piece::Span(a, b) = *piece {
        *piece = match units {
            JsStr::Latin1(bytes) => {
                let mut v: Vec<u8> = Vec::new();
                v.extend_from_slice(bytes.get(a..b).unwrap_or_default());
                Piece::Latin1(v)
            }
            JsStr::Utf16(slice) => {
                let mut v: Vec<u16> = Vec::new();
                v.extend_from_slice(slice.get(a..b).unwrap_or_default());
                Piece::Utf16(v)
            }
        };
    }
}

#[inline(never)]
fn piece_to_js<'s>(cx: &mut Cx<'s>, flat: Local<'s, FlatStr>, piece: Piece) -> JsResult<Local<'s>> {
    Ok(match piece {
        Piece::Span(a, b) => cx.json_string(flat, a, b).into(),
        Piece::Latin1(v) => cx.new_string_latin1(&v)?.into(),
        Piece::Utf16(v) => cx.new_string_utf16(&v)?.into(),
    })
}

/// Scans one pair starting at `start` using Node's exact state machine (`lib/querystring.js:455-553`).
#[inline(never)]
fn scan_general_pair(
    units: JsStr<'_>,
    start: usize,
    sep_codes: &[u16],
    eq_codes: &[u16],
    custom_decode: bool,
) -> Option<(usize, GeneralPair)> {
    let len = units.len();
    if start >= len {
        return None;
    }
    let sep_len = sep_codes.len();
    let eq_len = eq_codes.len();
    let plus_bytes: &[u8] = if custom_decode { b"%20" } else { b" " };

    let mut last_pos = start;
    let mut sep_idx: usize = 0;
    let mut eq_idx: usize = 0;
    let mut key = Piece::Span(0, 0);
    let mut val = Piece::Span(0, 0);
    let mut key_encoded = custom_decode;
    let mut val_encoded = custom_decode;
    let mut encode_check: u8 = 0;

    let mut i = start;
    while i < len {
        let code = units.at(i);
        if sep_codes.get(sep_idx) == Some(&code) {
            sep_idx += 1;
            if sep_idx == sep_len {
                let end = i + 1 - sep_idx;
                if eq_idx < eq_len {
                    if last_pos < end {
                        push_piece_slice(&mut key, units, last_pos, end);
                    } else if key.is_empty() {
                        return Some((i + 1, GeneralPair::EmptySkip));
                    }
                } else if last_pos < end {
                    push_piece_slice(&mut val, units, last_pos, end);
                }
                return Some((
                    i + 1,
                    GeneralPair::Entry {
                        key,
                        val,
                        key_encoded,
                        val_encoded,
                        at_sep: true,
                    },
                ));
            }
        } else {
            sep_idx = 0;
            if eq_idx < eq_len {
                if eq_codes.get(eq_idx) == Some(&code) {
                    eq_idx += 1;
                    if eq_idx == eq_len {
                        let end = i + 1 - eq_idx;
                        if last_pos < end {
                            push_piece_slice(&mut key, units, last_pos, end);
                        }
                        encode_check = 0;
                        last_pos = i + 1;
                    }
                    i += 1;
                    continue;
                }
                eq_idx = 0;
                if !key_encoded {
                    if code == u16::from(b'%') {
                        encode_check = 1;
                        i += 1;
                        continue;
                    } else if encode_check > 0 {
                        if unhex(code).is_some() {
                            encode_check = encode_check.saturating_add(1);
                            if encode_check == 3 {
                                key_encoded = true;
                            }
                            i += 1;
                            continue;
                        }
                        encode_check = 0;
                    }
                }
                if code == u16::from(b'+') {
                    if last_pos < i {
                        push_piece_slice(&mut key, units, last_pos, i);
                    }
                    push_piece_ascii(&mut key, units, plus_bytes);
                    last_pos = i + 1;
                    i += 1;
                    continue;
                }
            }
            if code == u16::from(b'+') {
                if last_pos < i {
                    push_piece_slice(&mut val, units, last_pos, i);
                }
                push_piece_ascii(&mut val, units, plus_bytes);
                last_pos = i + 1;
            } else if !val_encoded {
                if code == u16::from(b'%') {
                    encode_check = 1;
                } else if encode_check > 0 {
                    if unhex(code).is_some() {
                        encode_check = encode_check.saturating_add(1);
                        if encode_check == 3 {
                            val_encoded = true;
                        }
                    } else {
                        encode_check = 0;
                    }
                }
            }
        }
        i += 1;
    }

    // Leftover at end of string (`lib/querystring.js:543-552`).
    if last_pos < len {
        if eq_idx < eq_len {
            push_piece_slice(&mut key, units, last_pos, len);
        } else if sep_idx < sep_len {
            push_piece_slice(&mut val, units, last_pos, len);
        }
    } else if eq_idx == 0 && key.is_empty() {
        return None;
    }

    Some((
        len,
        GeneralPair::Entry {
            key,
            val,
            key_encoded,
            val_encoded,
            at_sep: false,
        },
    ))
}

/// Node's `decodeStr(s, decoder)` (`lib/querystring.js:563-569`).
#[inline(never)]
fn decode_str_general<'s>(
    cx: &mut Cx<'s>,
    lib: QsLib<'s>,
    s: Local<'s>,
    decoder: Local<'s>,
    custom_decode: bool,
) -> JsResult<Local<'s>> {
    let attempt = if !custom_decode {
        qs_unescape_core(cx, lib, s, Local::undefined())
    } else {
        calls::call(cx, decoder, Local::undefined(), &[s])
    };
    match attempt {
        Ok(v) => Ok(v),
        Err(t) => {
            cx.catch_exception(t)?;
            let (u, is_first) = lib.read_member(cx, KEY_UNESCAPE, FIRST_UNESCAPE)?;
            if is_first {
                qs_unescape_core(cx, lib, s, Local::boolean(true))
            } else {
                let exports = lib.exports(cx)?;
                calls::call(cx, u, exports.into(), &[s, Local::boolean(true)])
            }
        }
    }
}

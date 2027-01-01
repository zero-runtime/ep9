// Copyright Mathias Bynens <https://mathiasbynens.be/>
//
// Permission is hereby granted, free of charge, to any person obtaining
// a copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to
// permit persons to whom the Software is furnished to do so, subject to
// the following conditions:
//
// The above copyright notice and this permission notice shall be
// included in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
// EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
// NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE
// LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
// OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
// WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/punycode.js (v24.22.1), which is punycode.js 2.1.0.

//! `node:punycode` (deprecated, DEP0040): node v24.22.1's `lib/punycode.js` in Rust (MIT,
//! THIRD-PARTY-LICENSE "Node.js", "Punycode.js").
//!
//! ```text
//!  toASCII, toUnicode   the part behind the last-but-one '@' ─► its labels, the last one first ─► encode, decode
//!  encode, decode       RFC 3492 on code points, plain Rust ([`encoded`], [`decoded`])
//! ```
//!
//! The first load warns, unless the code that loads it is in a `node_modules` folder ([`warn`]).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostTable, JsObject, JsResult, Local, PropAttrs, Throw, WellKnownSymbol};

use super::buffer::check::old_kind;
use super::crypto::calls;
use super::get;
use super::url_legacy::is_inside_node_modules;

const FILE: &str = "node:punycode";

pub(super) const EXPORTS: &[&str] = &[
    "version",
    "ucs2",
    "decode",
    "encode",
    "toASCII",
    "toUnicode",
];

/// The numbers of RFC 3492, section 5, and the largest value of `lib/punycode.js`.
const MAX: i64 = 0x7FFF_FFFF;
const BASE: i64 = 36;
const T_MIN: i64 = 1;
const T_MAX: i64 = 26;
const SKEW: i64 = 38;
const DAMP: i64 = 700;
const FIRST_BIAS: i64 = 72;
const FIRST_N: i64 = 0x80;
const DELIMITER: u16 = b'-' as u16;

/// The 3 RangeErrors of the module.
#[derive(Debug, PartialEq, Eq)]
enum Fault {
    Overflow,
    NotBasic,
    Invalid,
}

impl Fault {
    #[cold]
    fn throw(self, cx: &mut Cx<'_>) -> Throw {
        cx.throw_range_error(match self {
            Fault::Overflow => "Overflow: input needs wider integers to process",
            Fault::NotBasic => "Illegal input >= 0x80 (not a basic code point)",
            Fault::Invalid => "Invalid input",
        })
    }
}

old_kind! {
    decode_points_fn => decode_points;
    decode_fn => decode;
    encode_fn => encode;
    to_ascii_fn => to_ascii;
    to_unicode_fn => to_unicode;
}

fn exports_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.method("decode", 1, decode_fn).attrs(all).constructs();
    t.method("encode", 1, encode_fn).attrs(all).constructs();
    t.method("toASCII", 1, to_ascii_fn).attrs(all).constructs();
    t.method("toUnicode", 1, to_unicode_fn)
        .attrs(all)
        .constructs();
}

fn ucs2_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.method("decode", 1, decode_points_fn)
        .named("ucs2decode")
        .attrs(all)
        .constructs();
    t.method("encode", 1, encode_points)
        .named("ucs2encode")
        .attrs(all);
}

/// Makes the exports of `node:punycode`, behind the warning.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    warn(cx, k)?;
    let exports = cx.new_object();
    let version = calls::text(cx, "2.1.0")?;
    calls::add(cx, exports, "version", version)?;
    let ucs2 = cx.new_object();
    cx.define_host_members(ucs2, ucs2_table, Local::undefined())?;
    calls::add(cx, exports, "ucs2", ucs2.into())?;
    cx.define_host_members(exports, exports_table, Local::undefined())?;
    Ok(exports.into())
}

/// DEP0040 (6), once: the module is made once.
fn warn<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    if is_inside_node_modules(cx, 10) {
        return Ok(());
    }
    let process = get(cx, k, "node:process")?;
    let emit = calls::read(cx, process, "emitWarning")?;
    let words = [
        "The `punycode` module is deprecated. Please use a userland alternative instead.",
        "DeprecationWarning",
        "DEP0040",
    ];
    let mut args = [Local::undefined(); 3];
    for (arg, word) in args.iter_mut().zip(words) {
        *arg = calls::text(cx, word)?;
    }
    calls::call_as(cx, emit, process, "process.emitWarning", &args)?;
    Ok(())
}

// ---- the texts -----------------------------------------------------------------------------------

/// The code units of `v`, on which the program calls string methods. For a value that is no string: the
/// error of the first read of `method`, or its call; an object that has the method counts as its text.
fn units<'s>(cx: &mut Cx<'s>, v: Local<'s>, method: &str) -> JsResult<Vec<u16>> {
    let s = match v.as_string() {
        Some(s) => s,
        None => {
            let f = calls::read(cx, v, method)?;
            if !f.is_callable() {
                let name = if method == "split" { "domain" } else { "input" };
                let text = format!("{name}.{method} is not a function");
                return Err(calls::type_error(cx, &text));
            }
            cx.to_string(v)?
        }
    };
    let flat = cx.flatten(s)?;
    let text = cx.string_units(flat);
    Ok((0..text.len()).map(|i| text.at(i)).collect())
}

/// The code units of the input of a function that reads its `length` first: a value with none is empty.
fn units_by_length<'s>(cx: &mut Cx<'s>, v: Local<'s>, method: &str) -> JsResult<Vec<u16>> {
    if !v.is_string() {
        let length = calls::read(cx, v, "length")?;
        if cx.to_number(length)?.is_nan() && method == "charCodeAt" {
            return Ok(Vec::new());
        }
    }
    units(cx, v, method)
}

/// The code points of `text`; a surrogate with no partner stays as it is (101).
fn points(text: &[u16]) -> Vec<u32> {
    char::decode_utf16(text.iter().copied())
        .map(|c| c.map_or_else(|e| u32::from(e.unpaired_surrogate()), u32::from))
        .collect()
}

/// `String.fromCodePoint(...points)`.
fn utf16_of(cx: &mut Cx<'_>, points: &[u32]) -> JsResult<Vec<u16>> {
    let mut out = Vec::with_capacity(points.len());
    for &p in points {
        push_point(cx, &mut out, p)?;
    }
    Ok(out)
}

fn push_point(cx: &mut Cx<'_>, out: &mut Vec<u16>, p: u32) -> JsResult<()> {
    if let Ok(unit) = u16::try_from(p) {
        // (also a surrogate)
        out.push(unit);
        return Ok(());
    }
    let Some(c) = char::from_u32(p) else {
        return Err(cx.throw_range_error(&format!("Invalid code point {p}")));
    };
    out.extend_from_slice(c.encode_utf16(&mut [0; 2]));
    Ok(())
}

// ---- RFC 3492 ------------------------------------------------------------------------------------

/// The value of a digit (155).
fn digit_of(c: u16) -> i64 {
    let c = i64::from(c);
    match c {
        0x30..0x3A => 26 + (c - 0x30),
        0x41..0x5B => c - 0x41,
        0x61..0x7B => c - 0x61,
        _ => BASE,
    }
}

/// The digit of a value below [`BASE`], in lower case (180).
fn digit(d: i64) -> u16 {
    (d + 22 + if d < 26 { 75 } else { 0 }) as u16
}

/// The bias behind a delta (191).
fn adapt(delta: i64, points: i64, is_first: bool) -> i64 {
    let mut delta = if is_first { delta / DAMP } else { delta >> 1 };
    delta += delta / points;
    let mut k = 0;
    while delta > ((BASE - T_MIN) * T_MAX) >> 1 {
        delta /= BASE - T_MIN;
        k += BASE;
    }
    k + (BASE - T_MIN + 1) * delta / (delta + SKEW)
}

fn threshold(k: i64, bias: i64) -> i64 {
    (k - bias).clamp(T_MIN, T_MAX)
}

/// `decode(input)` (209): the code points.
fn decoded(input: &[u16]) -> Result<Vec<u32>, Fault> {
    let basic = input.iter().rposition(|&c| c == DELIMITER).unwrap_or(0);
    let mut out: Vec<u32> = Vec::with_capacity(input.len());
    for &c in input.iter().take(basic) {
        if c >= 0x80 {
            return Err(Fault::NotBasic);
        }
        out.push(u32::from(c));
    }
    let mut rest = input.iter().skip(if basic > 0 { basic + 1 } else { 0 });
    let (mut i, mut n, mut bias) = (0, FIRST_N, FIRST_BIAS);
    while rest.len() > 0 {
        let (old, mut w, mut k) = (i, 1, BASE);
        loop {
            let d = rest.next().map_or(BASE, |&c| digit_of(c));
            if d >= BASE {
                return Err(Fault::Invalid);
            }
            if d > (MAX - i) / w {
                return Err(Fault::Overflow);
            }
            i += d * w;
            let t = threshold(k, bias);
            if d < t {
                break;
            }
            if w > MAX / (BASE - t) {
                return Err(Fault::Overflow);
            }
            w *= BASE - t;
            k += BASE;
        }
        let points = out.len() as i64 + 1;
        bias = adapt(i - old, points, old == 0);
        if i / points > MAX - n {
            return Err(Fault::Overflow);
        }
        n += i / points;
        i %= points;
        out.insert(i as usize, n as u32);
        i += 1;
    }
    Ok(out)
}

/// `encode(input)` (301), behind `out`.
fn encoded(input: &[u32], out: &mut Vec<u16>) -> Result<(), Fault> {
    let start = out.len();
    out.extend(input.iter().filter(|&&p| p < 0x80).map(|&p| p as u16));
    let basic = (out.len() - start) as i64;
    if basic > 0 {
        out.push(DELIMITER);
    }
    let (mut n, mut delta, mut bias, mut done) = (FIRST_N, 0_i64, FIRST_BIAS, basic);
    while done < input.len() as i64 {
        let next = input.iter().map(|&p| i64::from(p)).filter(|&p| p >= n);
        let m = next.min().unwrap_or(MAX);
        if m - n > (MAX - delta) / (done + 1) {
            return Err(Fault::Overflow);
        }
        delta += (m - n) * (done + 1);
        n = m;
        for &p in input {
            let p = i64::from(p);
            if p < n {
                delta += 1;
                if delta > MAX {
                    return Err(Fault::Overflow);
                }
            }
            if p == n {
                let (mut q, mut k) = (delta, BASE);
                loop {
                    let t = threshold(k, bias);
                    if q < t {
                        break;
                    }
                    out.push(digit(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                out.push(digit(q));
                bias = adapt(delta, done + 1, done == basic);
                delta = 0;
                done += 1;
            }
        }
        delta += 1;
        n += 1;
    }
    Ok(())
}

// ---- the functions -------------------------------------------------------------------------------

/// `ucs2.decode(string)` (101).
fn decode_points<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let text = units_by_length(cx, args.get(0), "charCodeAt")?;
    let out = cx.new_array();
    for (i, point) in (0..).zip(points(&text)) {
        cx.create_data_property_index_or_throw(out, i, Local::number(f64::from(point)))?;
    }
    Ok(out.into())
}

/// `ucs2.encode(codePoints)` (133): `String.fromCodePoint(...codePoints)`.
fn encode_points<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let points = args.get(0);
    if points.is_undefined_or_null() {
        let what = if points.is_null() {
            "null"
        } else {
            "undefined"
        };
        let text = format!("codePoints is not iterable (cannot read property {what})");
        return Err(cx.throw_type_error(&text));
    }
    let key = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    let start = cx.get_v(points, key)?;
    if !cx.is_callable(start) {
        let text = "Spread syntax requires ...iterable[Symbol.iterator] to be a function";
        return Err(cx.throw_type_error(text));
    }
    let mut it = cx.get_iterator_from_method(points, start)?;
    let list = cx.scratch_list();
    while let Some(v) = cx.iterator_step_value(&mut it)? {
        list.push(v);
    }
    let mut out = Vec::with_capacity(list.len());
    for i in 0..list.len() {
        let v = list.get(i);
        let n = cx.to_number(v)?;
        if n.trunc() != n || !(0.0..=1_114_111.0).contains(&n) {
            let text = cx.to_rust_string(Local::number(n))?;
            let text = format!("Invalid code point {text}");
            return Err(cx.throw_range_error(&text));
        }
        push_point(cx, &mut out, n as u32)?;
    }
    Ok(cx.new_string_utf16(&out)?.into())
}

/// `decode(input)` (209).
fn decode<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let text = units_by_length(cx, args.get(0), "lastIndexOf")?;
    match decoded(&text) {
        Ok(points) => {
            let text = utf16_of(cx, &points)?;
            Ok(cx.new_string_utf16(&text)?.into())
        }
        Err(fault) => Err(fault.throw(cx)),
    }
}

/// `encode(input)` (301).
fn encode<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let text = units_by_length(cx, args.get(0), "charCodeAt")?;
    let mut out = Vec::with_capacity(text.len() + 8);
    match encoded(&points(&text), &mut out) {
        Ok(()) => Ok(cx.new_string_utf16(&out)?.into()),
        Err(fault) => Err(fault.throw(cx)),
    }
}

/// `toASCII(input)` (404).
fn to_ascii<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let text = units(cx, args.get(0), "split")?;
    map_domain(cx, &text, |cx, label| {
        if label.iter().all(|&c| c < 0x80) {
            return Ok(label.to_vec());
        }
        let mut out: Vec<u16> = "xn--".encode_utf16().collect();
        match encoded(&points(label), &mut out) {
            Ok(()) => Ok(out),
            Err(fault) => Err(fault.throw(cx)),
        }
    })
}

/// `toUnicode(input)` (386).
fn to_unicode<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let text = units(cx, args.get(0), "split")?;
    map_domain(cx, &text, |cx, label| {
        let Some(rest) = label.strip_prefix(&[0x78, 0x6E, 0x2D, 0x2D]) else {
            return Ok(label.to_vec());
        };
        let mut lower = Vec::with_capacity(rest.len());
        for c in char::decode_utf16(rest.iter().copied()) {
            match c {
                Ok(c) => {
                    for c in c.to_lowercase() {
                        lower.extend_from_slice(c.encode_utf16(&mut [0; 2]));
                    }
                }
                Err(e) => lower.push(e.unpaired_surrogate()),
            }
        }
        match decoded(&lower) {
            Ok(points) => utf16_of(cx, &points),
            Err(fault) => Err(fault.throw(cx)),
        }
    })
}

/// `mapDomain(domain, callback)` (78): of a mail address only the part behind the first `@` changes; the
/// callback runs for the last label first.
fn map_domain<'s>(
    cx: &mut Cx<'s>,
    text: &[u16],
    callback: impl Fn(&mut Cx<'s>, &[u16]) -> JsResult<Vec<u16>>,
) -> JsResult<Local<'s>> {
    let mut parts = text.split(|&c| c == u16::from(b'@'));
    let first = parts.next().unwrap_or_default();
    let (mut out, domain) = match parts.next() {
        Some(domain) => {
            let mut head = first.to_vec();
            head.push(u16::from(b'@'));
            (head, domain)
        }
        None => (Vec::new(), first),
    };
    let is_dot = |&c: &u16| matches!(c, 0x2E | 0x3002 | 0xFF0E | 0xFF61);
    let mut labels = Vec::new();
    for label in domain.rsplit(is_dot) {
        labels.push(callback(cx, label)?);
    }
    for (i, label) in labels.iter().rev().enumerate() {
        if i > 0 {
            out.push(u16::from(b'.'));
        }
        out.extend_from_slice(label);
    }
    Ok(cx.new_string_utf16(&out)?.into())
}

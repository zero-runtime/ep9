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
// Ported for ep9 from Node.js lib/_http_common.js and lib/internal/freelist.js (v24.22.1).

//! `_http_common`: the checks of names and values, the pool of parsers, and what a parser does with its events.
//!
//! ```text
//!  alloc(cx, h)          a parser of the pool `parsers`, with these four functions in its slots
//!  free_parser(..)       takes it off its socket and its message, and puts it back
//!
//!  parserOnHeaders          headers of a long head, and the trailers ─► parser._headers, parser._url
//!  parserOnHeadersComplete  new IncomingMessage(socket) ─► parser.onIncoming(message, shouldKeepAlive)
//!  parserOnBody             message.push(buffer); false ─► socket.pause()
//!  parserOnMessageComplete  message.complete, the trailers, message.push(null)
//! ```
//!
//! The header names of requests are often the same few: [`name_text`] and [`lower_key`] keep the last string with
//! its key in lower case for each of 128 places.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_http::node::{METHODS, is_token, is_value, lenient};
use ep9_vm::{
    Args, Cx, HostFn, HostTable, IntrinsicId, JsKey, JsObject, JsResult, JsStr, JsString, Local,
    PropAttrs,
};

use super::super::errors::validate;
use super::super::timers;
use super::{
    H, It, Nm, at, at_if, incoming, is_on, keep_of, make_class, methods, number_at, parser, put,
    read, send, send_to, text,
};
use crate::keep;

/// `MAX_HEADER_PAIRS`.
const MOST_PAIRS: i32 = 2000;

// ---- the exports --------------------------------------------------------------------------------------------

/// The names of `node:_http_common`, in the order of node.
pub(super) const NAMES: &[&str] = &[
    "_checkInvalidHeaderChar",
    "_checkIsHttpToken",
    "chunkExpression",
    "continueExpression",
    "CRLF",
    "freeParser",
    "methods",
    "parsers",
    "kIncomingMessage",
    "HTTPParser",
    "isLenient",
    "calculateLenientFlags",
    "prepareError",
    "kSkipPendingData",
];

methods! {
    check_invalid_header_char => check_invalid_header_char_steps;
    check_is_http_token => check_is_http_token_steps;
    free_parser_fn => free_parser_steps;
    is_lenient => is_lenient_steps;
    calculate_lenient_flags => calculate_lenient_flags_steps;
    prepare_error => prepare_error_steps;
    parser_on_headers => parser_on_headers_steps;
    parser_on_headers_complete => parser_on_headers_complete_steps;
    parser_on_body => parser_on_body_steps;
    parser_on_message_complete => parser_on_message_complete_steps;
    parsers_cb => parsers_cb_steps;
    close_parser => close_parser_steps;
}

pub(super) fn exports(t: &mut HostTable) {
    t.file("node:_http_common");
    let all = PropAttrs::ALL;
    let old = |t: &mut HostTable, key: &'static str, name: &'static str, length, f: HostFn| {
        t.method(key, length, f).named(name).attrs(all).constructs();
    };
    old(
        t,
        "_checkInvalidHeaderChar",
        "checkInvalidHeaderChar",
        1,
        check_invalid_header_char,
    );
    old(
        t,
        "_checkIsHttpToken",
        "checkIsHttpToken",
        1,
        check_is_http_token,
    );
    t.item("chunkExpression", It::ChunkExpression as u32)
        .attrs(all);
    t.item("continueExpression", It::ContinueExpression as u32)
        .attrs(all);
    t.text("CRLF", "\r\n").attrs(all);
    old(t, "freeParser", "freeParser", 3, free_parser_fn);
    t.item("methods", It::ParserMethods as u32).attrs(all);
    t.item("parsers", It::Parsers as u32).attrs(all);
    t.item("kIncomingMessage", It::KIncomingMessage as u32)
        .attrs(all);
    t.item("HTTPParser", It::Parser as u32).attrs(all);
    old(t, "isLenient", "isLenient", 0, is_lenient);
    old(
        t,
        "calculateLenientFlags",
        "calculateLenientFlags",
        2,
        calculate_lenient_flags,
    );
    old(t, "prepareError", "prepareError", 3, prepare_error);
    t.item("kSkipPendingData", It::KSkipPending as u32)
        .attrs(all);
}

/// The values that only the object of `_http_common` needs.
pub(super) fn make_values<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    for (at, source) in [
        (It::ChunkExpression, "(?:^|\\W)chunked(?:$|\\W)"),
        (It::ContinueExpression, "(?:^|\\W)100-continue(?:$|\\W)"),
    ] {
        let class = cx.intrinsic(IntrinsicId::RegExp);
        let args = [text(cx, source)?, text(cx, "i")?];
        let made = cx.construct(class, &args, class)?;
        h.put(cx, at, made)?;
    }
    let list = method_names(cx, false)?;
    h.put(cx, It::ParserMethods, list)
}

/// The methods that a server takes: by their numbers, or sorted (`http.METHODS`).
pub(super) fn method_names<'s>(cx: &mut Cx<'s>, is_sorted: bool) -> JsResult<Local<'s>> {
    // (34 to 45: PRI, and the methods of RTSP)
    let mut names: Vec<&str> = (0..)
        .zip(METHODS)
        .filter(|(i, _)| !(34..=45).contains(i))
        .map(|(_, name)| name)
        .collect();
    if is_sorted {
        names.sort_unstable();
    }
    let list = cx.new_array();
    for (i, name) in (0..).zip(names) {
        let name = cx.key(name);
        cx.create_data_property_index_or_throw(list, i, name.value())?;
    }
    Ok(list.into())
}

// ---- the text of names and values ---------------------------------------------------------------------------

/// The text of `s`: `f` reads it with no GC point between.
///
/// A text with no character above U+00FF comes as `Latin1`, also if the string has two bytes for each character: a part
/// of a longer text keeps the form of that text (`'\u20ac Content-Length'.slice(2)`). So `f` can compare with bytes.
pub(super) fn with_text<'s, R>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    f: impl FnOnce(JsStr<'_>) -> R,
) -> JsResult<R> {
    let flat = cx.flatten(s)?;
    let text = cx.string_units(flat);
    if let JsStr::Utf16(units) = text
        && let Some(bytes) = narrow(units)
    {
        return Ok(f(JsStr::Latin1(&bytes)));
    }
    Ok(f(text))
}

/// The bytes of `units`, if none is above 0xff.
fn narrow(units: &[u16]) -> Option<Vec<u8>> {
    // (looks first: most texts of this form have a unit above 0xff, and a body can be long)
    units
        .iter()
        .all(|&u| u <= 0xff)
        .then(|| units.iter().map(|&u| u as u8).collect())
}

/// `checkIsHttpToken(v)` for a string.
pub(super) fn is_token_text<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<bool> {
    with_text(cx, s, |t| match t {
        JsStr::Latin1(t) => is_token(t),
        JsStr::Utf16(t) => {
            let one = |u: &u16| u8::try_from(*u).is_ok_and(|b| is_token(&[b]));
            !t.is_empty() && t.iter().all(one)
        }
    })
}

/// `checkInvalidHeaderChar(v, lenient)`: ToString(v) has a character that no header value can have.
pub(super) fn is_bad_value<'s>(cx: &mut Cx<'s>, v: Local<'s>, is_loose: bool) -> JsResult<bool> {
    let s = match v.as_string() {
        Some(s) => s,
        None => cx.to_string(v)?,
    };
    let is_good = move |t: &[u8]| match is_loose {
        true => !t.iter().any(|b| matches!(b, 0 | b'\r' | b'\n')),
        false => is_value(t),
    };
    with_text(cx, s, |t| match t {
        JsStr::Latin1(t) => !is_good(t),
        JsStr::Utf16(t) => !t
            .iter()
            .all(|u| u8::try_from(*u).is_ok_and(|b| is_good(&[b]))),
    })
}

/// `/(?:^|\W)word(?:$|\W)/i.test(v)`; `word` is in lower case.
pub(super) fn has_word<'s>(cx: &mut Cx<'s>, v: Local<'s>, word: &[u8]) -> JsResult<bool> {
    let s = cx.to_string(v)?;
    with_text(cx, s, |t| match t {
        JsStr::Latin1(t) => find_word(t.len(), |i| t.get(i).copied(), word),
        JsStr::Utf16(t) => find_word(
            t.len(),
            // (a unit above 0xff is no part of a word)
            |i| t.get(i).map(|u| u8::try_from(*u).unwrap_or(0xff)),
            word,
        ),
    })
}

fn find_word(len: usize, at: impl Fn(usize) -> Option<u8>, word: &[u8]) -> bool {
    let is_edge = |b: Option<u8>| b.is_none_or(|b| !b.is_ascii_alphanumeric() && b != b'_');
    (0..len).any(|from| {
        (from == 0 || is_edge(at(from - 1)))
            && word
                .iter()
                .enumerate()
                .all(|(i, w)| at(from + i).is_some_and(|b| b.eq_ignore_ascii_case(w)))
            && is_edge(at(from + word.len()))
    })
}

fn check_invalid_header_char_steps<'s>(
    cx: &mut Cx<'s>,
    _h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let is_loose = cx.to_boolean(args.get(1));
    Ok(Local::boolean(is_bad_value(cx, args.get(0), is_loose)?))
}

fn check_is_http_token_steps<'s>(
    cx: &mut Cx<'s>,
    _h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    if let Some(s) = v.as_string() {
        return Ok(Local::boolean(is_token_text(cx, s)?));
    }
    // (node reads the parts of any value)
    let length = cx.get_v(v, "length")?;
    let n = cx.to_number(length)?;
    if n >= 10.0 {
        let s = cx.to_string(v)?;
        return Ok(Local::boolean(is_token_text(cx, s)?));
    }
    if length.as_number() == Some(0.0) {
        return Ok(Local::boolean(false));
    }
    let mut i = 0;
    while f64::from(i) < n {
        let f = cx.get_v(v, "charCodeAt")?;
        if !f.is_callable() {
            return Err(cx.throw_type_error("val.charCodeAt is not a function"));
        }
        let code = cx.call(f, v, &[Local::int32(i)])?;
        let is_good = code
            .as_number()
            .is_some_and(|n| n.fract() == 0.0 && (0.0..256.0).contains(&n) && is_token(&[n as u8]));
        if !is_good {
            return Ok(Local::boolean(false));
        }
        i += 1;
    }
    Ok(Local::boolean(true))
}

// ---- the names of headers -----------------------------------------------------------------------------------

/// The places of the table of names, and the values of each: the string, its key in lower case, its kind.
const PLACES: u64 = 128;
const WIDTH: u64 = 3;
/// A longer name has no place.
const LONGEST: usize = 40;

/// What a second header of the same name does (`matchKnownFields` of `lib/_http_incoming.js`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    /// `a, b`.
    Joined,
    /// A list: `set-cookie`.
    List,
    /// `a; b`: `cookie`.
    Cookie,
    /// The first one stays.
    Once,
}

impl Field {
    fn of(lower: &[u8]) -> Field {
        match lower {
            b"set-cookie" => Field::List,
            b"cookie" => Field::Cookie,
            b"age"
            | b"host"
            | b"from"
            | b"etag"
            | b"server"
            | b"referer"
            | b"expires"
            | b"location"
            | b"user-agent"
            | b"retry-after"
            | b"content-type"
            | b"max-forwards"
            | b"authorization"
            | b"last-modified"
            | b"content-length"
            | b"if-modified-since"
            | b"proxy-authorization"
            | b"if-unmodified-since" => Field::Once,
            _ => Field::Joined,
        }
    }

    fn from_number(n: i32) -> Field {
        match n {
            1 => Field::List,
            2 => Field::Cookie,
            3 => Field::Once,
            _ => Field::Joined,
        }
    }

    fn number(self) -> i32 {
        match self {
            Field::Joined => 0,
            Field::List => 1,
            Field::Cookie => 2,
            Field::Once => 3,
        }
    }
}

/// The first item of the place of `name` in the table.
fn place_of(name: &[u8]) -> Option<u64> {
    if name.is_empty() || name.len() > LONGEST {
        return None;
    }
    let word = |part: &[u8]| part.iter().fold(0u64, |a, &b| a << 8 | u64::from(b));
    let (head, tail) = name.split_at(name.len().min(8));
    let tail = tail.get(tail.len().saturating_sub(8)..).unwrap_or_default();
    let mixed = (word(head) ^ word(tail).rotate_left(23) ^ name.len() as u64)
        .wrapping_mul(0x9e37_79b9_7f4a_7c15);
    Some((mixed >> 57) % PLACES * WIDTH)
}

/// The empty table: all its places are there, because a write behind the end is refused.
pub(super) fn new_names<'s>(cx: &mut Cx<'s>) -> Local<'s> {
    let none = Local::undefined();
    cx.new_record(&[none; (PLACES * WIDTH) as usize]).into()
}

fn names<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<Local<'s, JsObject>> {
    h.object(cx, It::Names)
}

/// True if the place `i` holds the text `name`.
fn holds<'s>(cx: &mut Cx<'s>, table: Local<'s, JsObject>, i: u64, name: &[u8]) -> bool {
    let kept = cx.dense_element(table, i).and_then(|v| v.as_string());
    // (a kept string is flat)
    let Some(Ok(flat)) = kept.map(|s| cx.flatten(s)) else {
        return false;
    };
    matches!(cx.string_units(flat), JsStr::Latin1(t) if t == name)
}

/// Puts `name` at its place. Its key in lower case comes when a program reads a header by its name ([`lower_key`]):
/// a client that sends new names all the time makes no keys.
fn learn<'s>(
    cx: &mut Cx<'s>,
    table: Local<'s, JsObject>,
    i: u64,
    name: &[u8],
) -> JsResult<Local<'s>> {
    let s = cx.new_string_latin1(name)?;
    // (the name goes last: a place with a new name and an old key is never seen)
    cx.set_dense_item(table, i, Local::undefined());
    cx.set_dense_item(table, i + 1, Local::undefined());
    cx.set_dense_item(table, i, s);
    Ok(s.into())
}

/// The string of a header name from the wire.
pub(super) fn name_text<'s>(cx: &mut Cx<'s>, h: H<'s>, name: &[u8]) -> JsResult<Local<'s>> {
    let Some(i) = place_of(name).filter(|_| name.is_ascii()) else {
        return Ok(cx.new_string_latin1(name)?.into());
    };
    let table = names(cx, h)?;
    if holds(cx, table, i, name) {
        return Ok(cx.dense_element(table, i).unwrap_or(Local::undefined()));
    }
    learn(cx, table, i, name)
}

/// `name.toLowerCase()` as a key, and what a second header of that name does.
pub(super) fn lower_key<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    name: Local<'s, JsString>,
) -> JsResult<(Local<'s, JsKey>, Field)> {
    let mut copy = [0u8; LONGEST];
    // (a copy on the stack: the table is changed below)
    let known = with_text(cx, name, |t| match t {
        JsStr::Latin1(t) if t.is_ascii() => copy.get_mut(..t.len()).map(|to| {
            to.copy_from_slice(t);
            t.len()
        }),
        _ => None,
    })?;
    if let Some(name) = known.and_then(|n| copy.get(..n))
        && let Some(i) = place_of(name)
    {
        let table = names(cx, h)?;
        if !holds(cx, table, i, name) {
            learn(cx, table, i, name)?;
        }
        let key = cx.dense_element(table, i + 1).and_then(|v| cx.as_key(v));
        let kind = cx.dense_element(table, i + 2).and_then(|v| v.as_int32());
        if let (Some(key), Some(kind)) = (key, kind) {
            return Ok((key, Field::from_number(kind)));
        }
        let lower = name.to_ascii_lowercase();
        let kind = Field::of(&lower);
        let lower = cx.new_string_latin1(&lower)?;
        let key = cx.intern(lower);
        cx.set_dense_item(table, i + 2, Local::int32(kind.number()));
        cx.set_dense_item(table, i + 1, key.value());
        return Ok((key, kind));
    }
    // An empty name, a long one, or one with letters that are no ASCII: none of them is in the list of `Field::of`.
    let lower = match cx.string_ascii_case(name, false) {
        Some(lower) => lower,
        None => {
            let f = cx.get_v(name, "toLowerCase")?;
            let v = cx.call(f, name, &[])?;
            cx.to_string(v)?
        }
    };
    Ok((cx.intern(lower), Field::Joined))
}

// ---- lenient --------------------------------------------------------------------------------------------------

/// `isLenient()`: the flag `--insecure-http-parser`.
pub(super) fn is_lenient_now() -> bool {
    crate::state::current().is_some_and(|rt| rt.node.on("--insecure-http-parser"))
}

fn is_lenient_steps<'s>(
    _cx: &mut Cx<'s>,
    _h: H<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(is_lenient_now()))
}

/// `calculateLenientFlags(httpValidation, insecureHTTPParser)`: the flags of `parser.initialize`.
pub(super) fn lenient_flags<'s>(
    cx: &mut Cx<'s>,
    validation: Local<'s>,
    insecure: Local<'s>,
) -> JsResult<u16> {
    if let Some(s) = validation.as_string() {
        let flags = with_text(cx, s, |t| match t {
            JsStr::Latin1(b"strict") => Some(0),
            JsStr::Latin1(b"relaxed") => Some(lenient::HEADER_VALUE_RELAXED),
            JsStr::Latin1(b"insecure") => Some(lenient::ALL),
            _ => None,
        })?;
        if let Some(flags) = flags {
            return Ok(flags);
        }
    }
    let is_loose = if insecure.is_undefined() {
        is_lenient_now()
    } else {
        cx.to_boolean(insecure)
    };
    Ok(if is_loose { lenient::ALL } else { 0 })
}

fn calculate_lenient_flags_steps<'s>(
    cx: &mut Cx<'s>,
    _h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let flags = lenient_flags(cx, args.get(0), args.get(1))?;
    Ok(Local::int32(flags.into()))
}

/// `prepareError(err, parser, rawPacket)`: the packet and the message of a parse error.
pub(super) fn prepare_error_of<'s>(
    cx: &mut Cx<'s>,
    err: Local<'s>,
    parser: Local<'s>,
    packet: Local<'s>,
) -> JsResult<()> {
    let packet = if cx.to_boolean(packet) {
        packet
    } else {
        let f = cx.get_v(parser, "getCurrentBuffer")?;
        cx.call(f, parser, &[])?
    };
    cx.put(err, "rawPacket", packet)?;
    let reason = read(cx, err, "reason")?;
    if let Some(reason) = reason.as_string() {
        let head = cx.new_string("Parse Error: ")?;
        let message = cx.string_concat(head, reason)?;
        cx.put(err, "message", message)?;
    }
    Ok(())
}

fn prepare_error_steps<'s>(
    cx: &mut Cx<'s>,
    _h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    prepare_error_of(cx, args.get(0), args.get(1), args.get(2))?;
    Ok(Local::undefined())
}

// ---- the pool -----------------------------------------------------------------------------------------------

fn list_table(t: &mut HostTable) {
    t.file("node:internal/freelist");
    t.function_class("FreeList", 3, new_free_list);
    t.method("alloc", 0, pool_alloc);
    t.method("free", 1, pool_free);
}

/// Makes `parsers`, and the functions of its parsers.
pub(super) fn make_pool<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    let functions: [(It, &str, u32, HostFn); 5] = [
        (It::OnHeaders, "parserOnHeaders", 2, parser_on_headers),
        (
            It::OnHeadersComplete,
            "parserOnHeadersComplete",
            9,
            parser_on_headers_complete,
        ),
        (It::OnBody, "parserOnBody", 1, parser_on_body),
        (
            It::OnMessageComplete,
            "parserOnMessageComplete",
            0,
            parser_on_message_complete,
        ),
        (It::CloseParser, "closeParserInstance", 1, close_parser),
    ];
    for (at, name, length, f) in functions {
        let f = cx.new_builtin_closure(f, name, length, h.value());
        h.put(cx, at, f)?;
    }
    let class = make_class(cx, h, list_table, None, (It::FreeList, None))?;
    let make = cx.new_builtin_closure(parsers_cb, "parsersCb", 0, h.value());
    let name = text(cx, "parsers")?;
    let pool = cx.construct(class, &[name, Local::int32(1000), make.into()], class)?;
    h.put(cx, It::Parsers, pool)
}

fn new_free_list<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = super::this_of(cx, this, nt)?;
    let list = cx.new_array();
    for (name, v) in [
        ("name", args.get(0)),
        ("ctor", args.get(2)),
        ("max", args.get(1)),
        ("list", list.into()),
    ] {
        cx.put(this, name, v)?;
    }
    Ok(this)
}

fn pool_alloc<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let list = at(cx, h, this, Nm::List)?;
    if let Some(list) = list.as_object()
        && cx.array_length(list).is_some_and(|n| n > 0)
        && let Some(v) = cx.dense_pop(list)
    {
        return Ok(v);
    }
    let length = cx.get_v(list, "length")?;
    if cx.to_number(length)? > 0.0 {
        let pop = cx.get_v(list, "pop")?;
        return cx.call(pop, list, &[]);
    }
    let make = cx.get_v(this, "ctor")?;
    cx.call_args(make, this, args.rest(0))
}

fn pool_free<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    Ok(Local::boolean(pool_put(cx, h, this, args.get(0))?))
}

/// `pool.free(v)`: false if the pool is full.
fn pool_put<'s>(cx: &mut Cx<'s>, h: H<'s>, pool: Local<'s>, v: Local<'s>) -> JsResult<bool> {
    let list = at(cx, h, pool, Nm::List)?;
    let max = number_at(cx, h, pool, Nm::Max)?;
    let length = cx.get_v(list, "length")?;
    let n = cx.to_number(length)?;
    // (written as node writes it: a NaN frees nothing)
    if n < max {
        send(cx, h, list, Nm::Push, &[v])?;
        return Ok(true);
    }
    Ok(false)
}

fn parsers_cb_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let p = parser::fresh(cx, h)?;
    clean_parser(cx, h, p)?;
    if let Some(o) = p.as_object() {
        for (slot, f) in [
            (parser::ON_HEADERS, It::OnHeaders),
            (parser::ON_HEADERS_COMPLETE, It::OnHeadersComplete),
            (parser::ON_BODY, It::OnBody),
            (parser::ON_MESSAGE_COMPLETE, It::OnMessageComplete),
        ] {
            let f = h.item(cx, f);
            cx.set_index(o, slot, f, true)?;
        }
    }
    Ok(p)
}

/// `cleanParser(parser)`.
fn clean_parser<'s>(cx: &mut Cx<'s>, h: H<'s>, p: Local<'s>) -> JsResult<()> {
    let null = Local::null();
    let list = cx.new_array();
    put(cx, h, p, Nm::Headers_, list)?;
    let empty = h.key(cx, Nm::Empty)?.value();
    put(cx, h, p, Nm::Url_, empty)?;
    for name in [Nm::Socket, Nm::Incoming, Nm::Outgoing] {
        put(cx, h, p, name, null)?;
    }
    put(cx, h, p, Nm::MaxHeaderPairs, Local::int32(MOST_PAIRS))?;
    if let Some(o) = p.as_object() {
        for slot in [
            parser::ON_MESSAGE_BEGIN,
            parser::ON_EXECUTE,
            parser::ON_TIMEOUT,
        ] {
            cx.set_index(o, slot, null, true)?;
        }
    }
    put(cx, h, p, Nm::Consumed_, Local::boolean(false))?;
    put(cx, h, p, Nm::OnIncoming, null)?;
    put(cx, h, p, Nm::JoinDuplicateHeaders, null)
}

/// `freeParser(parser, req, socket)`: takes the parser off its message and its socket, and puts it into the pool. Each
/// of the three can be undefined or null.
pub(super) fn free_parser<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    p: Local<'s>,
    req: Local<'s>,
    socket: Local<'s>,
) -> JsResult<()> {
    if cx.to_boolean(p) {
        if is_on(cx, h, p, Nm::Consumed_)? {
            let f = cx.get_v(p, "unconsume")?;
            cx.call(f, p, &[])?;
        }
        match parser::id_of(cx, h, p)? {
            Some(id) => parser::remove_id(cx, h, id)?,
            // (a parser of the program)
            None => {
                let f = cx.get_v(p, "remove")?;
                cx.call(f, p, &[])?;
            }
        }
        clean_parser(cx, h, p)?;
        let pool = h.item(cx, It::Parsers);
        if pool_put(cx, h, pool, p)? {
            // (a program can have its own `free`: it hears then that the parser waits in the pool)
            let f = cx.get_v(p, "free")?;
            if cx.runs_host(f, parser::free) {
                parser::end_scope(cx, h, p)?;
            } else {
                cx.call(f, p, &[])?;
            }
        } else {
            // The call that runs this can stand on the parser: it closes in the next turn.
            let k = keep_of(cx, h)?;
            let data = keep::timers(cx, k)?;
            let later = cx.new_builtin_closure(timers::set_immediate, "", 2, data);
            let close = h.item(cx, It::CloseParser);
            cx.call(later, Local::undefined(), &[close, p])?;
        }
    }
    for owner in [req, socket] {
        if cx.to_boolean(owner) {
            put(cx, h, owner, Nm::Parser, Local::null())?;
        }
    }
    Ok(())
}

fn free_parser_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    free_parser(cx, h, args.get(0), args.get(1), args.get(2))?;
    Ok(Local::undefined())
}

fn close_parser_steps<'s>(
    cx: &mut Cx<'s>,
    _h: H<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let p = args.get(0);
    let f = cx.get_v(p, "close")?;
    cx.call(f, p, &[])?;
    Ok(Local::undefined())
}

/// `http.setMaxIdleHTTPParsers(max)`.
pub(super) fn set_max_idle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let limits = (1.0, 9_007_199_254_740_991.0);
    validate::integer(cx, args.get(0), "max".into(), limits)?;
    let pool = h.item(cx, It::Parsers);
    put(cx, h, pool, Nm::Max, args.get(0))?;
    Ok(Local::undefined())
}

// ---- the events of a parser ---------------------------------------------------------------------------------

/// The names and the values that a parser gives out at once.
const MOST_TEXTS: usize = 64;

/// `parserOnHeaders(headers, url)`.
pub(super) fn on_headers<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    p: Local<'s>,
    headers: Local<'s>,
    url: Local<'s>,
) -> JsResult<()> {
    let kept = at(cx, h, p, Nm::Headers_)?;
    let length = |cx: &mut Cx<'s>, v: Local<'s>| match cx.array_length(v) {
        Some(n) => Ok(n as f64),
        None => {
            let n = cx.get_v(v, "length")?;
            cx.to_number(n)
        }
    };
    let (have, new) = (length(cx, kept)?, length(cx, headers)?);
    let most = number_at(cx, h, p, Nm::MaxHeaderPairs)?;
    let room = most - have;
    let n = if most <= 0.0 || room >= new {
        new
    } else {
        room.max(0.0)
    };
    // `this._headers.push(...headers)`
    let mut all = [Local::undefined(); MOST_TEXTS];
    let count = cx.dense_items(headers, 0, &mut all);
    if n > 0.0 && count as f64 >= n {
        let list = all.get(..n as usize).unwrap_or_default();
        send(cx, h, kept, Nm::Push, list)?;
    } else if let Some(from) = headers.as_object() {
        // (a list of the program, or a long one)
        for i in 0..n as u64 {
            let v = cx.get_index(from, i)?;
            send(cx, h, kept, Nm::Push, &[v])?;
        }
    }
    let have = at(cx, h, p, Nm::Url_)?;
    let (have, more) = (cx.to_string(have)?, cx.to_string(url)?);
    let both = cx.string_concat(have, more)?;
    put(cx, h, p, Nm::Url_, both)
}

fn parser_on_headers_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    on_headers(cx, h, this, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

/// `parserOnHeadersComplete(..)`: makes the message and gives it to `parser.onIncoming`, whose answer is that of the
/// parser: 0; 1: the message has no body; 2: the rest is of another protocol.
pub(super) fn on_headers_complete<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    p: Local<'s>,
    head: &parser::HeadParts<'s>,
) -> JsResult<Local<'s>> {
    let (major, minor) = head.version;
    let number = |n: Option<i32>| n.map_or(Local::undefined(), Local::int32);
    let method = match head.method {
        Some(m) => {
            let name = METHODS.get(usize::from(m)).copied().unwrap_or_default();
            Some(cx.key(name).value())
        }
        None => None,
    };
    let head = NewMessage {
        major: Local::int32(major.into()),
        minor: Local::int32(minor.into()),
        headers: head.headers,
        method,
        url: head.url,
        status: number(head.status.map(i32::from)),
        message: head.message,
        upgrade: Local::boolean(head.is_upgrade),
        stays: Local::boolean(head.stays),
    };
    start_message(cx, h, p, head)
}

/// The arguments of `parserOnHeadersComplete`, with the name of the method.
struct NewMessage<'s> {
    major: Local<'s>,
    minor: Local<'s>,
    headers: Local<'s>,
    /// `None`: the method was no number (a response).
    method: Option<Local<'s>>,
    url: Local<'s>,
    status: Local<'s>,
    message: Local<'s>,
    upgrade: Local<'s>,
    stays: Local<'s>,
}

fn start_message<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    p: Local<'s>,
    head: NewMessage<'s>,
) -> JsResult<Local<'s>> {
    let socket = at(cx, h, p, Nm::Socket)?;
    let mut headers = head.headers;
    if headers.is_undefined() {
        headers = at(cx, h, p, Nm::Headers_)?;
        let list = cx.new_array();
        put(cx, h, p, Nm::Headers_, list)?;
    }
    let mut url = head.url;
    if url.is_undefined() {
        url = at(cx, h, p, Nm::Url_)?;
        let empty = h.key(cx, Nm::Empty)?.value();
        put(cx, h, p, Nm::Url_, empty)?;
    }
    let server = at_if(cx, h, socket, Nm::Server)?;
    let class = at_if(cx, h, server, It::KIncomingMessage)?;
    let class = if cx.to_boolean(class) {
        class
    } else {
        h.item(cx, It::Incoming)
    };
    let message: Local<'s> = cx.construct(class, &[socket], class)?.into();
    put(cx, h, p, Nm::Incoming, message)?;
    put(cx, h, message, Nm::VersionMajor, head.major)?;
    put(cx, h, message, Nm::VersionMinor, head.minor)?;
    let version = match (head.major.as_int32(), head.minor.as_int32()) {
        (Some(1), Some(1)) => cx.key("1.1").value(),
        (Some(1), Some(0)) => cx.key("1.0").value(),
        _ => {
            let (a, b) = (cx.to_string(head.major)?, cx.to_string(head.minor)?);
            let dot = cx.new_string(".")?;
            cx.concat_all(&[a, dot, b])?.into()
        }
    };
    put(cx, h, message, Nm::Version, version)?;
    let mut join = at_if(cx, h, server, Nm::JoinDuplicateHeaders)?;
    if !cx.to_boolean(join) {
        join = at(cx, h, p, Nm::JoinDuplicateHeaders)?;
    }
    put(cx, h, message, Nm::JoinDuplicateHeaders, join)?;
    put(cx, h, message, Nm::Url, url)?;
    put(cx, h, message, Nm::Upgrade, head.upgrade)?;

    let mut n = match cx.array_length(headers) {
        Some(n) => n as f64,
        None => {
            let n = cx.get_v(headers, "length")?;
            cx.to_number(n)?
        }
    };
    let most = number_at(cx, h, p, Nm::MaxHeaderPairs)?;
    if most > 0.0 {
        n = n.min(most);
    }
    let add = at(cx, h, message, Nm::AddHeaderLines_)?;
    if cx.runs_host(add, incoming::add_header_lines) {
        incoming::add_lines(cx, h, message, headers, n)?;
    } else {
        let args = [headers, Local::number(n)];
        send_to(cx, add, message, Nm::AddHeaderLines_, &args)?;
    }
    match head.method {
        Some(method) => put(cx, h, message, Nm::Method, method)?,
        None => {
            put(cx, h, message, Nm::StatusCode, head.status)?;
            put(cx, h, message, Nm::StatusMessage, head.message)?;
        }
    }
    send(cx, h, p, Nm::OnIncoming, &[message, head.stays])
}

fn parser_on_headers_complete_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let method = match args.get(3).as_number() {
        Some(n) => {
            let name = METHODS.get(n as usize).copied();
            Some(name.map_or(Local::undefined(), |name| cx.key(name).value()))
        }
        None => None,
    };
    let head = NewMessage {
        major: args.get(0),
        minor: args.get(1),
        headers: args.get(2),
        method,
        url: args.get(4),
        status: args.get(5),
        message: args.get(6),
        upgrade: args.get(7),
        stays: args.get(8),
    };
    start_message(cx, h, this, head)
}

/// `parserOnBody(buffer)`.
pub(super) fn on_body<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    p: Local<'s>,
    part: Local<'s>,
) -> JsResult<()> {
    let stream = at(cx, h, p, Nm::Incoming)?;
    if stream.is_null() || is_on(cx, h, stream, It::KSkipPending)? {
        return Ok(());
    }
    if !is_on(cx, h, stream, Nm::Dumped_)? {
        let more = send(cx, h, stream, Nm::Push, &[part])?;
        if !cx.to_boolean(more) {
            let socket = at(cx, h, p, Nm::Socket)?;
            incoming::stop(cx, h, socket)?;
        }
    }
    Ok(())
}

fn parser_on_body_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    on_body(cx, h, this, args.get(0))?;
    Ok(Local::undefined())
}

/// `parserOnMessageComplete()`.
pub(super) fn on_message_complete<'s>(cx: &mut Cx<'s>, h: H<'s>, p: Local<'s>) -> JsResult<()> {
    let stream = at(cx, h, p, Nm::Incoming)?;
    if !stream.is_null() && !is_on(cx, h, stream, It::KSkipPending)? {
        put(cx, h, stream, Nm::Complete, Local::boolean(true))?;
        let headers = at(cx, h, p, Nm::Headers_)?;
        let n = cx.get_v(headers, "length")?;
        if cx.to_boolean(n) {
            send(cx, h, stream, Nm::AddHeaderLines_, &[headers, n])?;
            let list = cx.new_array();
            put(cx, h, p, Nm::Headers_, list)?;
            let empty = h.key(cx, Nm::Empty)?.value();
            put(cx, h, p, Nm::Url_, empty)?;
        }
        send(cx, h, stream, Nm::Push, &[Local::null()])?;
    }
    let socket = at(cx, h, p, Nm::Socket)?;
    incoming::start(cx, h, socket)
}

fn parser_on_message_complete_steps<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    on_message_complete(cx, h, this)?;
    Ok(Local::undefined())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_with_no_wide_unit_has_bytes() {
        let units = |t: &str| t.encode_utf16().collect::<Vec<_>>();
        assert_eq!(narrow(&units("Date")).as_deref(), Some(&b"Date"[..]));
        assert_eq!(narrow(&[0xff, 0]).as_deref(), Some(&[0xff, 0][..]));
        assert_eq!(narrow(&units("Date\u{100}")), None);
    }

    #[test]
    fn a_word_stands_between_two_edges() {
        let has = |t: &[u8], w: &[u8]| find_word(t.len(), |i| t.get(i).copied(), w);
        for t in [
            &b"close"[..],
            b"Close",
            b"a, CLOSE",
            b"close;x",
            b"x-close-y",
            b"xclose close",
        ] {
            assert!(has(t, b"close"), "{t:?}");
        }
        for t in [
            &b""[..],
            b"clos",
            b"xclose",
            b"closed",
            b"_close",
            b"close_",
            b"close1",
        ] {
            assert!(!has(t, b"close"), "{t:?}");
        }
    }

    #[test]
    fn each_name_of_node_has_its_kind() {
        assert_eq!(Field::of(b"set-cookie"), Field::List);
        assert_eq!(Field::of(b"cookie"), Field::Cookie);
        assert_eq!(Field::of(b"content-length"), Field::Once);
        assert_eq!(Field::of(b"date"), Field::Joined);
        for f in [Field::Joined, Field::List, Field::Cookie, Field::Once] {
            assert_eq!(Field::from_number(f.number()), f);
        }
    }
}

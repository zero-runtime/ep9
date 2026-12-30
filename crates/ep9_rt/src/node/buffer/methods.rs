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
// Ported for ep9 from Node.js lib/buffer.js (v24.22.1).

//! The methods of `Buffer.prototype` (a port of node v24.22.1's `lib/buffer.js`, MIT; each function names
//! the lines that it follows).
//!
//! ```text
//!  a call ─► the usual arguments (a Uint8Array, places that are int32) ─► done, no JS can run
//!        └─► else node's steps, in node's order: conversions run code of the program
//!                                       then ViewBytes::of(this): the bytes that the view has NOW
//! ```
//!
//! | Rule | |
//! |---|---|
//! | `this.length` | is read as a property where node reads the property, and from the view itself where node calls the getter of `%TypedArray%.prototype` (then another receiver is a TypeError) |
//! | A member that a program can replace | `this.subarray` of `slice`; `byteLength` in `copy` and `write`, `buffer` and `byteOffset` in `subarray` ([`ep9_vm::Cx::have_plain_view_members`]) |

use std::cmp::Ordering;

use ep9_vm::{Args, Cx, HostForm, HostKey, HostTable, JsObject, JsResult, JsStr, Local, PropAttrs};

use super::binding;
use super::check::{self, old_kind};
use super::class::{Lib, is_instance, new_fast};
use super::codec::{self, Enc};
use super::numbers::{numeric, plus};
use super::search::{self, Finder};
use super::{
    CTOR, FILL, MEMORY, OFFSET, PROTO, SET, SHOWN, SUBARRAY, SUBARRAY_FN, UINT8, ViewBytes,
    copy_span, front_enc, place, text_of, view, with_text,
};
use crate::node::{errors, inspect, process, util};

old_kind! {
    copy_fn => copy;
    to_string_fn => to_string;
    equals_fn => equals;
    inspect_fn => inspect_buffer;
    compare_fn => compare;
    index_of_fn => index_of;
    last_index_of_fn => last_index_of;
    includes_fn => includes;
    fill_fn => fill;
    write_fn => write;
    to_json_fn => to_json;
    subarray_fn => subarray;
    slice_fn => slice;
    swap16_fn => swap16;
    swap32_fn => swap32;
    swap64_fn => swap64;
}

pub(super) fn table(t: &mut HostTable) {
    t.file("node:buffer");
    let all = PropAttrs::ALL;
    // (node defines the 2 with no other attribute)
    let fixed = PropAttrs {
        enumerable: true,
        ..PropAttrs::NONE
    };
    t.getter("parent", parent)
        .attrs(fixed)
        .named("get")
        .short_getter_gc::<Parent>();
    t.getter("offset", offset)
        .attrs(fixed)
        .named("get")
        .short_getter_gc::<Offset>();
    t.method("copy", 4, copy_fn)
        .attrs(all)
        .constructs()
        .short::<CopyAll>(1);
    t.method("toString", 3, to_string_fn)
        .attrs(all)
        .constructs()
        .short::<ToText>(0);
    t.method("equals", 1, equals_fn)
        .attrs(all)
        .constructs()
        .short::<EqualsShort>(1);
    t.method("inspect", 2, inspect_fn).attrs(all).constructs();
    t.method("compare", 5, compare_fn)
        .attrs(all)
        .constructs()
        .short::<CompareShort>(1);
    t.method("indexOf", 4, index_of_fn)
        .attrs(all)
        .constructs()
        .short::<IndexOfShort>(1);
    t.method("lastIndexOf", 4, last_index_of_fn)
        .attrs(all)
        .constructs();
    t.method("includes", 4, includes_fn)
        .attrs(all)
        .constructs()
        .short::<IncludesShort>(1);
    t.method("fill", 4, fill_fn).attrs(all).constructs();
    t.method("write", 4, write_fn)
        .attrs(all)
        .constructs()
        .short::<WriteText>(1);
    t.method("toJSON", 0, to_json_fn).attrs(all).constructs();
    t.method("subarray", 2, subarray_fn).attrs(all).constructs();
    t.method("slice", 2, slice_fn).attrs(all).constructs();
    t.method("swap16", 0, swap16_fn).attrs(all).constructs();
    t.method("swap32", 0, swap32_fn).attrs(all).constructs();
    t.method("swap64", 0, swap64_fn).attrs(all).constructs();
    t.same("toLocaleString", "toString").attrs(all);
    t.same(HostKey::For("nodejs.util.inspect.custom"), "inspect")
        .attrs(all);
}

// ---- the receiver --------------------------------------------------------------------------------

/// The TypeError of the getter `name` of `%TypedArray%.prototype` for a receiver that is no TypedArray.
#[cold]
#[inline(never)]
fn incompatible<'s>(cx: &mut Cx<'s>, name: &str, v: Local<'s>) -> ep9_vm::Throw {
    let shown = cx.shown(v);
    cx.throw_type_error(&format!(
        "Method get TypedArray.prototype.{name} called on incompatible receiver {shown}"
    ))
}

/// The getter `length` of `%TypedArray%.prototype` for `v`.
#[inline]
fn length_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<u64> {
    if cx.typed_array_element(v).is_none() {
        return Err(incompatible(cx, "length", v));
    }
    Ok(cx.typed_array_length(v)?.unwrap_or(0))
}

/// The getter `byteLength` of `%TypedArray%.prototype` for `v`.
#[inline]
pub(super) fn byte_length_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<u64> {
    if cx.typed_array_element(v).is_none() {
        return Err(incompatible(cx, "byteLength", v));
    }
    Ok(ViewBytes::of(cx, v)?.len)
}

/// `get parent()` with no host frame for plain Buffer views.
struct Parent;

impl HostForm for Parent {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let ctor = cx.dense_element(data.as_object()?, CTOR)?;
        if !cx.known_instance(this, ctor)? {
            return Some(Local::undefined());
        }
        if cx.typed_array_element(this).is_none() || !cx.have_plain_view_members([this]) {
            return None;
        }
        cx.typed_array_buffer(this).ok().map(Into::into)
    }
}

/// `get offset()` with no host frame for plain Buffer views.
struct Offset;

impl HostForm for Offset {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let ctor = cx.dense_element(data.as_object()?, CTOR)?;
        if !cx.known_instance(this, ctor)? {
            return Some(Local::undefined());
        }
        if cx.typed_array_element(this).is_none() || !cx.have_plain_view_members([this]) {
            return None;
        }
        let off = if cx.typed_array_length(this).ok()?.is_some() {
            cx.typed_array_byte_offset(this).ok()?
        } else {
            0
        };
        Some(Local::number(off as f64))
    }
}

/// `get parent()` (lib/buffer.js 890).
fn parent<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    of_instance(cx, this, &args, MEMORY)
}

/// `get offset()` (lib/buffer.js 899).
fn offset<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    of_instance(cx, this, &args, OFFSET)
}

fn of_instance<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    key: u64,
) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, args);
    if is_instance(cx, lib, this)? {
        return lib.read(cx, this, key);
    }
    Ok(Local::undefined())
}

// ---- copy ----------------------------------------------------------------------------------------

/// `buf.copy(target, targetStart, sourceStart, sourceEnd)` (lib/buffer.js 238-296 and 909).
fn copy<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let one = |v: Local<'_>, none: u64| match v.as_int32() {
        Some(n) => u64::try_from(n).ok(),
        None => v.is_undefined().then_some(none),
    };
    if let Some(to) = one(args.get(1), 0)
        && let Some(from) = one(args.get(2), 0)
        && let Some(end) = one(args.get(3), u64::MAX)
        && let Some(n) = quick_copy(cx, this, args.get(0), [to, from, end])
    {
        return Ok(n);
    }
    let lib = Lib::of(cx, &args);
    copy_steps(cx, lib, this, &args)
}

/// `Number.isInteger(v) ? v : toInteger(v, 0)` (lib/buffer.js 228), or `none` for undefined.
fn integer<'s>(cx: &mut Cx<'s>, v: Local<'s>, none: f64) -> JsResult<f64> {
    if v.is_undefined() {
        return Ok(none);
    }
    if let Some(n) = v.as_number().filter(|n| n.is_finite() && n.trunc() == *n) {
        return Ok(n);
    }
    let n = cx.to_number(v)?;
    let safe = super::MAX_LENGTH;
    Ok(if (-safe..=safe).contains(&n) {
        n.floor()
    } else {
        0.0
    })
}

/// Copies the bytes `from..end` of the Uint8Array `source` that fit to `target` from `to` on, if both have the
/// lengths of the engine: no step of node could throw or run code of the program. `None`: nothing is done.
#[inline(always)]
fn quick_copy<'s>(
    cx: &mut Cx<'s>,
    source: Local<'s>,
    target: Local<'s>,
    [to, from, end]: [u64; 3],
) -> Option<Local<'s>> {
    let is_uint8 = |v| cx.typed_array_element(v) == Some(UINT8);
    if !is_uint8(source) || !is_uint8(target) || !cx.have_plain_view_members([source, target]) {
        return None;
    }
    // (a TypedArray: no error)
    let have = cx.typed_array_length(source).ok()??;
    let room = cx.typed_array_length(target).ok()??;
    if from > have {
        return None;
    }
    let n = (end.min(have).saturating_sub(from)).min(room.saturating_sub(to));
    if n == 0 || cx.typed_move(target, to, source, from, n) {
        return Some(count(n));
    }
    // (shared memory)
    let source = ViewBytes::quick(cx, source)?.part(from, end);
    let target = ViewBytes::quick(cx, target)?.part(to, u64::MAX);
    copy_span(cx, source, target).ok().map(count)
}

/// A count of bytes.
#[inline(always)]
fn count<'s>(n: u64) -> Local<'s> {
    i32::try_from(n).map_or_else(|_| Local::number(n as f64), Local::int32)
}

/// `buf.copy(target)` with no host frame: two Buffers with the lengths of the engine.
struct CopyAll;

impl HostForm for CopyAll {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        target: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        quick_copy(cx, this, target, [0, 0, u64::MAX])
    }
}

/// `v.byteLength`: each read is one of node's.
fn byte_length<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    cx.get_v(v, "byteLength")
}

/// node's `copyImpl` and `_copyActual`. A program can have replaced `byteLength`, so the lengths are values of JS
/// (NaN compares with nothing), and only the bytes that both views have are copied.
#[inline(never)]
fn copy_steps<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    source: Local<'s>,
    args: &Args<'s>,
) -> JsResult<Local<'s>> {
    let target = args.get(0);
    for (name, v) in [("source", source), ("target", target)] {
        if !process::is_view(cx, v) {
            return Err(check::invalid_type(cx, name, &["Buffer", "Uint8Array"], v));
        }
    }
    let to = integer(cx, args.get(1), 0.0)?;
    if to < 0.0 {
        let to = Local::number(to);
        return Err(check::out_of_range(cx, "targetStart", ">= 0", to));
    }
    let from = integer(cx, args.get(2), 0.0)?;
    if !args.get(2).is_undefined() {
        let is_out = from < 0.0 || {
            let have = byte_length(cx, source)?;
            from > check::compared(cx, have)?
        };
        if is_out {
            let most = byte_length(cx, source)?;
            let range = format!(">= 0 && <= {}", cx.to_rust_string(most)?);
            let from = Local::number(from);
            return Err(check::out_of_range(cx, "sourceStart", &range, from));
        }
    }
    let mut end = if args.get(3).is_undefined() {
        byte_length(cx, source)?
    } else {
        let end = Local::number(integer(cx, args.get(3), 0.0)?);
        if end.as_number() < Some(0.0) {
            return Err(check::out_of_range(cx, "sourceEnd", ">= 0", end));
        }
        end
    };
    let room = byte_length(cx, target)?;
    if to >= check::compared(cx, room)? || from >= check::compared(cx, end)? {
        return Ok(Local::int32(0));
    }
    // `sourceEnd - sourceStart > target.byteLength - targetStart`
    let wanted = numeric(cx, end)? - from;
    let room = byte_length(cx, target)?;
    if wanted > numeric(cx, room)? - to {
        let room = byte_length(cx, target)?;
        let sum = plus(cx, Local::number(from), room)?;
        end = Local::number(numeric(cx, sum)? - to);
    }
    let mut n = numeric(cx, end)? - from;
    let have = byte_length(cx, source)?;
    let have = numeric(cx, have)? - from;
    if n > have {
        n = have;
    }
    if n <= 0.0 {
        return Ok(Local::int32(0));
    }
    if from == 0.0 && n == have && cx.typed_array_element(target) == Some(UINT8) {
        // (it converts the elements of another TypedArray, and copies all of them)
        let set = lib.slot(cx, SET)?;
        cx.call(set, target, &[source, Local::number(to)])?;
        return Ok(Local::number(n));
    }
    let source = ViewBytes::of(cx, source)?;
    let target = ViewBytes::of(cx, target)?;
    let from = from as u64;
    let source = source.part(from, from.saturating_add(n as u64));
    copy_span(cx, source, target.part(to as u64, u64::MAX))?;
    Ok(Local::number(n))
}

// ---- texts ---------------------------------------------------------------------------------------

/// `buf.toString(encoding, start, end)` (lib/buffer.js 918-948).
fn to_string<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    if let Some(span) = ViewBytes::of_uint8(cx, this)?
        && (!args.is_empty() || cx.have_plain_view_members([this]))
        && let Some((start, end)) = whole_range(args.get(1), args.get(2))
        && let Some(enc) = front_enc(cx, args.get(0))?
    {
        return text_of(cx, span.part(start, end), enc);
    }
    if args.is_empty() {
        // `utf8Slice(this, 0, this.length)`
        let end = cx.get_v(this, "length")?;
        return binding::slice(cx, this, [Local::int32(0), end], Enc::Utf8);
    }
    let len = length_of(cx, this)? as f64;
    let nothing = |cx: &mut Cx<'s>| Ok(cx.new_string("")?.into());
    let (start, end) = (args.get(1), args.get(2));
    let from = if check::compared(cx, start)? <= 0.0 {
        0.0
    } else if check::compared(cx, start)? >= len {
        return nothing(cx);
    } else {
        check::trunc(cx, start)?.max(0.0)
    };
    let to = if end.is_undefined() || check::compared(cx, end)? > len {
        len
    } else {
        check::trunc(cx, end)?.max(0.0)
    };
    if to <= from {
        return nothing(cx);
    }
    let enc = match args.get(0) {
        name if name.is_undefined() => Enc::Utf8,
        name => check::known_encoding(cx, name)?,
    };
    // (a conversion can have made the view shorter: then it throws)
    binding::slice(cx, this, [from, to].map(Local::number), enc)
}

/// The most bytes that a form reads or writes: far below the limit of a string, so it has no error.
const SHORT: u64 = 1 << 16;

/// `buf.toString()` with no host frame: a Buffer with the length of the engine.
struct ToText;

impl HostForm for ToText {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        _a: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let span = ViewBytes::quick(cx, this)?;
        if span.len > SHORT || !cx.have_plain_view_members([this]) {
            return None;
        }
        text_of(cx, span, Enc::Utf8).ok()
    }
}

/// The range of 2 arguments that are undefined or an int32: below 0 is 0; undefined is the start
/// and the end.
fn whole_range(start: Local<'_>, end: Local<'_>) -> Option<(u64, u64)> {
    let one = |v: Local<'_>, none: u64| match v.as_int32() {
        Some(n) => Some(u64::try_from(n).unwrap_or(0)),
        None => v.is_undefined().then_some(none),
    };
    Some((one(start, 0)?, one(end, u64::MAX)?))
}

/// `buf.write(string, offset, length, encoding)` (lib/buffer.js 1214-1253).
fn write<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    if let Some(part) = usual_write(cx, this, &args)?
        && let Some(s) = args.get(0).as_string()
        && let Some(enc) = front_enc(cx, usual_write_enc(&args))?
        && (!enc.is_checked() || cx.have_plain_view_members([this]))
    {
        return write_text(cx, part, s, enc);
    }
    let len = length_of(cx, this)? as f64;
    let (offset, length) = (args.get(1), args.get(2));
    let (from, room, enc) = if offset.is_undefined() {
        (0.0, len, Enc::Utf8)
    } else {
        let (from, room, name) = if length.is_undefined() && offset.is_string() {
            (0.0, len, offset)
        } else {
            let from = check::whole(cx, offset, "offset", len)?;
            let rest = len - from;
            if length.is_undefined() {
                (from, rest, args.get(3))
            } else if length.is_string() {
                (from, rest, length)
            } else {
                let n = check::whole(cx, length, "length", len)?;
                (from, n.min(rest), args.get(3))
            }
        };
        let enc = if cx.to_boolean(name) {
            check::known_encoding(cx, name)?
        } else {
            Enc::Utf8
        };
        (from, room, enc)
    };
    let mut range = [from, room].map(Local::number);
    if enc.is_checked() {
        range = binding::checked(cx, this, range)?;
    }
    binding::put(cx, this, args.get(0), range, enc)
}

/// `buf.write(string)` with no host frame.
struct WriteText;

impl HostForm for WriteText {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        text: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let span = ViewBytes::quick(cx, this)?;
        let text = text.as_string()?;
        if cx.string_len(text) as u64 > SHORT || !cx.have_plain_view_members([this]) {
            return None;
        }
        write_text(cx, span, text, Enc::Utf8).ok()
    }
}

/// Writes the text `s` to the start of `part`: the count of bytes.
fn write_text<'s>(
    cx: &mut Cx<'s>,
    part: ViewBytes<'s>,
    s: Local<'s, ep9_vm::JsString>,
    enc: Enc,
) -> JsResult<Local<'s>> {
    let bytes = with_text(cx, s, |t| codec::encode(t, enc, part.room()))?;
    part.write(cx, &bytes)?;
    Ok(Local::number(bytes.len() as f64))
}

/// The encoding argument of a call that [`usual_write`] takes.
fn usual_write_enc<'s>(args: &Args<'s>) -> Local<'s> {
    let (a, b, c) = (args.get(1), args.get(2), args.get(3));
    if a.is_string() {
        a
    } else if b.is_string() {
        b
    } else {
        c
    }
}

/// The bytes that a call of `write` with a place in the buffer can write to: `(string)`,
/// `(string, encoding)`, `(string, offset)`, `(string, offset, encoding)`, `(string, offset, length)` and
/// `(string, offset, length, encoding)`. `None` for a call that needs node's checks.
fn usual_write<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<Option<ViewBytes<'s>>> {
    let Some(span) = ViewBytes::of_uint8(cx, this)? else {
        return Ok(None);
    };
    let (offset, length) = (args.get(1), args.get(2));
    if offset.is_undefined() {
        // node: `buf.write(string)`; it does not look at the other arguments.
        let alone = length.is_undefined() && args.get(3).is_undefined();
        return Ok(alone.then_some(span));
    }
    if offset.is_string() {
        return Ok(length.is_undefined().then_some(span));
    }
    let Some(from) = offset.as_int32().and_then(|n| u64::try_from(n).ok()) else {
        return Ok(None);
    };
    if from > span.len {
        return Ok(None);
    }
    if length.is_undefined() || length.is_string() {
        return Ok(Some(span.part(from, u64::MAX)));
    }
    match length.as_int32().and_then(|n| u64::try_from(n).ok()) {
        Some(n) if n <= span.len => Ok(Some(span.part(from, from + n))),
        _ => Ok(None),
    }
}

/// `buf[Symbol.for('nodejs.util.inspect.custom')](recurseTimes, ctx)` and `buf.inspect`
/// (lib/buffer.js 967-1006).
fn inspect_buffer<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let max = lib.slot(cx, SHOWN)?.as_number().unwrap_or(0.0);
    let len = lib.length(cx, this)?;
    // (`Math.min`: NaN for a receiver with no length, and then no byte is shown)
    let len = cx.to_number(len)?;
    let shown = if len.is_nan() { 0.0 } else { max.min(len) };
    let len = lib.length(cx, this)?;
    let more = cx.to_number(len)? - max;
    let span = ViewBytes::of(cx, this)?;
    let part = span.part(0, shown as u64);
    // (node makes the hex text, then `replace` puts a space behind each byte)
    part.check_text(cx, Enc::Hex)?;
    if part.room().saturating_mul(3) > super::MAX_STRING {
        return Err(cx.throw_range_error("Invalid string length"));
    }
    let bytes = part.read(cx)?;
    let mut text = String::with_capacity(3 * bytes.len() + 32);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            text.push(' ');
        }
        for half in [b >> 4, b & 15] {
            text.push(char::from_digit(half.into(), 16).unwrap_or('0'));
        }
    }
    if more > 0.0 {
        let s = if more > 1.0 { "s" } else { "" };
        text.push_str(&format!(" ... {} more byte{s}", check::digits(cx, more)?));
    }
    let ctx = args.get(1);
    if cx.to_boolean(ctx)
        && let Some(shown) = own_shown(cx, this, ctx)?
    {
        let len = lib.length(cx, this)?;
        if len.as_number() != Some(0.0) {
            text.push_str(", ");
        }
        text.push_str(&shown_text(cx, shown, ctx)?);
    }
    let name = match own_class_name(cx, this) {
        Ok(name) => name,
        // (node: "Ignore error and use default name")
        Err(t) => {
            cx.catch_exception(t)?;
            None
        }
    };
    let name = match name {
        Some(name) => cx.to_string(name)?,
        None => cx.new_string("Buffer")?,
    };
    let open = cx.new_string("<")?;
    let rest = cx.new_string(&format!(" {text}>"))?;
    Ok(cx.concat_all(&[open, name, rest])?.into())
}

/// `this.constructor.name`, if the constructor is a function with an own `name`.
fn own_class_name<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Option<Local<'s>>> {
    let class = cx.get_v(this, "constructor")?;
    match class.as_object() {
        Some(o) if cx.is_callable(class) && cx.has_own_property(o, "name")? => {
            cx.get(o, "name").map(Some)
        }
        _ => Ok(None),
    }
}

/// The most elements of a view whose own properties are looked for: the list of the keys of a longer one
/// needs more memory than the view (a gap to node).
const MOST_KEYS: u64 = 1 << 20;

/// An object with the own properties of a view that are not its indices, as `util.inspect` shows them; `None`
/// if it has none.
fn own_shown<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    ctx: Local<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let hidden = cx.get_v(ctx, "showHidden")?;
    let hidden = cx.to_boolean(hidden);
    let Some(view) = this.as_object() else {
        return Ok(None);
    };
    let items = match cx.typed_array_element(this) {
        Some(_) => cx.typed_array_length(this)?.unwrap_or(0),
        None => 0,
    };
    // (a part is made for a view with no property of its own)
    if items > MOST_KEYS || cx.typed_part(this, 0, 0).is_some() {
        return Ok(None);
    }
    let keys = cx.own_property_keys(view)?;
    let count = cx.array_length(keys).unwrap_or(0);
    let shown = cx.new_object_with_proto(Local::null());
    let mut any = false;
    for i in items..count {
        let key = cx.get_index(keys, i)?;
        let key = cx.to_property_key(key)?;
        let is_shown = hidden
            || cx
                .get_own_property(view, key)?
                .is_some_and(|d| d.enumerable == Some(true));
        if is_shown {
            any = true;
            let v = cx.get_v(this, key)?;
            cx.put(shown, key, v)?;
        }
    }
    Ok(any.then_some(shown))
}

/// The inside of the braces of `util.inspect(shown, { ...ctx, breakLength: Infinity, compact: true })`.
fn shown_text<'s>(cx: &mut Cx<'s>, shown: Local<'s, JsObject>, ctx: Local<'s>) -> JsResult<String> {
    let options = cx.new_object();
    let from = cx.to_object(ctx)?;
    inspect::copy_data_properties(cx, options, from)?;
    let wide = Local::number(f64::INFINITY);
    cx.create_data_property_or_throw(options, "breakLength", wide)?;
    cx.create_data_property_or_throw(options, "compact", Local::boolean(true))?;
    let f = cx.new_builtin_closure(util::util_inspect, "inspect", 2, Local::undefined());
    let text = cx.call(f, Local::undefined(), &[shown.into(), options.into()])?;
    let text = cx.to_rust_string(text)?;
    // (behind '[Object: null prototype] {', and with no ' }')
    let end = text.len().saturating_sub(2);
    Ok(text.get(27..end).unwrap_or_default().to_owned())
}

/// `buf.toJSON()` (lib/buffer.js 1255-1264).
fn to_json<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let len = length_of(cx, this)?;
    if len > u64::from(u32::MAX) {
        return Err(cx.throw_range_error("Invalid array length"));
    }
    // (an index behind the record: no prototype of an Array has a member for an index)
    let lib = Lib::of(cx, &args);
    let record = lib.record.as_object();
    let behind = record.and_then(|r| cx.dense_slot(r, super::SLOTS as u64));
    let is_usual = matches!(behind, Some(None));
    let copy = if is_usual {
        cx.typed_to_array(this)
    } else {
        None
    };
    let data = match copy {
        Some(data) => data,
        None if !is_usual => {
            // `data[i] = this[i]`: a setter of the program can run.
            let data = cx.new_array_of_length(len as u32);
            for i in 0..len {
                let v = cx.typed_element(this, i);
                cx.set_index(data, i, v, true)?;
                if i % 1024 == 1023 {
                    cx.typed_poll(1024)?;
                }
            }
            data
        }
        None => {
            let mut list = cx.late_array(len);
            for i in 0..len {
                let v = cx.typed_element(this, i);
                cx.put_late(&mut list, i, v)?;
                if i % 1024 == 1023 {
                    cx.typed_poll(1024)?;
                }
            }
            cx.end_late_array(list, len)
        }
    };
    let kind = cx.new_string("Buffer")?;
    let out = cx.new_object();
    cx.create_data_property_or_throw(out, "type", kind)?;
    cx.create_data_property_or_throw(out, "data", data)?;
    Ok(out.into())
}

// ---- compare -------------------------------------------------------------------------------------

/// The bytes that one step of a shared-buffer compare or search copies.
const RUN: u64 = 1 << 14;
/// The bytes of the small stack buffer for short compares.
const FIRST: usize = 128;
/// The bytes of the stack chunk for larger non-shared compares (zero heap allocation).
const COMPARE_CHUNK: usize = 4096;

/// Compares `both` bytes of two distinct non-shared ArrayBuffers in 4 KiB stack chunks (zero
/// heap allocation), short-circuiting on the first differing chunk (`bcmp` then `memcmp`).
#[inline(never)]
fn order_chunks<'s>(
    cx: &mut Cx<'s>,
    a: ViewBytes<'s>,
    b: ViewBytes<'s>,
    both: u64,
) -> JsResult<Ordering> {
    let mut chunk = [0u8; COMPARE_CHUNK];
    let mut at = 0u64;
    while at < both {
        let n = (both - at).min(COMPARE_CHUNK as u64);
        let dst = chunk.get_mut(..n as usize).unwrap_or_default();
        cx.fill_buffer_bytes(a.buffer, a.offset + at, n, |bytes| {
            dst.copy_from_slice(bytes);
        })?;
        let ord = cx.fill_buffer_bytes(b.buffer, b.offset + at, n, |bytes| {
            if *dst == *bytes {
                Ordering::Equal
            } else {
                (*dst).cmp(bytes)
            }
        })?;
        if !ord.is_eq() {
            return Ok(ord);
        }
        at += n;
    }
    Ok(Ordering::Equal)
}

/// memcmp, then the lengths. Runs no JS.
pub(super) fn order<'s>(cx: &mut Cx<'s>, a: ViewBytes<'s>, b: ViewBytes<'s>) -> JsResult<Ordering> {
    let both = a.len.min(b.len);
    let lengths = a.len.cmp(&b.len);
    if both == 0 {
        return Ok(lengths);
    }
    if cx.is_shared_array_buffer(a.buffer) || cx.is_shared_array_buffer(b.buffer) {
        // (another thread can use the bytes: copies of both)
        let mut at = 0;
        while at < both {
            let x = a.part(at, at + RUN.min(both - at)).read(cx)?;
            let y = b.part(at, at + RUN.min(both - at)).read(cx)?;
            if x != y {
                return Ok(x.cmp(&y));
            }
            at += RUN;
        }
        return Ok(lengths);
    }
    // Same backing ArrayBuffer: single zero-copy borrow (or O(1) when offsets match).
    if a.buffer.is_same_bits(&b.buffer) {
        if a.offset == b.offset {
            return Ok(lengths);
        }
        let lo = a.offset.min(b.offset);
        let hi = (a.offset + both).max(b.offset + both);
        let a_off = (a.offset - lo) as usize;
        let b_off = (b.offset - lo) as usize;
        let len = both as usize;
        let found = cx.fill_buffer_bytes(a.buffer, lo, hi - lo, |bytes| {
            let xs = bytes.get(a_off..a_off + len).unwrap_or_default();
            let ys = bytes.get(b_off..b_off + len).unwrap_or_default();
            if xs == ys {
                Ordering::Equal
            } else {
                xs.cmp(ys)
            }
        })?;
        return Ok(found.then(lengths));
    }
    if both <= FIRST as u64 {
        let mut first = [0u8; FIRST];
        let head = first.get_mut(..both as usize).unwrap_or_default();
        cx.fill_buffer_bytes(a.buffer, a.offset, both, |bytes| {
            head.copy_from_slice(bytes);
        })?;
        let found = cx.fill_buffer_bytes(b.buffer, b.offset, both, |bytes| {
            if *head == *bytes {
                Ordering::Equal
            } else {
                (*head).cmp(bytes)
            }
        })?;
        return Ok(found.then(lengths));
    }
    Ok(order_chunks(cx, a, b, both)?.then(lengths))
}

/// Zero-frame `buf.equals(other)` for two non-shared `Uint8Array` views up to `SHORT`.
struct EqualsShort;

impl HostForm for EqualsShort {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        other: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let b = ViewBytes::quick(cx, other)?;
        if this.is_same_bits(&other) {
            return Some(Local::boolean(true));
        }
        let a = ViewBytes::quick(cx, this)?;
        if a.len != b.len {
            return Some(Local::boolean(false));
        }
        if a.len > SHORT
            || cx.is_shared_array_buffer(a.buffer)
            || cx.is_shared_array_buffer(b.buffer)
        {
            return None;
        }
        match order(cx, a, b) {
            Ok(ord) => Some(Local::boolean(ord.is_eq())),
            Err(t) => {
                let _ = cx.catch_exception(t);
                None
            }
        }
    }
}

/// Shared zero-frame helper for 1-arg `buf.compare(target)` and `Buffer.compare(a, b)`.
#[inline]
pub(super) fn compare_short<'s>(
    cx: &mut Cx<'s>,
    a_val: Local<'s>,
    b_val: Local<'s>,
) -> Option<Local<'s>> {
    let a = ViewBytes::quick(cx, a_val)?;
    let b = ViewBytes::quick(cx, b_val)?;
    if a_val.is_same_bits(&b_val) {
        return Some(Local::int32(0));
    }
    if a.len.min(b.len) > SHORT
        || cx.is_shared_array_buffer(a.buffer)
        || cx.is_shared_array_buffer(b.buffer)
    {
        return None;
    }
    match order(cx, a, b) {
        Ok(ord) => Some(Local::int32(ord as i32)),
        Err(t) => {
            let _ = cx.catch_exception(t);
            None
        }
    }
}

/// Zero-frame `buf.compare(target)` (1 argument) for two non-shared `Uint8Array` views up to `SHORT`.
struct CompareShort;

impl HostForm for CompareShort {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        target: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        compare_short(cx, this, target)
    }
}

/// `buf.equals(otherBuffer)` (lib/buffer.js 950-963).
fn equals<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let other = args.get(0);
    let Some(b) = ViewBytes::of_uint8(cx, other)? else {
        let kinds = ["Buffer", "Uint8Array"];
        return Err(check::invalid_type(cx, "otherBuffer", &kinds, other));
    };
    if this.is_same_bits(&other) {
        return Ok(Local::boolean(true));
    }
    let a = match ViewBytes::of_uint8(cx, this)? {
        Some(a) => a,
        None => {
            byte_length_of(cx, this)?;
            ViewBytes::of(cx, this)?
        }
    };
    let same = a.len == b.len && order(cx, a, b)?.is_eq();
    Ok(Local::boolean(same))
}

/// `buf.compare(target, targetStart, targetEnd, sourceStart, sourceEnd)` (lib/buffer.js 1008-1048).
fn compare<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let target = args.get(0);
    check::uint8(cx, target, "target")?;
    if args.len() == 1 {
        let (a, b) = (ViewBytes::of(cx, this)?, ViewBytes::of(cx, target)?);
        return Ok(Local::int32(order(cx, a, b)? as i32));
    }
    let start = |cx: &mut Cx<'s>, i: usize, name: &str| match args.get(i) {
        v if v.is_undefined() => Ok(0.0),
        v => check::whole(cx, v, name, super::MAX_LENGTH),
    };
    let end = |cx: &mut Cx<'s>, i: usize, name: &str, of: Local<'s>| {
        let len = lib.length(cx, of)?;
        match args.get(i) {
            v if v.is_undefined() => cx.to_number(len),
            v => check::whole_to(cx, v, name, len),
        }
    };
    let target_start = start(cx, 1, "targetStart")?;
    let target_end = end(cx, 2, "targetEnd", target)?;
    let source_start = start(cx, 3, "sourceStart")?;
    let source_end = end(cx, 4, "sourceEnd", this)?;
    if source_start >= source_end {
        return Ok(Local::int32(if target_start >= target_end {
            0
        } else {
            -1
        }));
    }
    if target_start >= target_end {
        return Ok(Local::int32(1));
    }
    let a = ViewBytes::of(cx, this)?.part(source_start as u64, source_end as u64);
    let b = ViewBytes::of(cx, target)?.part(target_start as u64, target_end as u64);
    Ok(Local::int32(order(cx, a, b)? as i32))
}

// ---- search --------------------------------------------------------------------------------------

const STACK_NEEDLE: usize = 256;

/// Encodes `s` as UTF-8 into `out` without heap allocation if it fits; `None` if longer.
/// Lone surrogates encode as U+FFFD, matching `codec::encode(..., Enc::Utf8, ...)`.
#[inline]
fn encode_utf8_stack<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, ep9_vm::JsString>,
    out: &mut [u8; STACK_NEEDLE],
) -> Option<usize> {
    let units = cx.string_len(s);
    if units == 0 {
        return Some(0);
    }
    if units > STACK_NEEDLE {
        return None;
    }
    let flat = match cx.flatten(s) {
        Ok(f) => f,
        Err(t) => {
            let _ = cx.catch_exception(t);
            return None;
        }
    };
    match cx.json_units(flat) {
        JsStr::Latin1(bytes) => {
            if bytes.is_ascii() {
                let dst = out.get_mut(..bytes.len())?;
                dst.copy_from_slice(bytes);
                return Some(bytes.len());
            }
            let mut at = 0usize;
            for &b in bytes {
                if b < 0x80 {
                    *out.get_mut(at)? = b;
                    at += 1;
                } else {
                    *out.get_mut(at)? = 0xC0 | (b >> 6);
                    *out.get_mut(at + 1)? = 0x80 | (b & 0x3F);
                    at += 2;
                }
            }
            Some(at)
        }
        JsStr::Utf16(code_units) => {
            if code_units.len() > STACK_NEEDLE / 3 {
                return None;
            }
            let mut at = 0usize;
            for r in char::decode_utf16(code_units.iter().copied()) {
                let ch = r.unwrap_or(char::REPLACEMENT_CHARACTER);
                let dst = out.get_mut(at..)?;
                let encoded = ch.encode_utf8(dst);
                at += encoded.len();
            }
            Some(at)
        }
    }
}

/// Shared zero-frame helper for 1-arg `buf.indexOf(val)` and `buf.includes(val)`.
#[inline]
fn quick_search<'s>(cx: &mut Cx<'s>, this: Local<'s>, val: Local<'s>) -> Option<Option<u64>> {
    let span = ViewBytes::quick(cx, this)?;
    if span.len > SHORT
        || cx.is_shared_array_buffer(span.buffer)
        || !cx.have_plain_view_members([this])
    {
        return None;
    }
    let mut nbuf = [0u8; STACK_NEEDLE];
    let nlen = if let Some(s) = val.as_string() {
        encode_utf8_stack(cx, s, &mut nbuf)?
    } else if let Some(n) = val.as_int32() {
        nbuf[0] = (n as u32) as u8;
        1
    } else {
        let nspan = ViewBytes::quick(cx, val)?;
        if nspan.len == 0 {
            0
        } else if nspan.len > STACK_NEEDLE as u64 || cx.is_shared_array_buffer(nspan.buffer) {
            return None;
        } else {
            let len = nspan.len as usize;
            let dst = nbuf.get_mut(..len)?;
            if let Err(t) = cx.fill_buffer_bytes(nspan.buffer, nspan.offset, nspan.len, |bytes| {
                dst.copy_from_slice(bytes);
            }) {
                let _ = cx.catch_exception(t);
                return None;
            }
            len
        }
    };
    if nlen == 0 {
        return Some(Some(0));
    }
    if nlen as u64 > span.len {
        return Some(None);
    }
    let needle = nbuf.get(..nlen)?;
    let found = match cx.fill_buffer_bytes(span.buffer, span.offset, span.len, |hay| {
        search::find_bytes_fwd(hay, needle)
    }) {
        Ok(found) => found,
        Err(t) => {
            let _ = cx.catch_exception(t);
            return None;
        }
    };
    Some(found.map(|i| i as u64))
}

/// Zero-frame `buf.indexOf(val)` (1 argument).
struct IndexOfShort;

impl HostForm for IndexOfShort {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        val: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let at = quick_search(cx, this, val)?;
        Some(at.map_or(Local::int32(-1), |at| {
            i32::try_from(at).map_or_else(|_| Local::number(at as f64), Local::int32)
        }))
    }
}

/// Zero-frame `buf.includes(val)` (1 argument).
struct IncludesShort;

impl HostForm for IncludesShort {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        val: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let at = quick_search(cx, this, val)?;
        Some(Local::boolean(at.is_some()))
    }
}

/// `buf.indexOf(val, offset, end, encoding)` (lib/buffer.js 1103).
fn index_of<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let at = search(cx, this, &args, true)?;
    Ok(at.map_or(Local::int32(-1), |at| Local::number(at as f64)))
}

/// `buf.lastIndexOf(val, offset, end, encoding)` (lib/buffer.js 1113).
fn last_index_of<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let at = search(cx, this, &args, false)?;
    Ok(at.map_or(Local::int32(-1), |at| Local::number(at as f64)))
}

/// `buf.includes(val, offset, end, encoding)` (lib/buffer.js 1123).
fn includes<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    Ok(Local::boolean(search(cx, this, &args, true)?.is_some()))
}

/// node's `bidirectionalIndexOf` (lib/buffer.js 1058-1101) and its C++: the place of the bytes of `val` (a
/// string, a Uint8Array, or a number: its low byte) in the bytes before `end`. With the encoding utf16le the
/// search goes in steps of 2 bytes.
fn search<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    forward: bool,
) -> JsResult<Option<u64>> {
    let lib = Lib::of(cx, args);
    let (val, mut from, mut end, mut name) = (args.get(0), args.get(1), args.get(2), args.get(3));
    if end.is_string() {
        name = end;
        end = plain_or_prop_length(cx, lib, this)?;
    } else if end.is_undefined() {
        end = plain_or_prop_length(cx, lib, this)?;
    }
    if !process::is_view(cx, this) {
        let kinds = ["Buffer", "TypedArray", "DataView"];
        return Err(check::invalid_type(cx, "buffer", &kinds, this));
    }
    if from.is_string() {
        name = from;
        from = Local::undefined();
    } else if !from.is_undefined() {
        if check::compared(cx, from)? > f64::from(i32::MAX) {
            from = Local::int32(i32::MAX);
        } else if check::compared(cx, from)? < f64::from(i32::MIN) {
            from = Local::int32(i32::MIN);
        }
    }
    let mut offset = cx.to_number(from)?;
    if offset.is_nan() {
        offset = 0.0;
        if !forward {
            let mut len = plain_or_prop_length(cx, lib, this)?;
            if !cx.to_boolean(len) {
                len = cx.get_v(this, "byteLength")?;
            }
            offset = cx.to_number(len)?;
        }
    }
    let number = val.as_number();
    let mut enc = Enc::Utf8;
    let mut stack = [0u8; STACK_NEEDLE];
    let mut heap: Vec<u8> = Vec::new();
    let stack_len: Option<usize> = if number.is_some() {
        // (ToUint32, then its low byte)
        stack[0] = cx.to_uint32(val)? as u8;
        Some(1)
    } else {
        if !name.is_undefined() {
            match check::encoding_ops(cx, name)? {
                Some(known) => enc = known,
                None if val.is_string() => {
                    return Err(check::unknown_encoding(cx, name));
                }
                None => {}
            }
        }
        if let Some(s) = val.as_string() {
            if enc == Enc::Utf8 {
                if let Some(len) = encode_utf8_stack(cx, s, &mut stack) {
                    Some(len)
                } else {
                    heap = with_text(cx, s, |t| codec::encode(t, enc, usize::MAX))?;
                    None
                }
            } else {
                heap = with_text(cx, s, |t| codec::encode(t, enc, usize::MAX))?;
                None
            }
        } else if let Some(span) = ViewBytes::of_uint8(cx, val)? {
            if span.len <= STACK_NEEDLE as u64 && !cx.is_shared_array_buffer(span.buffer) {
                let len = span.len as usize;
                let dst = stack.get_mut(..len).unwrap_or_default();
                cx.fill_buffer_bytes(span.buffer, span.offset, span.len, |bytes| {
                    dst.copy_from_slice(bytes);
                })?;
                Some(len)
            } else {
                heap = span.read(cx)?;
                None
            }
        } else {
            let kinds = ["number", "string", "Buffer", "Uint8Array"];
            return Err(check::invalid_type(cx, "value", &kinds, val));
        }
    };
    let needle: &[u8] = match stack_len {
        Some(len) => stack.get(..len).unwrap_or_default(),
        None => &heap,
    };
    let whole = ViewBytes::of(cx, this)?;
    let hay = whole.part(0, place(end));
    let (len, size) = (hay.len as i64, needle.len() as i64);
    // (a place from the end counts from the end of the view, not from `end`)
    let Some(start) = search_start(whole.len as i64, offset as i64, size, forward) else {
        return Ok(None);
    };
    if size == 0 {
        return Ok(Some(start.min(len) as u64));
    }
    if len == 0 || size > len || (forward && start + size > len) {
        return Ok(None);
    }
    if enc != Enc::Utf16le || number.is_some() {
        return find_bytes(cx, hay, needle, start as u64, forward);
    }
    if len < 2 || size < 2 {
        return Ok(None);
    }
    let (needle_units, _) = needle.as_chunks::<2>();
    let hay = hay.part(0, hay.len / 2 * 2);
    let at = find_utf16le(cx, hay, needle_units, start as u64 / 2, forward)?;
    Ok(at.map(|i| i * 2))
}

#[inline]
fn plain_or_prop_length<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    if cx.typed_array_element(this) == Some(UINT8) && cx.have_plain_view_members([this]) {
        let len = cx.typed_array_length(this)?.unwrap_or(0);
        return Ok(count(len));
    }
    lib.length(cx, this)
}

/// The place where a search starts (node's `IndexOfOffset`), or `None`: no match.
fn search_start(len: i64, offset: i64, needle: i64, forward: bool) -> Option<i64> {
    if offset < 0 {
        if offset + len >= 0 {
            Some(len + offset)
        } else if forward || needle == 0 {
            Some(0)
        } else {
            None
        }
    } else if offset + needle <= len {
        Some(offset)
    } else if needle == 0 {
        Some(len)
    } else if forward {
        None
    } else {
        Some(len - 1)
    }
}

/// Byte search in `hay` from `start` (`forward` or backward): zero-copy via `fill_buffer_bytes`
/// for ordinary ArrayBuffers, single-copy streaming KMP for SharedArrayBuffers.
fn find_bytes<'s>(
    cx: &mut Cx<'s>,
    hay: ViewBytes<'s>,
    needle: &[u8],
    start: u64,
    forward: bool,
) -> JsResult<Option<u64>> {
    let (len, n) = (hay.len, needle.len() as u64);
    if n > len {
        return Ok(None);
    }
    if !cx.is_shared_array_buffer(hay.buffer) {
        if forward {
            let slice_len = len.saturating_sub(start);
            let found =
                cx.fill_buffer_bytes(hay.buffer, hay.offset + start, slice_len, |slice| {
                    search::find_bytes_fwd(slice, needle)
                })?;
            return Ok(found.map(|i| start + i as u64));
        }
        let end = (start.min(len - n) + n).min(len);
        let found = cx.fill_buffer_bytes(hay.buffer, hay.offset, end, |slice| {
            search::find_bytes_rev(slice, needle)
        })?;
        return Ok(found.map(|i| i as u64));
    }
    // SharedArrayBuffer: chunked streaming KMP without double-copying each chunk.
    let mut bytes: Vec<u8> = Vec::new();
    let mut run = 256u64;
    if forward {
        let mut finder = Finder::new(needle);
        let mut at = start;
        while at < len {
            let part = hay.part(at, at + run);
            bytes.clear();
            cx.read_buffer_bytes(part.buffer, part.offset, part.len, &mut bytes)?;
            if let Some(end) = finder.feed(&bytes) {
                return Ok(Some(at + end as u64 - n));
            }
            at += run;
            run = (run * 4).min(RUN);
        }
        return Ok(None);
    }
    let mut back: Vec<u8> = needle.to_vec();
    back.reverse();
    let mut finder = Finder::new(&back);
    let mut end = (start.min(len - n) + n).min(len);
    while end > 0 {
        let from = end.saturating_sub(run);
        let part = hay.part(from, end);
        bytes.clear();
        cx.read_buffer_bytes(part.buffer, part.offset, part.len, &mut bytes)?;
        bytes.reverse();
        if let Some(read) = finder.feed(&bytes) {
            return Ok(Some(end - read as u64));
        }
        end = from;
        run = (run * 4).min(RUN);
    }
    Ok(None)
}

/// UTF-16LE 2-byte-unit search in `hay` (even byte length) from unit index `start`.
fn find_utf16le<'s>(
    cx: &mut Cx<'s>,
    hay: ViewBytes<'s>,
    needle: &[[u8; 2]],
    start: u64,
    forward: bool,
) -> JsResult<Option<u64>> {
    let (len, n) = (hay.len / 2, needle.len() as u64);
    if n > len {
        return Ok(None);
    }
    if !cx.is_shared_array_buffer(hay.buffer) {
        if forward {
            let slice_bytes = len.saturating_sub(start) * 2;
            let found =
                cx.fill_buffer_bytes(hay.buffer, hay.offset + start * 2, slice_bytes, |slice| {
                    search::find_u16_fwd(slice.as_chunks::<2>().0, needle)
                })?;
            return Ok(found.map(|i| start + i as u64));
        }
        let end = (start.min(len - n) + n).min(len);
        let found = cx.fill_buffer_bytes(hay.buffer, hay.offset, end * 2, |slice| {
            search::find_u16_rev(slice.as_chunks::<2>().0, needle)
        })?;
        return Ok(found.map(|i| i as u64));
    }
    let mut bytes: Vec<u8> = Vec::new();
    let mut run = 256u64;
    if forward {
        let mut finder = Finder::new(needle);
        let mut at = start;
        while at < len {
            let part = hay.part(at * 2, (at + run) * 2);
            bytes.clear();
            cx.read_buffer_bytes(part.buffer, part.offset, part.len, &mut bytes)?;
            if let Some(end) = finder.feed(bytes.as_chunks::<2>().0) {
                return Ok(Some(at + end as u64 - n));
            }
            at += run;
            run = (run * 4).min(RUN);
        }
        return Ok(None);
    }
    let mut back: Vec<u8> = Vec::with_capacity(needle.len() * 2);
    for pair in needle.iter().rev() {
        back.extend_from_slice(pair);
    }
    let mut finder = Finder::new(back.as_chunks::<2>().0);
    let mut end = (start.min(len - n) + n).min(len);
    while end > 0 {
        let from = end.saturating_sub(run);
        let part = hay.part(from * 2, end * 2);
        bytes.clear();
        cx.read_buffer_bytes(part.buffer, part.offset, part.len, &mut bytes)?;
        bytes.reverse();
        for pair in bytes.as_chunks_mut::<2>().0 {
            pair.swap(0, 1);
        }
        if let Some(read) = finder.feed(bytes.as_chunks::<2>().0) {
            return Ok(Some(end - read as u64));
        }
        end = from;
        run = (run * 4).min(RUN);
    }
    Ok(None)
}

// ---- fill ----------------------------------------------------------------------------------------

/// `buf.fill(value, offset, end, encoding)` (lib/buffer.js 1137).
fn fill<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let list = [args.get(0), args.get(1), args.get(2), args.get(3)];
    fill_all(cx, lib, this, list)
}

/// node's `_fill(buf, value, offset, end, encoding)` (lib/buffer.js 1141-1212).
pub(super) fn fill_all<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    buf: Local<'s>,
    [mut value, mut offset, mut end, mut name]: [Local<'s>; 4],
) -> JsResult<Local<'s>> {
    let mut enc = Enc::Utf8;
    if let Some(s) = value.as_string() {
        if offset.is_undefined() || offset.is_string() {
            (name, offset) = (offset, Local::int32(0));
            end = lib.length(cx, buf)?;
        } else if end.is_string() {
            name = end;
            end = lib.length(cx, buf)?;
        }
        enc = match check::normalized(cx, name)? {
            Some(enc) => enc,
            None if name.is_string() => return Err(check::unknown_encoding(cx, name)),
            None => {
                return Err(check::invalid_type(cx, "encoding", &["string"], name));
            }
        };
        let one = match cx.string_len(s) {
            0 => Some(0),
            1 => {
                let code = with_text(cx, s, first_unit)?;
                match enc {
                    Enc::Utf8 | Enc::Ascii => Some(code).filter(|c| *c < 128),
                    Enc::Latin1 => Some(code),
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(code) = one {
            value = Local::int32(i32::from(code));
        }
        if !name.is_string() {
            // (node's C++ gets `name`: an object is no name there)
            enc = Enc::Utf8;
        }
    }
    let (from, to) = if offset.is_undefined() {
        let len = lib.length(cx, buf)?;
        (0.0, cx.to_number(len)?)
    } else {
        let from = check::whole(cx, offset, "offset", super::MAX_LENGTH)?;
        let len = lib.length(cx, buf)?;
        let to = if end.is_undefined() {
            cx.to_number(len)?
        } else {
            check::whole_to(cx, end, "end", len)?
        };
        if from >= to {
            return Ok(buf);
        }
        (from, to)
    };
    if value.is_number() {
        let have = byte_length_of(cx, buf)? as f64;
        if from > to || to > have {
            return Err(check::out_of_bounds(cx, None));
        }
        // (an empty range is for the function of %TypedArray%: it throws for a detached buffer)
        if from < to && cx.typed_array_element(buf) == Some(super::UINT8) {
            let byte = Local::int32(i32::from(cx.to_uint32(value)? as u8));
            let (from, to) = (from as u64, to as u64);
            let mut done = from;
            while done < to {
                match cx.typed_fill(buf, done, to, byte) {
                    0 => break,
                    n => done += n,
                }
            }
            if done == to {
                return Ok(buf);
            }
        }
        let f = lib.slot(cx, FILL)?;
        cx.call(f, buf, &[value, Local::number(from), Local::number(to)])?;
        return Ok(buf);
    }
    fill_units(cx, buf, value, (from as u64, to as u64), enc)
}

fn first_unit(text: ep9_vm::JsStr<'_>) -> u16 {
    match text {
        ep9_vm::JsStr::Latin1(b) => b.first().copied().unwrap_or(0).into(),
        ep9_vm::JsStr::Utf16(u) => u.first().copied().unwrap_or(0),
    }
}

/// node's C++ `Fill` (src/node_buffer.cc) for a `value` that is no number: the bytes of a string or a view
/// again and again, else its Uint32 as a byte.
fn fill_units<'s>(
    cx: &mut Cx<'s>,
    buf: Local<'s>,
    value: Local<'s>,
    (from, to): (u64, u64),
    enc: Enc,
) -> JsResult<Local<'s>> {
    let span = ViewBytes::of(cx, buf)?;
    if from > to || to > span.len {
        return Err(check::out_of_bounds(cx, None));
    }
    let is_view = process::is_view(cx, value);
    let mut part = span.part(from, to);
    let mut byte = 0;
    if !value.is_string() && !is_view {
        // (runs code, which can take the bytes away)
        byte = cx.to_uint32(value)? as u8;
        part = ViewBytes::of(cx, buf)?.part(from, to);
    }
    let unit = if let Some(s) = value.as_string() {
        // node cuts a char of utf8 and utf16le at the end of the range; the longest has 4 bytes.
        let more = match enc {
            Enc::Utf8 | Enc::Utf16le => 4,
            _ => 0,
        };
        let room = part.room().saturating_add(more);
        let mut unit = with_text(cx, s, |t| codec::encode(t, enc, room))?;
        unit.truncate(part.room());
        unit
    } else if is_view {
        let v = ViewBytes::of(cx, value)?;
        v.part(0, part.len).read(cx)?
    } else {
        [byte].to_vec()
    };
    if unit.is_empty() && part.len > 0 {
        let (name, reason) = ("value".into(), "is invalid".into());
        return Err(errors::invalid_arg_value(cx, &name, value, &reason));
    }
    // One run of whole units, then copies of it.
    let times = (RUN as usize).div_ceil(unit.len().max(1));
    let run = unit.repeat(times.min(part.room().div_ceil(unit.len().max(1))));
    let mut at = 0;
    while at < part.len {
        let left = usize::try_from(part.len - at).unwrap_or(usize::MAX);
        let bytes = run.get(..left).unwrap_or(&run);
        cx.write_buffer_bytes(part.buffer, part.offset + at, bytes)?;
        at += bytes.len() as u64;
    }
    Ok(buf)
}

// ---- parts ---------------------------------------------------------------------------------------

/// `buf.subarray(start, end)` (lib/buffer.js 1283-1289).
fn subarray<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    subarray_of(cx, lib, this, args.get(0), args.get(1))
}

#[inline]
fn subarray_of<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    this: Local<'s>,
    start: Local<'s>,
    end: Local<'s>,
) -> JsResult<Local<'s>> {
    let proto = lib.slot(cx, PROTO)?;
    match usual_part::<true>(cx, proto, this, start, end)? {
        Some(part) => Ok(part),
        None => part_of(cx, lib, this, start, end),
    }
}

/// `buf.slice(start, end)` (lib/buffer.js 1291): `this.subarray(start, end)`.
fn slice<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let (start, end) = (args.get(0), args.get(1));
    let proto = lib.slot(cx, PROTO)?;
    let [key, ours] = [lib.slot(cx, SUBARRAY)?, lib.slot(cx, SUBARRAY_FN)?];
    if let (Some(owner), Some(key)) = (proto.as_object(), cx.as_key(key))
        && cx.own_is_as(owner, key, ours, false)
        && let Some(part) = usual_part::<false>(cx, proto, this, start, end)?
    {
        return Ok(part);
    }
    let f = lib.read(cx, this, SUBARRAY)?;
    if cx.runs_host(f, subarray_fn) {
        return subarray_of(cx, lib, this, start, end);
    }
    if !cx.is_callable(f) {
        return Err(cx.throw_type_error("this.subarray is not a function"));
    }
    cx.call(f, this, &[start, end])
}

/// node's adjustOffset for an int32 or undefined (which is `none`): below 0 counts from the end.
#[inline]
fn usual_place(v: Local<'_>, len: u64, none: u64) -> Option<u64> {
    match v.as_int32() {
        Some(n) if n < 0 => Some(len.saturating_sub(u64::from(n.unsigned_abs()))),
        Some(n) => Some(u64::from(n.unsigned_abs()).min(len)),
        None => v.is_undefined().then_some(none),
    }
}

/// The part of a Buffer whose `length`, `buffer` and `byteOffset` are the ones of the engine, for places that are
/// int32: no code of the program can run. `proto`: `Buffer.prototype`. `None`: nothing is done. Not `ANY`: only for
/// a Buffer with no property of its own and with this prototype.
#[inline(always)]
fn usual_part<'s, const ANY: bool>(
    cx: &mut Cx<'s>,
    proto: Local<'s>,
    this: Local<'s>,
    start: Local<'s>,
    end: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    if cx.typed_array_element(this) != Some(UINT8) || !cx.have_plain_view_members([this]) {
        return Ok(None);
    }
    let (Some(o), Some(len)) = (this.as_object(), cx.typed_array_length(this)?) else {
        return Ok(None);
    };
    let (Some(from), Some(to)) = (usual_place(start, len, 0), usual_place(end, len, len)) else {
        return Ok(None);
    };
    if cx.get_prototype_of(o)?.is_same_bits(&proto)
        && let Some(part) = cx.typed_part(this, from, to.saturating_sub(from))
    {
        return Ok(Some(part.into()));
    }
    if ANY
        && let Some(span) = ViewBytes::of_uint8(cx, this)?
        && !cx.is_detached_buffer(span.buffer)
    {
        let part = span.part(from, to);
        return view(cx, proto, part.buffer, part.offset, part.len).map(Some);
    }
    Ok(None)
}

/// All steps of `subarray`.
fn part_of<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    this: Local<'s>,
    start: Local<'s>,
    end: Local<'s>,
) -> JsResult<Local<'s>> {
    let len = length_of(cx, this)? as f64;
    let from = adjusted(cx, start, len)?;
    let to = if end.is_undefined() {
        len
    } else {
        adjusted(cx, end, len)?
    };
    let buffer = cx.get_v(this, "buffer")?;
    let at = cx.get_v(this, "byteOffset")?;
    let at = plus(cx, at, Local::number(from))?;
    let count = Local::number(if to > from { to - from } else { 0.0 });
    new_fast(cx, lib, &[buffer, at, count])
}

/// node's `adjustOffset` (lib/buffer.js 1266-1281).
fn adjusted<'s>(cx: &mut Cx<'s>, v: Local<'s>, len: f64) -> JsResult<f64> {
    let n = check::trunc(cx, v)?;
    Ok(if n < 0.0 {
        (n + len).max(0.0)
    } else if n.is_nan() {
        0.0
    } else {
        n.min(len)
    })
}

// ---- swap16, swap32, swap64 ----------------------------------------------------------------------

/// `buf.swap16()` (lib/buffer.js 1300-1314).
fn swap16<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    swap(cx, this, 2, 33)
}

/// `buf.swap32()` (lib/buffer.js 1316-1332).
fn swap32<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    swap(cx, this, 4, 33)
}

/// `buf.swap64()` (lib/buffer.js 1334-1352).
fn swap64<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    swap(cx, this, 8, 48)
}

/// Turns each group of `size` items around. A view of fewer than `few` items: its elements, in the JS of
/// node; else the bytes, in its C++.
fn swap<'s>(cx: &mut Cx<'s>, this: Local<'s>, size: u64, few: u64) -> JsResult<Local<'s>> {
    let len = length_of(cx, this)?;
    if !len.is_multiple_of(size) {
        let bits = format!("{}-bits", 8 * size);
        let code = errors::Code::InvalidBufferSize;
        return Err(errors::throw_with(cx, code, &[&bits]));
    }
    if len < few && cx.typed_array_element(this) != Some(UINT8) {
        for at in (0..len).step_by(size as usize) {
            for i in 0..size / 2 {
                let (a, b) = (at + i, at + size - 1 - i);
                let (x, y) = (cx.typed_element(this, a), cx.typed_element(this, b));
                cx.typed_put(this, a, y)?;
                cx.typed_put(this, b, x)?;
            }
        }
        return Ok(this);
    }
    // (the bytes of a view of bytes are its elements)
    let span = ViewBytes::of(cx, this)?;
    let turn = |bytes: &mut [u8]| match size {
        2 => turn_all::<2>(bytes),
        4 => turn_all::<4>(bytes),
        _ => turn_all::<8>(bytes),
    };
    if cx.is_shared_array_buffer(span.buffer) {
        let mut at = 0;
        while at < span.len {
            let part = span.part(at, at + RUN);
            let mut bytes = part.read(cx)?;
            turn(&mut bytes);
            part.write(cx, &bytes)?;
            at += RUN;
        }
    } else {
        cx.fill_buffer_bytes(span.buffer, span.offset, span.len, turn)?;
    }
    Ok(this)
}

/// Turns each group of `N` bytes around. (The size is a constant, so the compiler uses vector code.)
fn turn_all<const N: usize>(bytes: &mut [u8]) {
    for group in bytes.as_chunks_mut::<N>().0 {
        group.reverse();
    }
}

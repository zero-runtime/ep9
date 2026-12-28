//! The methods of `Buffer.prototype` that node's JS calls for one encoding: `utf8Slice`, `hexWrite`, .. A port
//! of the wrappers in node v24.22.1's `lib/internal/buffer.js` and of `StringSlice` and `StringWrite` in its
//! `src/node_buffer.cc` (MIT). They have no name in node, and packages call them for speed.
//!
//! ```text
//!  asciiSlice .. utf8Slice(start, end)                  ─► slice: C++ checks, then the text
//!  asciiWrite, latin1Write, utf8Write(string, at, len)  ─► the checks of node's JS ─┐
//!  base64Write, base64urlWrite, hexWrite, ucs2Write(..) ────────────────────────────┴─► put: C++ checks
//! ```
//!
//! | Rule | |
//! |---|---|
//! | The length of the view | is read once, before the arguments are converted, as in C++. A conversion that takes bytes away changes no result and no error: only the bytes that the view still has are read (the others are 0) or written |

use ep9_vm::{Args, Cx, ErrorKind, HostTable, JsResult, Local, Throw};

use super::check;
use super::codec::{self, Enc};
use super::numbers::{numeric, old};
use super::{ViewBytes, bytes_text, with_text};
use crate::node::errors::throw_code;

/// An [`Enc`] as a constant argument.
type Code = u8;
const ASCII: Code = 0;
const BASE64: Code = 1;
const BASE64URL: Code = 2;
const LATIN1: Code = 3;
const HEX: Code = 4;
const UCS2: Code = 5;
const UTF8: Code = 6;

const fn enc_of(code: Code) -> Enc {
    match code {
        ASCII => Enc::Ascii,
        BASE64 => Enc::Base64,
        BASE64URL => Enc::Base64url,
        LATIN1 => Enc::Latin1,
        HEX => Enc::Hex,
        UCS2 => Enc::Utf16le,
        _ => Enc::Utf8,
    }
}

/// The members in node's order (lib/internal/buffer.js 1068-1081), at the end of the table of numbers.rs.
pub(super) fn table(t: &mut HostTable) {
    slice_member::<ASCII>(t, "asciiSlice");
    slice_member::<BASE64>(t, "base64Slice");
    slice_member::<BASE64URL>(t, "base64urlSlice");
    slice_member::<LATIN1>(t, "latin1Slice");
    slice_member::<HEX>(t, "hexSlice");
    slice_member::<UCS2>(t, "ucs2Slice");
    slice_member::<UTF8>(t, "utf8Slice");
    write_member::<ASCII>(t, "asciiWrite");
    write_member::<BASE64>(t, "base64Write");
    write_member::<BASE64URL>(t, "base64urlWrite");
    write_member::<LATIN1>(t, "latin1Write");
    write_member::<HEX>(t, "hexWrite");
    write_member::<UCS2>(t, "ucs2Write");
    write_member::<UTF8>(t, "utf8Write");
}

fn slice_member<const E: Code>(t: &mut HostTable, key: &'static str) {
    old(t, key, 2, slice_fn::<E>).named("");
}

fn write_member<const E: Code>(t: &mut HostTable, key: &'static str) {
    old(t, key, 3, write_fn::<E>).named("");
}

fn slice_fn<'s, const E: Code>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let steps: check::Steps =
        |cx, this, args| slice(cx, this, [args.get(0), args.get(1)], enc_of(E));
    if new_target.is_undefined() {
        return steps(cx, this, args);
    }
    check::run_by_new(cx, args, new_target, steps)
}

fn write_fn<'s, const E: Code>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let steps: check::Steps = |cx, this, args| write(cx, this, &args, enc_of(E));
    if new_target.is_undefined() {
        return steps(cx, this, args);
    }
    check::run_by_new(cx, args, new_target, steps)
}

/// node's C++ `ParseArrayIndex`: undefined is `none`.
fn index<'s>(cx: &mut Cx<'s>, v: Local<'s>, none: u64) -> JsResult<u64> {
    if v.is_undefined() {
        return Ok(none);
    }
    let n = cx.to_number(v)?;
    if n <= -1.0 {
        return Err(out_of_range(cx));
    }
    // (the cast cuts a fraction off and saturates; NaN is 0)
    Ok(n as u64)
}

#[cold]
#[inline(never)]
fn out_of_range(cx: &mut Cx<'_>) -> Throw {
    let kind = ErrorKind::RangeError;
    throw_code(cx, kind, "Index out of range", "ERR_OUT_OF_RANGE")
}

/// node's C++ `StringSlice(buffer, start, end)`.
pub(super) fn slice<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    [start, end]: [Local<'s>; 2],
    enc: Enc,
) -> JsResult<Local<'s>> {
    let mut span = ViewBytes::of(cx, this)?;
    let len = span.len;
    let mut range = (0, 0);
    if len > 0 {
        range = (index(cx, start, 0)?, index(cx, end, len)?);
        if !(start.is_undefined() || start.is_number()) || !(end.is_undefined() || end.is_number())
        {
            // (a conversion ran code)
            span = ViewBytes::of(cx, this)?;
        }
    }
    let (start, end) = range;
    if end <= start {
        return Ok(cx.new_string("")?.into());
    }
    if end > len {
        return Err(out_of_range(cx));
    }
    let part = span.part(start, end);
    part.check_text(cx, enc)?;
    let mut bytes = part.read(cx)?;
    bytes.resize(usize::try_from(end - start).unwrap_or(bytes.len()), 0);
    bytes_text(cx, bytes, enc)
}

/// The steps of `utf8Write(string, offset, length)` and its like.
fn write<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>, enc: Enc) -> JsResult<Local<'s>> {
    let mut range = [args.get(1), args.get(2)];
    if enc.is_checked() {
        range = checked(cx, this, range)?;
    }
    put(cx, this, args.get(0), range, enc)
}

/// The checks of node's `asciiWrite`, `latin1Write` and `utf8Write` (lib/internal/buffer.js 962-999): the
/// numbers `offset` and `length`.
pub(super) fn checked<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    [offset, length]: [Local<'s>; 2],
) -> JsResult<[Local<'s>; 2]> {
    // (no conversion and no read runs code: the length stays the same)
    let is_plain = [offset, length]
        .iter()
        .all(|v| v.is_undefined() || v.is_number());
    // (a prototype object of a view has the getters too, but no bytes: the getter throws)
    let is_plain = is_plain && cx.typed_array_element(this).is_some();
    let known = if is_plain && cx.have_plain_view_members([this]) {
        Some(Local::number(ViewBytes::of(cx, this)?.len as f64))
    } else {
        None
    };
    let have = |cx: &mut Cx<'s>| known.map_or_else(|| cx.get_v(this, "byteLength"), Ok);
    let at = if offset.is_undefined() {
        0.0
    } else {
        number(cx, offset)?
    };
    if at < 0.0 || {
        let have = have(cx)?;
        at > check::compared(cx, have)?
    } {
        return Err(check::out_of_bounds(cx, Some("offset")));
    }
    let room = |cx: &mut Cx<'s>| {
        let have = have(cx)?;
        Ok(numeric(cx, have)? - at)
    };
    let n = if length.is_undefined() {
        room(cx)?
    } else {
        number(cx, length)?
    };
    if n < 0.0 || n > room(cx)? {
        return Err(check::out_of_bounds(cx, Some("length")));
    }
    Ok([at, n].map(Local::number))
}

/// `Number(v)`.
fn number<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    if let Some(n) = v.as_number() {
        return Ok(n);
    }
    let n = cx.to_numeric(v)?;
    Ok(match n.as_number() {
        Some(n) => n,
        None => cx.bigint_to_number(n),
    })
}

/// node's C++ `StringWrite(buffer, string, offset, length)`: the count of the bytes.
pub(super) fn put<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    text: Local<'s>,
    [offset, length]: [Local<'s>; 2],
    enc: Enc,
) -> JsResult<Local<'s>> {
    let len = ViewBytes::of(cx, this)?.len;
    let Some(text) = text.as_string() else {
        return Err(check::not_a_string(cx));
    };
    let at = index(cx, offset, 0)?;
    if at > len {
        let message = "\"offset\" is outside of buffer bounds";
        let code = "ERR_BUFFER_OUT_OF_BOUNDS";
        return Err(throw_code(cx, ErrorKind::RangeError, message, code));
    }
    let room = index(cx, length, len - at)?.min(len - at);
    let room = usize::try_from(room).unwrap_or(usize::MAX);
    let bytes = with_text(cx, text, |t| codec::encode(t, enc, room))?;
    let part = ViewBytes::of(cx, this)?.part(at, at + bytes.len() as u64);
    part.write(cx, bytes.get(..part.room()).unwrap_or(&bytes))?;
    Ok(Local::number(bytes.len() as f64))
}

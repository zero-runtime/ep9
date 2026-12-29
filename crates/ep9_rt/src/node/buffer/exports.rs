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

//! The functions of `node:buffer` beside the class `Buffer`: `transcode`, `isUtf8`, `isAscii` and `SlowBuffer`
//! (a port of node v24.22.1's `lib/buffer.js`, of `deprecate` in its `lib/internal/util.js` and of `Transcode`
//! in its `src/node_i18n.cc`, MIT).
//!
//! ```text
//!  transcode(source, from, to)   the bytes ─► chars ─► bytes: `convert`, plain Rust
//!  exports.SlowBuffer            = `deprecated`: a warning at the first call, then the function SlowBuffer
//! ```
//!
//! `Blob`, `File` and `resolveObjectURL` are not here: the runtime has no Blob.

use ep9_vm::{Args, Cx, ErrorKind, HostTable, IntrinsicId, JsObject, JsResult, Local};

use super::check::{self, old_kind};
use super::class::{Lib, alloc_unsafe_slow, empty};
use super::codec::Enc;
use super::numbers::old;
use super::{KEEPER, MAX_LENGTH, PROTO, SLOW_BUFFER, SLOW_WARNED, ViewBytes, own};
use crate::node::errors::throw_code;
use crate::node::get;

old_kind! {
    transcode_fn => transcode;
    is_utf8_fn => is_utf8;
    is_ascii_fn => is_ascii;
    slow_buffer_fn => alloc_unsafe_slow;
}

/// The 3 functions, in node's order.
pub(super) fn members(t: &mut HostTable) {
    old(t, "transcode", 3, transcode_fn);
    old(t, "isUtf8", 1, is_utf8_fn);
    old(t, "isAscii", 1, is_ascii_fn);
}

// ---- SlowBuffer ----------------------------------------------------------------------------------

/// `function SlowBuffer(size)` (lib/buffer.js 473-476).
fn slow_table(t: &mut HostTable) {
    t.file("node:buffer");
    t.function_class("SlowBuffer", 1, slow_buffer_fn);
}

/// What `deprecate(SlowBuffer, ..)` gives.
fn deprecated_table(t: &mut HostTable) {
    t.file("node:internal/util");
    t.function_class("deprecated", 1, deprecated);
}

/// `exports.SlowBuffer`. The function below it goes into the record.
pub(super) fn slow_buffer<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let slow = cx.new_host_class(slow_table, record, None)?;
    let proto = cx.get(slow, "prototype")?;
    let above = cx.intrinsic(IntrinsicId::Uint8ArrayPrototype);
    if let Some(proto) = proto.as_object() {
        cx.set_prototype_of(proto, above)?;
    }
    let class = cx.intrinsic(IntrinsicId::Uint8Array);
    cx.set_prototype_of(slow, class)?;
    cx.set_dense_item(record, SLOW_BUFFER, slow);
    let shown = cx.new_host_class(deprecated_table, record, None)?;
    cx.set_prototype_of(shown, slow)?;
    cx.put(shown, "prototype", proto)?;
    Ok(shown.into())
}

/// node's `deprecated(...args)` (lib/internal/util.js 189-197).
fn deprecated<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    if let Some(k) = lib.slot(cx, KEEPER)?.as_object() {
        let process = get(cx, k, "node:process")?;
        let quiet = cx.get_v(process, "noDeprecation")?;
        if !cx.to_boolean(quiet) && lib.slot(cx, SLOW_WARNED)?.is_undefined() {
            cx.set_dense_item(lib.record, SLOW_WARNED, Local::boolean(true));
            let text = "SlowBuffer() is deprecated. Please use Buffer.allocUnsafeSlow()";
            let text = cx.new_string(text)?;
            let kind = cx.new_string("DeprecationWarning")?;
            let code = cx.new_string("DEP0030")?;
            let warn = cx.get_v(process, "emitWarning")?;
            if !cx.is_callable(warn) {
                return Err(cx.throw_type_error("emitWarning is not a function"));
            }
            let list = [text.into(), kind.into(), code.into(), args.callee().into()];
            cx.call(warn, Local::undefined(), &list)?;
        }
    }
    let slow = lib.slot(cx, SLOW_BUFFER)?;
    let list = [args.get(0)];
    let list = list.get(..args.len()).unwrap_or(&list);
    match new_target.as_object() {
        Some(target) => Ok(cx.construct(slow, list, target)?.into()),
        None => cx.call(slow, this, list),
    }
}

// ---- isUtf8, isAscii -----------------------------------------------------------------------------

/// `isUtf8(input)` (lib/buffer.js 1429-1435).
fn is_utf8<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    all_bytes(cx, args.get(0), ep9_platform::simd_codec::is_utf8)
}

/// `isAscii(input)` (lib/buffer.js 1437-1443).
fn is_ascii<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    all_bytes(cx, args.get(0), ep9_platform::simd_codec::is_ascii)
}

/// What `test` says of the bytes of a TypedArray or a buffer. A detached one has no bytes.
fn all_bytes<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    test: impl FnOnce(&[u8]) -> bool,
) -> JsResult<Local<'s>> {
    let span = match cx.typed_array_element(v) {
        Some(super::UINT8) => {
            let buffer = cx.typed_array_buffer(v)?;
            let (offset, len) = match cx.typed_array_length(v)? {
                Some(len) => (cx.typed_array_byte_offset(v)?, len),
                None => (0, 0),
            };
            ViewBytes {
                buffer,
                offset,
                len,
            }
        }
        Some(_) => ViewBytes::of(cx, v)?,
        None => match v.as_object() {
            Some(buffer) if cx.is_array_buffer(v) || cx.is_shared_array_buffer(v) => ViewBytes {
                buffer,
                offset: 0,
                len: if cx.is_detached_buffer(v) {
                    0
                } else {
                    cx.array_buffer_byte_length(v)?
                },
            },
            _ => {
                let kinds = ["ArrayBuffer", "Buffer", "TypedArray"];
                return Err(check::invalid_type(cx, "input", &kinds, v));
            }
        },
    };
    let is = if cx.is_shared_array_buffer(span.buffer) {
        test(&span.read(cx)?)
    } else {
        cx.fill_buffer_bytes(span.buffer, span.offset, span.len, |bytes| test(bytes))?
    };
    Ok(Local::boolean(is))
}

// ---- transcode -----------------------------------------------------------------------------------

/// An error code of ICU, and its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Icu(&'static str, i32);

const ILLEGAL_ARGUMENT: Icu = Icu("U_ILLEGAL_ARGUMENT_ERROR", 1);
const INVALID_CHAR: Icu = Icu("U_INVALID_CHAR_FOUND", 10);

/// `transcode(source, fromEncoding, toEncoding)` (lib/buffer.js 1371-1392).
fn transcode<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let source = args.get(0);
    check::uint8(cx, source, "source")?;
    if lib.length(cx, source)?.as_number() == Some(0.0) {
        return empty(cx, lib);
    }
    // (a value that names no encoding is one that ICU does not have)
    let from = check::normalized(cx, args.get(1))?;
    let to = check::normalized(cx, args.get(2))?;
    let bytes = ViewBytes::of(cx, source)?.read(cx)?;
    let made = match (from, to) {
        (Some(from), Some(to)) => convert(&bytes, from, to),
        _ => Err(ILLEGAL_ARGUMENT),
    };
    match made {
        Ok(bytes) => {
            let proto = lib.slot(cx, PROTO)?;
            own(cx, proto, &bytes, 0)
        }
        Err(Icu(code, number)) => {
            let message = format!("Unable to transcode Buffer [{code}]");
            let t = throw_code(cx, ErrorKind::Error, &message, code);
            let e = cx.catch_exception(t)?;
            if let Some(e) = e.as_object() {
                cx.create_data_property_or_throw(e, "errno", Local::int32(number))?;
            }
            Err(cx.throw(e))
        }
    }
}

/// The bytes of a text in another encoding, as node's `Transcode` makes them with ICU and simdutf:
///
/// | From, to | A bad part, or a char that `to` does not have |
/// |---|---|
/// | utf8 to utf16le, utf16le to utf8 | an error for the whole text, and for less than one unit |
/// | ascii to utf16le | none: as latin1 |
/// | to latin1, ascii | `?`; a char that has no form of its own ([`is_ignorable`]) is left out |
/// | else | U+FFFD |
fn convert(bytes: &[u8], from: Enc, to: Enc) -> Result<Vec<u8>, Icu> {
    let is_known = |e| matches!(e, Enc::Utf8 | Enc::Utf16le | Enc::Latin1 | Enc::Ascii);
    if !is_known(from) || !is_known(to) {
        return Err(ILLEGAL_ARGUMENT);
    }
    let replaced = char::REPLACEMENT_CHARACTER;
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    match (from, to) {
        (Enc::Utf8, Enc::Utf16le) => {
            let text = std::str::from_utf8(bytes).map_err(|_| INVALID_CHAR)?;
            push_units(&mut out, text.chars());
        }
        (Enc::Utf16le, Enc::Utf8) => {
            if bytes.len() < 2 {
                return Err(INVALID_CHAR);
            }
            let text = units(bytes).collect::<Result<String, _>>();
            out = text.map_err(|_| INVALID_CHAR)?.into_bytes();
        }
        (Enc::Latin1 | Enc::Ascii, Enc::Utf16le) => {
            push_units(&mut out, bytes.iter().map(|&b| char::from(b)));
        }
        (Enc::Utf8, _) => {
            push_all(&mut out, String::from_utf8_lossy(bytes).chars(), to);
        }
        (Enc::Utf16le, _) => {
            push_all(&mut out, units(bytes).map(|c| c.unwrap_or(replaced)), to);
            // (an odd last byte behind the first half of a pair is one bad part with it)
            let (pairs, rest) = bytes.as_chunks::<2>();
            let is_half = pairs.last().is_some_and(|p| p[1] & 0xFC == 0xD8);
            if to == Enc::Utf16le && !rest.is_empty() && !is_half {
                push_units(&mut out, [replaced]);
            }
        }
        _ => {
            let char_of = |&b: &u8| match from {
                Enc::Ascii if b >= 0x80 => replaced,
                _ => char::from(b),
            };
            push_all(&mut out, bytes.iter().map(char_of), to);
        }
    }
    Ok(out)
}

/// The chars of UTF-16 in little endian; an odd last byte is no unit.
fn units(bytes: &[u8]) -> impl Iterator<Item = Result<char, std::char::DecodeUtf16Error>> {
    let (pairs, _) = bytes.as_chunks::<2>();
    char::decode_utf16(pairs.iter().map(|p| u16::from_le_bytes(*p)))
}

fn push_units(out: &mut Vec<u8>, text: impl IntoIterator<Item = char>) {
    for c in text {
        for unit in c.encode_utf16(&mut [0; 2]) {
            out.extend(unit.to_le_bytes());
        }
    }
}

fn push_all(out: &mut Vec<u8>, text: impl Iterator<Item = char>, to: Enc) {
    match to {
        Enc::Utf8 => {
            for c in text {
                out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
        }
        Enc::Utf16le => push_units(out, text),
        _ => {
            let end = if to == Enc::Ascii { 0x80 } else { 0x100 };
            for c in text {
                let c = u32::from(c);
                if c < end {
                    out.push(c as u8);
                } else if !is_ignorable(c) {
                    out.push(b'?');
                }
            }
        }
    }
}

/// The chars that ICU leaves out when an encoding does not have them (`IS_DEFAULT_IGNORABLE_CODE_POINT` of its
/// ucnv_err.cpp; read from node 24.22.1 for each code point).
fn is_ignorable(c: u32) -> bool {
    matches!(
        c,
        0xAD | 0x34F
            | 0x61C
            | 0x115F..=0x1160
            | 0x17B4..=0x17B5
            | 0x180B..=0x180F
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0x3164
            | 0xFE00..=0xFE0F
            | 0xFEFF
            | 0xFFA0
            | 0xFFF0..=0xFFF8
            | 0x1_BCA0..=0x1_BCA3
            | 0x1_D173..=0x1_D17A
            | 0xE_0000..=0xE_0FFF
    )
}

// ---- Buffer.copyBytesFrom ------------------------------------------------------------------------

/// `Buffer.copyBytesFrom(view, offset, length)` (lib/buffer.js 379-419).
pub(super) fn copy_bytes_from<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let view = args.get(0);
    if cx.typed_array_element(view).is_none() {
        return Err(check::invalid_type(cx, "view", &["TypedArray"], view));
    }
    let len = cx.typed_array_length(view)?.unwrap_or(0);
    if len == 0 {
        return empty(cx, lib);
    }
    let (mut start, mut end) = (0, len);
    let (offset, length) = (args.get(1), args.get(2));
    if !offset.is_undefined() {
        // (a whole number below 2^53)
        start = check::whole(cx, offset, "offset", MAX_LENGTH)? as u64;
        if start >= len {
            return empty(cx, lib);
        }
    }
    if !length.is_undefined() {
        let n = check::whole(cx, length, "length", MAX_LENGTH)? as u64;
        end = (start + n).min(len);
    }
    if end <= start {
        return empty(cx, lib);
    }
    let whole = ViewBytes::of(cx, view)?;
    let size = whole.len / len;
    let part = whole.part(start * size, end * size);
    // (node: `fromArrayLike(new Uint8Array(..))`)
    let proto = cx.intrinsic(IntrinsicId::Uint8ArrayPrototype);
    let bytes = super::view(cx, proto.into(), part.buffer, part.offset, part.len)?;
    super::class::from_array_like(cx, lib, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows are what node 24.22.1 gives.
    #[test]
    fn a_text_gets_the_bytes_of_the_other_encoding() {
        let all = [Enc::Utf8, Enc::Latin1, Enc::Ascii, Enc::Utf16le];
        let text = "a\u{e9}\u{20ac}\u{1f600}\u{7f}\u{ad}\u{feff}";
        let wide = text.encode_utf16().flat_map(u16::to_le_bytes);
        let wide = wide.collect::<Vec<u8>>();
        for (from, bytes) in [(Enc::Utf8, text.as_bytes()), (Enc::Utf16le, &wide)] {
            let made = all.map(|to| convert(bytes, from, to));
            let latin1 = b"a\xe9??\x7f\xad".to_vec();
            let ascii = b"a???\x7f".to_vec();
            let want = [text.as_bytes().to_vec(), latin1, ascii, wide.clone()];
            assert_eq!(made, want.map(Ok));
        }
        assert_eq!(
            convert(b"a\xff", Enc::Ascii, Enc::Utf16le),
            Ok(b"a\0\xff\0".to_vec())
        );
        assert_eq!(
            convert(b"a\xff", Enc::Ascii, Enc::Utf8),
            Ok("a\u{fffd}".into())
        );
        for (bytes, from, to) in [
            (&b"\xe2\x82"[..], Enc::Utf8, Enc::Utf16le),
            (b"\x3d\xd8a\0", Enc::Utf16le, Enc::Utf8),
            (b"a", Enc::Utf16le, Enc::Utf8),
        ] {
            assert_eq!(convert(bytes, from, to), Err(INVALID_CHAR));
        }
        assert_eq!(convert(b"a", Enc::Hex, Enc::Utf8), Err(ILLEGAL_ARGUMENT));
        // (an odd last byte)
        assert_eq!(convert(b"a\0b", Enc::Utf16le, Enc::Utf8), Ok(b"a".to_vec()));
        assert_eq!(
            convert(b"a\0b", Enc::Utf16le, Enc::Ascii),
            Ok(b"a".to_vec())
        );
        assert_eq!(
            convert(b"a\0b", Enc::Utf16le, Enc::Utf16le),
            Ok(b"a\0\xfd\xff".to_vec())
        );
        assert_eq!(
            convert(b"\x40\xdbb", Enc::Utf16le, Enc::Utf16le),
            Ok(b"\xfd\xff".to_vec())
        );
    }
}

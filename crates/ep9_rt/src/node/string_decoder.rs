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
// Ported for ep9 from Node.js lib/string_decoder.js and src/string_decoder.cc (v24.22.1).

//! `node:string_decoder`: the class StringDecoder in Rust (a port of node v24.22.1's
//! `lib/string_decoder.js` and `src/string_decoder.cc`, MIT, THIRD-PARTY-LICENSE "Node.js"). The number
//! behind a function is its line in `lib/string_decoder.js`.
//!
//! ```text
//!  new StringDecoder(enc) ─► { encoding: 'utf8', [kNativeDecoder]: Buffer(7) }   both are properties, as in
//!                                               │                                node: a program can list them
//!    bytes of the state   0 1 2 3   the bytes of an open character
//!                         4         how many bytes it misses
//!                         5         how many bytes it has
//!                         6         the number of the encoding (node's enum)
//!
//!  write(chunk) ─► the state and the chunk as bytes in Rust ─► DecoderState::step (plain Rust, no JS value)
//!      the bytes that end an open character ─► its text ─┐
//!      the rest, but for an open character at its end ───┴► one string
//!      an open character at the end ─► the state, written back only when it changed
//! ```
//!
//! A program can write each byte of the state (`decoder.lastChar[0] = 1`), so no place in it is trusted.

use ep9_platform::simd_codec;
use ep9_vm::{Args, Cx, HostForm, HostTable, JsObject, JsResult, Local, PropAttrs};

use super::buffer::check::{self, old_kind};
use super::buffer::{Enc, UINT8, ViewBytes, alloc_as_ours, alloc_function, bytes_text};
use super::{errors, get, process};
use crate::web::slots;

/// The slots of the record, the closure data of each function: the class `Buffer`, the symbol
/// `kNativeDecoder`, the key `encoding`, `StringDecoder.prototype`, an object as the constructor makes
/// it, `subarray` of `%TypedArray%.prototype`, the text '', the key `alloc` and the function `Buffer.alloc`
/// of node:buffer.
const BUFFER: u64 = 0;
const STATE: u64 = 1;
const ENCODING: u64 = 2;
const PROTO: u64 = 3;
const LIKE: u64 = 4;
const SUBARRAY: u64 = 5;
const NOTHING: u64 = 6;
const ALLOC: u64 = 7;
const ALLOC_FN: u64 = 8;
/// The names of [`NAMES`], in this order.
const TEXTS: u64 = 9;
const SLOTS: usize = TEXTS as usize + NAMES.len();

/// The number of utf8 in [`NAMES`].
const UTF8: i32 = 1;

/// The encodings with node's names and the numbers of its enum (src/string_decoder.h).
const NAMES: [(Enc, &str, u8); 7] = [
    (Enc::Ascii, "ascii", 0),
    (Enc::Utf8, "utf8", UTF8 as u8),
    (Enc::Base64, "base64", 2),
    (Enc::Utf16le, "utf16le", 3),
    (Enc::Latin1, "latin1", 4),
    (Enc::Hex, "hex", 5),
    (Enc::Base64url, "base64url", 7),
];

/// The places of the state behind the 4 bytes of the character, and its size.
const MISSING: usize = 4;
const BUFFERED: usize = 5;
const NUMBER: usize = 6;
const SIZE: usize = 7;

old_kind! {
    decoder_fn => string_decoder;
    write_fn => write;
    end_fn => end;
    text_fn => text;
}

fn table(t: &mut HostTable) {
    t.file("node:string_decoder");
    t.function_class("StringDecoder", 1, new_decoder);
    let all = PropAttrs::ALL;
    t.method("write", 1, write_fn).attrs(all).constructs();
    t.method("end", 1, end_fn).attrs(all).constructs();
    t.method("text", 2, text_fn).attrs(all).constructs();
    t.getter("lastChar", last_char).enumerable().named("get");
    t.getter("lastNeed", last_need)
        .enumerable()
        .named("get")
        .short_getter::<ShortNeed>();
    t.getter("lastTotal", last_total).enumerable().named("get");
}

/// Makes the module: its exports.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let record = cx.new_record(&[Local::undefined(); SLOTS]);
    let buffer = get(cx, k, "node:buffer")?;
    let buffer = cx.get_v(buffer, "Buffer")?;
    let name = cx.new_string("kNativeDecoder")?;
    let symbol = cx.new_symbol(name)?;
    let encoding = cx.key("encoding");
    let subarray = check::typed_method(cx, "subarray");
    let class = cx.new_host_class(table, record, None)?;
    let proto = cx.get(class, "prototype")?;
    for (i, v) in [
        (BUFFER, buffer),
        (STATE, symbol.into()),
        (ENCODING, encoding.into()),
        (PROTO, proto),
        (SUBARRAY, subarray),
        (NOTHING, cx.new_string("")?.into()),
        (ALLOC, cx.key("alloc").into()),
        (ALLOC_FN, alloc_function(cx, k)?),
    ] {
        cx.set_dense_item(record, i, v);
    }
    for (i, (_, name, _)) in (TEXTS..).zip(NAMES) {
        let name = cx.new_string(name)?;
        cx.set_dense_item(record, i, name);
    }
    if let Some(proto) = proto.as_object() {
        let fields = [
            (encoding, Local::undefined()),
            (symbol.into(), Local::undefined()),
        ];
        let like = cx.new_template(proto, &fields);
        cx.set_dense_item(record, LIKE, like);
    }
    let exports = cx.new_object();
    cx.create_data_property_or_throw(exports, "StringDecoder", class)?;
    Ok(exports.into())
}

/// The record.
#[derive(Clone, Copy)]
struct Lib<'s> {
    record: Local<'s>,
}

impl<'s> Lib<'s> {
    #[inline]
    fn of(cx: &Cx<'s>, args: &Args<'s>) -> Lib<'s> {
        Lib {
            record: cx.closure_data(args.callee()),
        }
    }

    #[inline]
    fn slot(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Local<'s>> {
        if let Some(record) = self.record.as_object()
            && let Some(v) = cx.dense_element(record, i)
        {
            return Ok(v);
        }
        let [v] = slots(cx, self.record, i)?;
        Ok(v)
    }

    fn key(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Local<'s, ep9_vm::JsKey>> {
        let key = self.slot(cx, i)?;
        match cx.as_key(key) {
            Some(key) => Ok(key),
            None => Err(cx.throw_type_error("ep9_rt: a record with no key")),
        }
    }

    /// `this[kNativeDecoder]`.
    #[inline]
    fn state(self, cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
        if let Some(like) = self.slot(cx, LIKE)?.as_object()
            && let Some(v) = cx.field_of(this, like, 1)
        {
            return Ok(v);
        }
        let key = self.key(cx, STATE)?;
        cx.get_v(this, key)
    }
}

// ---- the class -----------------------------------------------------------------------------------

/// `StringDecoder(encoding)` (46): with `new` it makes the object; a plain call writes to its `this`, as
/// a class of the old form that extends it does.
fn new_decoder<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if new_target.is_same_bits(&args.callee())
        && let Some(o) = usual_decoder(cx, &args)?
    {
        return Ok(o);
    }
    decoder_fn(cx, this, args, new_target)
}

/// `new StringDecoder(encoding)` when no step of the constructor can run code of the program: a new object
/// with its 2 properties.
fn usual_decoder<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Option<Local<'s>>> {
    let lib = Lib::of(cx, args);
    let name = args.get(0);
    if !name.is_string() && !name.is_undefined() {
        return Ok(None);
    }
    let class = args.callee();
    let (Some(proto), Some(like)) = (
        cx.get(class, "prototype")?.as_object(),
        lib.slot(cx, LIKE)?.as_object(),
    ) else {
        return Ok(None);
    };
    let (encoding, state) = (lib.key(cx, ENCODING)?, lib.key(cx, STATE)?);
    if !proto.is_same_bits(&lib.slot(cx, PROTO)?)
        || !cx.reads_undefined(proto, encoding)
        || !cx.reads_undefined(proto, state)
    {
        return Ok(None);
    }
    let Some(enc) = check::normalized(cx, name)? else {
        return Ok(None);
    };
    let (text, number) = name_of(cx, lib, enc)?;
    // (another function or a getter of the program: all steps, which read it once)
    let (key, alloc) = (lib.key(cx, ALLOC)?, lib.slot(cx, ALLOC_FN)?);
    let buffer = lib.slot(cx, BUFFER)?.as_object();
    if !buffer.is_some_and(|b| cx.is_quiet_object(b) && cx.own_is_as(b, key, alloc, false)) {
        return Ok(None);
    }
    let Some(state) = alloc_as_ours(cx, alloc, SIZE as u64)? else {
        return Ok(None);
    };
    cx.typed_put(state, NUMBER as u64, Local::int32(number.into()))?;
    Ok(cx.new_object_from(like, &[text, state]).map(Into::into))
}

/// The name of `enc` as a string and its number.
fn name_of<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, enc: Enc) -> JsResult<(Local<'s>, u8)> {
    for (i, (known, _, number)) in (TEXTS..).zip(NAMES) {
        if known == enc {
            return Ok((lib.slot(cx, i)?, number));
        }
    }
    Ok((Local::undefined(), 0))
}

/// All steps of the constructor.
fn string_decoder<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let encoding = lib.key(cx, ENCODING)?;
    let name = match check::normalized(cx, args.get(0))? {
        Some(enc) => name_of(cx, lib, enc)?.0,
        None => Local::undefined(),
    };
    cx.put(this, encoding, name)?;
    if cx.get_v(this, encoding)?.is_undefined() {
        return Err(check::unknown_encoding(cx, args.get(0)));
    }
    let buffer = lib.slot(cx, BUFFER)?;
    let alloc = cx.get_v(buffer, "alloc")?;
    if !cx.is_callable(alloc) {
        return Err(cx.throw_type_error("Buffer.alloc is not a function"));
    }
    let state = cx.call(alloc, buffer, &[Local::int32(SIZE as i32)])?;
    let key = lib.key(cx, STATE)?;
    cx.put(this, key, state)?;
    // `this[kNativeDecoder][kEncodingField] = encodingsMap[this.encoding]`
    let state = cx.get_v(this, key)?;
    let name = cx.get_v(this, encoding)?;
    let mut number = Local::undefined();
    if name.is_string() {
        let name = cx.to_rust_string(name)?;
        if let Some((_, _, n)) = NAMES.iter().find(|(_, known, _)| *known == name) {
            number = Local::int32(i32::from(*n));
        }
    }
    put_byte(cx, state, NUMBER, number)?;
    Ok(Local::undefined())
}

/// `state[i]`.
fn byte<'s>(cx: &mut Cx<'s>, state: Local<'s>, i: usize) -> JsResult<Local<'s>> {
    if cx.typed_array_element(state).is_some() {
        return Ok(cx.typed_element(state, i as u64));
    }
    let key = cx.to_property_key(Local::int32(i as i32))?;
    cx.get_v(state, key)
}

/// `state[i] = v`.
fn put_byte<'s>(cx: &mut Cx<'s>, state: Local<'s>, i: usize, v: Local<'s>) -> JsResult<()> {
    if cx.typed_array_element(state).is_some() {
        return cx.typed_put(state, i as u64, v);
    }
    let key = cx.to_property_key(Local::int32(i as i32))?;
    cx.put(state, key, v)
}

/// `decoder.write(buf)` (64).
fn write<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    write_chunk(cx, lib, this, args.get(0))
}

fn write_chunk<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    this: Local<'s>,
    chunk: Local<'s>,
) -> JsResult<Local<'s>> {
    if chunk.is_string() {
        return Ok(chunk);
    }
    let is_uint8 = cx.typed_array_element(chunk) == Some(UINT8);
    if is_uint8 && let Some(res) = fast_utf8_write(cx, lib, this, chunk)? {
        return Ok(res);
    }
    if !is_uint8 && !process::is_view(cx, chunk) {
        let kinds = ["Buffer", "TypedArray", "DataView"];
        return Err(check::invalid_type(cx, "buf", &kinds, chunk));
    }
    let state = match quiet_state(cx, this, lib.record) {
        Some(state) => DecoderState::read_uint8(cx, state)?,
        None => {
            // `if (!this[kNativeDecoder])`, then `decode(this[kNativeDecoder], buf)`
            let state = lib.state(cx, this)?;
            if !cx.to_boolean(state) {
                return Err(invalid_this(cx));
            }
            let state = lib.state(cx, this)?;
            DecoderState::read(cx, state)?
        }
    };
    let Some(state) = state else {
        return Err(invalid_this(cx));
    };
    // Capture input bounds only after the last `this[kNativeDecoder]` getter has returned,
    // since a getter may resize or detach `chunk`'s backing ArrayBuffer.
    let span = if is_uint8 {
        match ViewBytes::of_uint8(cx, chunk)? {
            Some(span) => span,
            None => ViewBytes::of(cx, chunk)?,
        }
    } else {
        ViewBytes::of(cx, chunk)?
    };
    decode(cx, lib, state, span)
}

/// Fast path for a quiet UTF-8 `StringDecoder` given a small (`<= SMALL`) Uint8Array chunk:
/// reads/writes only the needed state bytes directly via `typed_element`/`typed_put` and uses
/// right-sized stack buffers (8B / 64B / 512B) with zero heap allocation or `string_concat`.
fn fast_utf8_write<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    this: Local<'s>,
    chunk: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let Some(state) = quiet_state(cx, this, lib.record) else {
        return Ok(None);
    };
    // `NUMBER == 6`: a valid int32 proves `state` is non-detached with length >= 7.
    if cx.typed_element(state, NUMBER as u64).as_int32() != Some(UTF8) {
        return Ok(None);
    }
    let len = cx.typed_array_length(chunk)?.unwrap_or(0);
    if len == 0 {
        return Ok(Some(lib.slot(cx, NOTHING)?));
    }
    if len > SMALL as u64 {
        return Ok(None);
    }
    let len = len as usize;
    if len <= 8 {
        let mut tiny = [0u8; 8];
        for (k, dst) in tiny.iter_mut().take(len).enumerate() {
            *dst = cx.typed_element(chunk, k as u64).as_int32().unwrap_or(0) as u8;
        }
        return fast_utf8_bytes(cx, lib, state, tiny.get(..len).unwrap_or_default()).map(Some);
    }
    let buffer = cx.typed_array_buffer(chunk)?;
    let offset = cx.typed_array_byte_offset(chunk)?;
    if !cx.is_shared_array_buffer(buffer) {
        if len <= 64 {
            let mut mid = [0u8; 64];
            if cx.typed_element(state, MISSING as u64).as_int32() == Some(0) {
                let ascii = cx.fill_buffer_bytes(buffer, offset, len as u64, |src| {
                    let dst = mid.get_mut(..len).unwrap_or_default();
                    let n = simd_codec::copy_if_ascii(src, dst);
                    if n == len {
                        true
                    } else {
                        if let (Some(rem_src), Some(rem_dst)) = (src.get(n..), dst.get_mut(n..)) {
                            rem_dst.copy_from_slice(rem_src);
                        }
                        false
                    }
                })?;
                let bytes = mid.get(..len).unwrap_or_default();
                if ascii {
                    return Ok(Some(cx.new_string_latin1(bytes)?.into()));
                }
                return fast_utf8_open_and_decode(cx, lib, state, bytes).map(Some);
            }
            cx.fill_buffer_bytes(buffer, offset, len as u64, |src| {
                if let Some(dst) = mid.get_mut(..len) {
                    dst.copy_from_slice(src);
                }
            })?;
            return fast_utf8_bytes(cx, lib, state, mid.get(..len).unwrap_or_default()).map(Some);
        }
        let mut buf = [0u8; SMALL];
        cx.fill_buffer_bytes(buffer, offset, len as u64, |src| {
            if let Some(dst) = buf.get_mut(..len) {
                dst.copy_from_slice(src);
            }
        })?;
        return fast_utf8_bytes(cx, lib, state, buf.get(..len).unwrap_or_default()).map(Some);
    }
    let mut shared: Vec<u8> = Vec::with_capacity(len);
    cx.read_buffer_bytes(buffer, offset, len as u64, &mut shared)?;
    fast_utf8_bytes(cx, lib, state, &shared).map(Some)
}

/// Handles a non-ASCII UTF-8 chunk (`1..=SMALL`) when `state[MISSING] == 0`.
fn fast_utf8_open_and_decode<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    state: Local<'s>,
    bytes: &[u8],
) -> JsResult<Local<'s>> {
    let (open, misses) = open_at_end(bytes, Enc::Utf8);
    let end = bytes.len() - open;
    if open > 0 {
        let tail = bytes.get(end..).unwrap_or_default();
        for (k, &b) in tail.iter().enumerate() {
            cx.typed_put(state, k as u64, Local::int32(i32::from(b)))?;
        }
        cx.typed_put(state, MISSING as u64, Local::int32(misses as i32))?;
        cx.typed_put(state, BUFFERED as u64, Local::int32(open as i32))?;
    }
    let body = bytes.get(..end).unwrap_or_default();
    if body.is_empty() {
        return lib.slot(cx, NOTHING);
    }
    decode_utf8_head_body(cx, &[], body)
}

/// Decodes `bytes` (`1..=SMALL`) for a UTF-8 `quiet_state` Uint8Array with minimal state I/O.
fn fast_utf8_bytes<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    state: Local<'s>,
    bytes: &[u8],
) -> JsResult<Local<'s>> {
    let missing_i32 = cx
        .typed_element(state, MISSING as u64)
        .as_int32()
        .unwrap_or(0);
    if missing_i32 == 0 {
        if simd_codec::is_ascii(bytes) {
            return Ok(cx.new_string_latin1(bytes)?.into());
        }
        return fast_utf8_open_and_decode(cx, lib, state, bytes);
    }

    let mut missing = usize::try_from(missing_i32).unwrap_or(0);
    let next = bytes.iter().take(missing);
    if let Some(i) = next.copied().position(|b| b & 0xC0 != 0x80) {
        missing = i;
    }
    let part = bytes.get(..missing).unwrap_or(bytes);
    let at = part.len();
    missing -= at;

    let mut have = cx
        .typed_element(state, BUFFERED as u64)
        .as_int32()
        .unwrap_or(0) as u8;
    let mut head_buf = [0u8; 4];
    let prior = usize::from(have).min(4);
    for (k, dst) in head_buf.iter_mut().take(prior).enumerate() {
        *dst = cx.typed_element(state, k as u64).as_int32().unwrap_or(0) as u8;
    }
    for &b in part {
        let idx = usize::from(have);
        if let Some(slot) = head_buf.get_mut(idx) {
            *slot = b;
            cx.typed_put(state, idx as u64, Local::int32(i32::from(b)))?;
        }
        have = have.saturating_add(1);
    }
    let head_len = if missing == 0 {
        let n = usize::from(have).min(4);
        have = 0;
        n
    } else {
        0
    };
    let rest = bytes.get(at..).unwrap_or_default();
    let (body_end, new_missing, new_have) = if rest.is_empty() {
        (at, missing, have)
    } else {
        let (open, misses) = open_at_end(rest, Enc::Utf8);
        let end = bytes.len() - open;
        if open > 0 {
            let tail = bytes.get(end..).unwrap_or_default();
            for (k, &b) in tail.iter().enumerate() {
                cx.typed_put(state, k as u64, Local::int32(i32::from(b)))?;
            }
            (end, misses, open as u8)
        } else {
            (end, missing, have)
        }
    };
    cx.typed_put(state, MISSING as u64, Local::int32(new_missing as i32))?;
    cx.typed_put(state, BUFFERED as u64, Local::int32(i32::from(new_have)))?;

    let head = head_buf.get(..head_len).unwrap_or_default();
    let body = bytes.get(at..body_end).unwrap_or_default();
    if head.is_empty() && body.is_empty() {
        return lib.slot(cx, NOTHING);
    }
    decode_utf8_head_body(cx, head, body)
}

/// Decodes UTF-8 `head` (`0..=4` bytes) followed by `body` (`0..=SMALL` bytes) into one JS string
/// using a right-sized stack UTF-16 buffer (16 / 68 / 516 code units).
fn decode_utf8_head_body<'s>(cx: &mut Cx<'s>, head: &[u8], body: &[u8]) -> JsResult<Local<'s>> {
    if head.is_empty() && simd_codec::is_ascii(body) {
        return Ok(cx.new_string_latin1(body)?.into());
    }
    let total = head.len() + body.len();
    if total <= 16 {
        let mut out = [0u16; 16];
        let n = decode_two_utf8(head, body, &mut out);
        return Ok(cx
            .new_string_utf16(out.get(..n).unwrap_or_default())?
            .into());
    }
    if total <= 68 {
        let mut out = [0u16; 68];
        let n = decode_two_utf8(head, body, &mut out);
        return Ok(cx
            .new_string_utf16(out.get(..n).unwrap_or_default())?
            .into());
    }
    let mut out = [0u16; SMALL + 4];
    let n = decode_two_utf8(head, body, &mut out);
    Ok(cx
        .new_string_utf16(out.get(..n).unwrap_or_default())?
        .into())
}

#[inline]
fn decode_two_utf8(head: &[u8], body: &[u8], out: &mut [u16]) -> usize {
    let mut n = 0;
    if !head.is_empty() {
        n = simd_codec::utf8_to_utf16_lossy_slice(head, out);
    }
    if !body.is_empty()
        && let Some(rest) = out.get_mut(n..)
    {
        n += simd_codec::utf8_to_utf16_lossy_slice(body, rest);
    }
    n
}

/// `ERR_INVALID_THIS`: also for a state that is no view of 7 bytes, with which node ends the process.
#[cold]
fn invalid_this(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    errors::invalid_this(cx, "StringDecoder")
}

/// The state of the decoder `this`, a Uint8Array, if `this` is as the constructor makes it.
#[inline]
fn quiet_state<'s>(cx: &Cx<'s>, this: Local<'s>, record: Local<'s>) -> Option<Local<'s>> {
    let like = cx.dense_element(record.as_object()?, LIKE)?.as_object()?;
    let state = cx.field_of(this, like, 1)?;
    (cx.typed_array_element(state) == Some(UINT8)).then_some(state)
}

/// Byte `i` of that state.
#[inline]
fn quiet_byte<'s>(cx: &Cx<'s>, this: Local<'s>, record: Local<'s>, i: usize) -> Option<i32> {
    let state = quiet_state(cx, this, record)?;
    cx.typed_element(state, i as u64).as_int32()
}

/// `decoder.lastNeed` with no host frame.
struct ShortNeed;

impl HostForm for ShortNeed {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        record: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        quiet_byte(cx, this, record, MISSING).map(Local::int32)
    }
}

/// `decoder.end(buf)` (81).
fn end<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let chunk = args.get(0);
    if chunk.is_undefined() && quiet_byte(cx, this, lib.record, BUFFERED) == Some(0) {
        return lib.slot(cx, NOTHING);
    }
    let first = if chunk.is_undefined() {
        lib.slot(cx, NOTHING)?
    } else {
        call_write(cx, lib, this, chunk)?
    };
    let state = lib.state(cx, this)?;
    let open = byte(cx, state, BUFFERED)?;
    let open = check::compared(cx, open)?;
    if open.is_nan() || open <= 0.0 {
        return Ok(first);
    }
    let state = lib.state(cx, this)?;
    let Some(mut state) = DecoderState::read(cx, state)? else {
        return Err(invalid_this(cx));
    };
    let enc = state.enc();
    let (bytes, n) = state.flush();
    state.write_back(cx)?;
    let rest = small_text(cx, bytes.get(..n).unwrap_or(&bytes), enc)?;
    let first = match first.as_string() {
        Some(s) if cx.string_len(s) == 0 => return Ok(rest),
        Some(s) => s,
        None => {
            let v = cx.to_primitive(first, ep9_vm::ToPrimitiveHint::Default)?;
            cx.to_string(v)?
        }
    };
    let rest = cx.to_string(rest)?;
    Ok(cx.string_concat(first, rest)?.into())
}

/// `this.write(chunk)`.
fn call_write<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    this: Local<'s>,
    chunk: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = cx.get_v(this, "write")?;
    if cx.runs_host(f, write_fn) {
        return write_chunk(cx, lib, this, chunk);
    }
    if !cx.is_callable(f) {
        return Err(cx.throw_type_error("this.write is not a function"));
    }
    cx.call(f, this, &[chunk])
}

/// `decoder.text(buf, offset)` (95).
fn text<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    for i in [MISSING, BUFFERED] {
        let state = lib.state(cx, this)?;
        put_byte(cx, state, i, Local::int32(0))?;
    }
    // `this.write(buf.slice(offset))`: the read of `write` is the first step.
    let write = cx.get_v(this, "write")?;
    let chunk = args.get(0);
    let slice = cx.get_v(chunk, "slice")?;
    if !cx.is_callable(slice) {
        return Err(cx.throw_type_error("buf.slice is not a function"));
    }
    let part = cx.call(slice, chunk, &[args.get(1)])?;
    if !cx.is_callable(write) {
        return Err(cx.throw_type_error("this.write is not a function"));
    }
    cx.call(write, this, &[part])
}

/// `get lastChar()` (103).
fn last_char<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let state = lib.state(cx, this)?;
    if cx.typed_array_element(state).is_none() {
        let shown = cx.shown(state);
        return Err(cx.throw_type_error(&format!(
            "Method %TypedArray%.prototype.subarray called on incompatible receiver {shown}"
        )));
    }
    let subarray = lib.slot(cx, SUBARRAY)?;
    let end = Local::int32(MISSING as i32);
    cx.call(subarray, state, &[Local::int32(0), end])
}

/// `get lastNeed()` (112).
fn last_need<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let state = lib.state(cx, this)?;
    byte(cx, state, MISSING)
}

/// `get lastTotal()` (120).
fn last_total<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let mut sum = 0.0;
    for i in [BUFFERED, MISSING] {
        let state = lib.state(cx, this)?;
        let n = byte(cx, state, i)?;
        sum += cx.to_number(n)?;
    }
    Ok(Local::number(sum))
}

// ---- the bytes -----------------------------------------------------------------------------------

/// The state of a decoder with its place.
struct DecoderState<'s> {
    at: ViewBytes<'s>,
    now: [u8; SIZE],
    old: [u8; SIZE],
}

impl<'s> DecoderState<'s> {
    /// The state in `v` when `v` is already known to be a Uint8Array.
    fn read_uint8(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<DecoderState<'s>>> {
        let Some(at) = ViewBytes::of_uint8(cx, v)? else {
            return Ok(None);
        };
        let at = at.part(0, SIZE as u64);
        if at.room() < SIZE {
            return Ok(None);
        }
        let mut now = [0u8; SIZE];
        at.copy_to(cx, &mut now)?;
        Ok(Some(DecoderState { at, now, old: now }))
    }

    /// The state in the value `v`; `None` if it is no view of 7 bytes.
    fn read(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<DecoderState<'s>>> {
        if !process::is_view(cx, v) {
            return Ok(None);
        }
        let at = ViewBytes::of(cx, v)?.part(0, SIZE as u64);
        if at.room() < SIZE {
            return Ok(None);
        }
        let mut now = [0; SIZE];
        at.copy_to(cx, &mut now)?;
        Ok(Some(DecoderState { at, now, old: now }))
    }

    fn write_back(&self, cx: &mut Cx<'s>) -> JsResult<()> {
        if self.now == self.old {
            return Ok(());
        }
        self.at.write(cx, &self.now)
    }

    fn enc(&self) -> Enc {
        let [.., number] = self.now;
        let known = NAMES.iter().find(|(_, _, n)| *n == number);
        known.map_or(Enc::Latin1, |(enc, _, _)| *enc)
    }
}

/// What one chunk gives: the bytes of the character that it ends, their count, and the place in the chunk of
/// the bytes behind it that make text now.
type Step = ([u8; 4], usize, std::ops::Range<usize>);

impl DecoderState<'_> {
    /// Adds bytes to the open character. (A place behind its 4 bytes: a program wrote the state.)
    fn keep(&mut self, bytes: &[u8]) {
        let [open @ .., _, have, _] = &mut self.now;
        for &b in bytes {
            if let Some(slot) = open.get_mut(usize::from(*have)) {
                *slot = b;
            }
            *have = have.saturating_add(1);
        }
    }

    /// The bytes of the open character, which the state has no more.
    fn take(&mut self) -> ([u8; 4], usize) {
        let [a, b, c, d, _, have, _] = &mut self.now;
        let n = usize::from(std::mem::take(have)).min(4);
        ([*a, *b, *c, *d], n)
    }

    /// node's `StringDecoder::DecodeData` (src/string_decoder.cc) up to the texts.
    fn step(&mut self, data: &[u8]) -> Step {
        let enc = self.enc();
        if matches!(enc, Enc::Ascii | Enc::Latin1 | Enc::Hex) {
            return ([0; 4], 0, 0..data.len());
        }
        let mut head = ([0; 4], 0);
        let mut at = 0;
        let mut missing = usize::from(self.now[MISSING]);
        if missing > 0 {
            if enc == Enc::Utf8 {
                // A byte that should continue the character and does not: it starts a new one.
                let next = data.iter().take(missing);
                if let Some(i) = next.copied().position(|b| b & 0xC0 != 0x80) {
                    missing = i;
                }
            }
            let part = data.get(..missing).unwrap_or(data);
            self.keep(part);
            at = part.len();
            missing -= at;
            self.now[MISSING] = missing as u8;
            if missing == 0 {
                head = self.take();
            }
        }
        let rest = data.get(at..).unwrap_or_default();
        if rest.is_empty() {
            return (head.0, head.1, at..at);
        }
        let (open, misses) = open_at_end(rest, enc);
        let end = data.len() - open;
        if open > 0 {
            self.now[MISSING] = misses as u8;
            self.now[BUFFERED] = 0;
            self.keep(data.get(end..).unwrap_or_default());
        }
        (head.0, head.1, at..end)
    }

    /// node's `StringDecoder::FlushData`: the bytes of the open character.
    fn flush(&mut self) -> ([u8; 4], usize) {
        if self.enc() == Enc::Utf16le && self.now[BUFFERED] % 2 == 1 {
            // A single byte at the end is ignored.
            self.now[BUFFERED] -= 1;
        }
        self.now[MISSING] = 0;
        self.take()
    }
}

/// The count of the bytes at the end of `data` (not empty) that are an open character, and of the bytes that
/// it misses.
fn open_at_end(data: &[u8], enc: Enc) -> (usize, usize) {
    let last = data.last().copied().unwrap_or(0);
    match enc {
        Enc::Utf8 => {
            // The first byte says how long the character should be. With 4 bytes that start none, or with
            // no start at all, the text is no UTF-8: the decode handles it.
            for (have, &b) in (1..4).zip(data.iter().rev()) {
                let size = match b {
                    0x80..=0xBF => continue,
                    0xC0..=0xDF => 2,
                    0xE0..=0xEF => 3,
                    0xF0..=0xF7 => 4,
                    _ => 0,
                };
                return if have < size {
                    (have, size - have)
                } else {
                    (0, 0)
                };
            }
            (0, 0)
        }
        Enc::Utf16le if data.len() % 2 == 1 => (1, 1),
        // The first half of a surrogate pair.
        Enc::Utf16le if last & 0xFC == 0xD8 => (2, 2),
        Enc::Utf16le => (0, 0),
        _ => match data.len() % 3 {
            0 => (0, 0),
            n => (n, 3 - n),
        },
    }
}

/// A chunk up to this size stays on the stack.
const SMALL: usize = 512;

fn decode<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    mut state: DecoderState<'s>,
    span: ViewBytes<'s>,
) -> JsResult<Local<'s>> {
    let enc = state.enc();
    let room = span.room();
    if room == 0 {
        return lib.slot(cx, NOTHING);
    }
    if room > SMALL {
        span.check_text(cx, enc)?;
        let mut bytes: Vec<u8> = span.read(cx)?;
        let (head, n, body) = state.step(&bytes);
        state.write_back(cx)?;
        bytes.truncate(body.end);
        if body.start > 0 {
            bytes.drain(..body.start);
        }
        let body = bytes_text(cx, bytes, enc)?;
        return joined(cx, head.get(..n).unwrap_or(&head), body, enc);
    }
    let mut small = [0u8; SMALL];
    let bytes = small.get_mut(..room).unwrap_or_default();
    span.copy_to(cx, bytes)?;
    let (head, n, body) = state.step(bytes);
    state.write_back(cx)?;
    let head = head.get(..n).unwrap_or_default();
    let body = bytes.get(body).unwrap_or_default();
    if head.is_empty() && body.is_empty() {
        return lib.slot(cx, NOTHING);
    }
    if enc == Enc::Utf8 {
        return decode_utf8_head_body(cx, head, body);
    }
    if enc == Enc::Latin1 && head.is_empty() {
        return Ok(cx.new_string_latin1(body)?.into());
    }
    let body = small_text(cx, body, enc)?;
    joined(cx, head, body, enc)
}

/// The text of `head`, then `body`.
fn joined<'s>(cx: &mut Cx<'s>, head: &[u8], body: Local<'s>, enc: Enc) -> JsResult<Local<'s>> {
    if head.is_empty() {
        return Ok(body);
    }
    let head = small_text(cx, head, enc)?;
    match (head.as_string(), body.as_string()) {
        (Some(head), Some(body)) => Ok(cx.string_concat(head, body)?.into()),
        _ => Ok(head),
    }
}

/// The text of a few bytes.
fn small_text<'s>(cx: &mut Cx<'s>, bytes: &[u8], enc: Enc) -> JsResult<Local<'s>> {
    if enc == Enc::Latin1 || enc == Enc::Utf8 && simd_codec::is_ascii(bytes) {
        return Ok(cx.new_string_latin1(bytes)?.into());
    }
    if enc == Enc::Utf8 && bytes.len() <= 8 {
        let mut out_u16 = [0u16; 8];
        let n = simd_codec::utf8_to_utf16_lossy_slice(bytes, &mut out_u16);
        return Ok(cx
            .new_string_utf16(out_u16.get(..n).unwrap_or_default())?
            .into());
    }
    bytes_text(cx, bytes.to_vec(), enc)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use crate::{Entry, EntryKind, RuntimeOptions, Stdio};

    /// A `[kNativeDecoder]` getter that grows, shrinks, makes OOB, or detaches the input view's
    /// backing ArrayBuffer must be observed before `write()` captures input bounds (matching Node).
    #[test]
    fn state_getter_mutates_chunk_buffer() {
        const CODE: &str = r#"
const { StringDecoder } = process.getBuiltinModule('node:string_decoder');
const sym = (d) => Object.getOwnPropertySymbols(d)[0];

// 1. Grow resizable ArrayBuffer on second getter read.
{
  const d = new StringDecoder('utf8');
  const k = sym(d), real = d[k];
  const ab = new ArrayBuffer(3, { maxByteLength: 8 });
  const u = new Uint8Array(ab);
  u.set([97, 98, 99]);
  let calls = 0;
  Object.defineProperty(d, k, {
    get() {
      calls++;
      if (calls === 2) { ab.resize(4); u[3] = 88; }
      return real;
    },
    configurable: true,
  });
  console.log('grow', JSON.stringify(d.write(u)), calls);
}

// 2. Shrink length-tracking Uint8Array on second getter read.
{
  const d = new StringDecoder('utf8');
  const k = sym(d), real = d[k];
  const ab = new ArrayBuffer(4, { maxByteLength: 8 });
  const u = new Uint8Array(ab);
  u.set([97, 98, 99, 100]);
  let calls = 0;
  Object.defineProperty(d, k, {
    get() {
      calls++;
      if (calls === 2) ab.resize(2);
      return real;
    },
    configurable: true,
  });
  console.log('shrink', JSON.stringify(d.write(u)), calls);
}

// 3. Shrink fixed-length Uint8Array out-of-bounds on second getter read.
{
  const d = new StringDecoder('utf8');
  const k = sym(d), real = d[k];
  const ab = new ArrayBuffer(4, { maxByteLength: 8 });
  const u = new Uint8Array(ab, 0, 4);
  u.set([97, 98, 99, 100]);
  let calls = 0;
  Object.defineProperty(d, k, {
    get() {
      calls++;
      if (calls === 2) ab.resize(2);
      return real;
    },
    configurable: true,
  });
  console.log('oob', JSON.stringify(d.write(u)), calls);
}

// 4. Detach backing ArrayBuffer on second getter read.
{
  const d = new StringDecoder('utf8');
  const k = sym(d), real = d[k];
  const ab = new ArrayBuffer(4);
  const u = new Uint8Array(ab);
  u.set([97, 98, 99, 100]);
  let calls = 0;
  Object.defineProperty(d, k, {
    get() {
      calls++;
      if (calls === 2) ab.transfer();
      return real;
    },
    configurable: true,
  });
  console.log('detach', JSON.stringify(d.write(u)), calls);
}

// 5. Non-view input throws ERR_INVALID_ARG_TYPE before touching getter.
{
  const d = new StringDecoder('utf8');
  const k = sym(d);
  let calls = 0;
  Object.defineProperty(d, k, {
    get() { calls++; return null; },
    configurable: true,
  });
  let code = '';
  try { d.write(123); } catch (e) { code = e.code; }
  console.log('nonview', code, calls);
}
"#;
        let out = Arc::<Mutex<Vec<u8>>>::default();
        let options = RuntimeOptions {
            entry: Entry::Eval {
                code: CODE.into(),
                kind: EntryKind::Script,
            },
            stdio: Stdio::Capture(Arc::clone(&out)),
            ..RuntimeOptions::default()
        };
        let status = crate::run(options);
        let text = out
            .lock()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let want = "\
grow \"abcX\" 2
shrink \"ab\" 2
oob \"\" 2
detach \"\" 2
nonview ERR_INVALID_ARG_TYPE 0
";
        assert_eq!((status, text), (0, want.to_string()));
    }
}

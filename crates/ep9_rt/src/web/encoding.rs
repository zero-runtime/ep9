//! The host functions of `TextEncoder` and `TextDecoder` (map M4 W7 piece P1 ENC): the label
//! table, and the moves of bytes between JS buffers and the codecs of `codec.rs`. The classes
//! are `lib/encoding.js` (a port of node's `lib/internal/encoding.js`, MIT).
//!
//! ```text
//!  lib/encoding.js (the classes, node's checks and codes) ─► n.lookup / n.encode /
//!      n.encodeInto / n.decode / n.state (here) ─► codec.rs
//!  bytes in:  read_bytes   8 bytes per call: get_value_from_buffer(Float64) gives the raw bits
//!                          of any pattern but a NaN (the VM makes a NaN one pattern); a NaN
//!                          word is read again as 2 Uint32
//!  bytes out: write_bytes  8 bytes per call: set_value_in_buffer(Float64), a NaN pattern as
//!                          2 Uint32; a new buffer is all 0, so a 0 word needs no call
//! ```
//!
//! The public `ep9_vm` API has no bulk byte read or write (route W6-HOOKS, HH-10), so a call
//! moves at most 8 bytes: the byte cost of `encode` and `decode` is one host call per 8 bytes.
//! `decode` keeps no JS value in Rust: the state of a stream is a number that the decoder
//! object holds (`codec::State::pack`); `n.decode` leaves the next state in `LAST_STATE` and
//! `n.state()` reads it at once (no JS runs between the two calls).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::Cell;

use ep9_vm::{Args, Cx, ErrorKind, HostFn, IntrinsicId, JsObject, JsResult, Local};

use super::codec::{self, Encoding, Flags, State, Text};
use crate::node::{object_of, run_lib, throw_code};

/// The `K.mods` key of the record of `lib/encoding.js` (`TextEncoder`, `TextDecoder`,
/// `getEncodingFromLabel`): not a module id.
pub(crate) const RECORD: &str = "ep9:encoding";

/// Element types (rows of spec Table 71; `ep9_vm::abi::typed` module docs).
const UINT8: u8 = 1;
const UINT32: u8 = 6;
const FLOAT64: u8 = 11;

/// The byte size of the element type of each Table 71 row.
const ELEMENT_SIZE: [u64; 12] = [1, 1, 1, 2, 2, 4, 4, 8, 8, 2, 4, 8];

/// The `flags` bits of `n.decode` (`lib/encoding.js` sets them).
const FLAG_STREAM: u32 = 1;
const FLAG_FATAL: u32 = 2;
const FLAG_IGNORE_BOM: u32 = 4;

thread_local! {
    /// The state after the last `n.decode` call (read by `n.state()`).
    static LAST_STATE: Cell<u32> = const { Cell::new(0) };
}

/// Makes the record: runs `lib/encoding.js` with its host functions.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 5] = [
        ("lookup", 1, host_lookup),
        ("encode", 1, host_encode),
        ("encodeInto", 2, host_encode_into),
        ("decode", 4, host_decode),
        ("state", 0, host_state),
    ];
    let n = object_of(cx, &table, k.into())?;
    let f = run_lib(
        cx,
        "node:internal/encoding",
        include_str!("lib/encoding.js"),
    )?;
    cx.call(f, Local::undefined(), &[n.into()])
}

/// The encoding name of a label of the WHATWG table (node v24.22.1's `encodings` map, 228
/// labels, the same as encodings.json of the Encoding Standard), or `None`.
pub(crate) fn encoding_of_label(label: &str) -> Option<&'static str> {
    Some(match label {
        "unicode-1-1-utf-8" | "unicode11utf8" | "unicode20utf8" | "utf8" | "utf-8"
        | "x-unicode20utf8" => "utf-8",
        "866" | "cp866" | "csibm866" | "ibm866" => "ibm866",
        "csisolatin2" | "iso-8859-2" | "iso-ir-101" | "iso8859-2" | "iso88592" | "iso_8859-2"
        | "iso_8859-2:1987" | "l2" | "latin2" => "iso-8859-2",
        "csisolatin3" | "iso-8859-3" | "iso-ir-109" | "iso8859-3" | "iso88593" | "iso_8859-3"
        | "iso_8859-3:1988" | "l3" | "latin3" => "iso-8859-3",
        "csisolatin4" | "iso-8859-4" | "iso-ir-110" | "iso8859-4" | "iso88594" | "iso_8859-4"
        | "iso_8859-4:1988" | "l4" | "latin4" => "iso-8859-4",
        "csisolatincyrillic" | "cyrillic" | "iso-8859-5" | "iso-ir-144" | "iso8859-5"
        | "iso88595" | "iso_8859-5" | "iso_8859-5:1988" => "iso-8859-5",
        "arabic" | "asmo-708" | "csiso88596e" | "csiso88596i" | "csisolatinarabic" | "ecma-114"
        | "iso-8859-6" | "iso-8859-6-e" | "iso-8859-6-i" | "iso-ir-127" | "iso8859-6"
        | "iso88596" | "iso_8859-6" | "iso_8859-6:1987" => "iso-8859-6",
        "csisolatingreek" | "ecma-118" | "elot_928" | "greek" | "greek8" | "iso-8859-7"
        | "iso-ir-126" | "iso8859-7" | "iso88597" | "iso_8859-7" | "iso_8859-7:1987"
        | "sun_eu_greek" => "iso-8859-7",
        "csiso88598e" | "csisolatinhebrew" | "hebrew" | "iso-8859-8" | "iso-8859-8-e"
        | "iso-ir-138" | "iso8859-8" | "iso88598" | "iso_8859-8" | "iso_8859-8:1988" | "visual" => {
            "iso-8859-8"
        }
        "csiso88598i" | "iso-8859-8-i" | "logical" => "iso-8859-8-i",
        "csisolatin6" | "iso-8859-10" | "iso-ir-157" | "iso8859-10" | "iso885910" | "l6"
        | "latin6" => "iso-8859-10",
        "iso-8859-13" | "iso8859-13" | "iso885913" => "iso-8859-13",
        "iso-8859-14" | "iso8859-14" | "iso885914" => "iso-8859-14",
        "csisolatin9" | "iso-8859-15" | "iso8859-15" | "iso885915" | "iso_8859-15" | "l9" => {
            "iso-8859-15"
        }
        "iso-8859-16" => "iso-8859-16",
        "cskoi8r" | "koi" | "koi8" | "koi8-r" | "koi8_r" => "koi8-r",
        "koi8-ru" | "koi8-u" => "koi8-u",
        "csmacintosh" | "mac" | "macintosh" | "x-mac-roman" => "macintosh",
        "dos-874" | "iso-8859-11" | "iso8859-11" | "iso885911" | "tis-620" | "windows-874" => {
            "windows-874"
        }
        "cp1250" | "windows-1250" | "x-cp1250" => "windows-1250",
        "cp1251" | "windows-1251" | "x-cp1251" => "windows-1251",
        "ansi_x3.4-1968" | "ascii" | "cp1252" | "cp819" | "csisolatin1" | "ibm819"
        | "iso-8859-1" | "iso-ir-100" | "iso8859-1" | "iso88591" | "iso_8859-1"
        | "iso_8859-1:1987" | "l1" | "latin1" | "us-ascii" | "windows-1252" | "x-cp1252" => {
            "windows-1252"
        }
        "cp1253" | "windows-1253" | "x-cp1253" => "windows-1253",
        "cp1254" | "csisolatin5" | "iso-8859-9" | "iso-ir-148" | "iso8859-9" | "iso88599"
        | "iso_8859-9" | "iso_8859-9:1989" | "l5" | "latin5" | "windows-1254" | "x-cp1254" => {
            "windows-1254"
        }
        "cp1255" | "windows-1255" | "x-cp1255" => "windows-1255",
        "cp1256" | "windows-1256" | "x-cp1256" => "windows-1256",
        "cp1257" | "windows-1257" | "x-cp1257" => "windows-1257",
        "cp1258" | "windows-1258" | "x-cp1258" => "windows-1258",
        "x-mac-cyrillic" | "x-mac-ukrainian" => "x-mac-cyrillic",
        "chinese" | "csgb2312" | "csiso58gb231280" | "gb2312" | "gb_2312" | "gb_2312-80"
        | "gbk" | "iso-ir-58" | "x-gbk" => "gbk",
        "gb18030" => "gb18030",
        "big5" | "big5-hkscs" | "cn-big5" | "csbig5" | "x-x-big5" => "big5",
        "cseucpkdfmtjapanese" | "euc-jp" | "x-euc-jp" => "euc-jp",
        "csiso2022jp" | "iso-2022-jp" => "iso-2022-jp",
        "csshiftjis" | "ms932" | "ms_kanji" | "shift-jis" | "shift_jis" | "sjis"
        | "windows-31j" | "x-sjis" => "shift_jis",
        "cseuckr" | "csksc56011987" | "euc-kr" | "iso-ir-149" | "korean" | "ks_c_5601-1987"
        | "ks_c_5601-1989" | "ksc5601" | "ksc_5601" | "windows-949" => "euc-kr",
        "csiso2022kr" | "hz-gb-2312" | "iso-2022-cn" | "iso-2022-cn-ext" | "iso-2022-kr"
        | "replacement" => "replacement",
        "unicodefffe" | "utf-16be" => "utf-16be",
        "csunicode" | "iso-10646-ucs-2" | "ucs-2" | "unicode" | "unicodefeff" | "utf-16le"
        | "utf-16" => "utf-16le",
        "x-user-defined" => "x-user-defined",
        _ => return None,
    })
}

/// The id of an encoding in `n.decode` (`lib/encoding.js` keeps it per decoder).
fn encoding_of_id(id: f64) -> Option<Encoding> {
    match id as i32 {
        0 => Some(Encoding::Utf8),
        1 => Some(Encoding::Utf16Le),
        2 => Some(Encoding::Utf16Be),
        _ => None,
    }
}

fn encoding_name(e: Encoding) -> &'static str {
    match e {
        Encoding::Utf8 => "utf-8",
        Encoding::Utf16Le => "utf-16le",
        Encoding::Utf16Be => "utf-16be",
    }
}

/// `n.lookup(label)`: the encoding name of `label` (exact: the caller made it lower case and
/// cut the ASCII whitespace, as node), or undefined.
fn host_lookup<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = args.get(0).as_string() else {
        return Ok(Local::undefined());
    };
    let label = cx.to_rust_string(s)?;
    match encoding_of_label(&label) {
        Some(name) => Ok(cx.new_string(name)?.into()),
        None => Ok(Local::undefined()),
    }
}

/// `n.encode(string)`: a new Uint8Array (on a new ArrayBuffer of that length) with the UTF-8
/// bytes of the string (a lone surrogate gives U+FFFD).
fn host_encode<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = args.get(0).as_string() else {
        return Err(cx.throw_type_error("ep9_rt: n.encode needs a string"));
    };
    // ToString of a string is the string; the lossy form gives U+FFFD for a lone surrogate
    // (the USVString conversion of the standard).
    let text = cx.to_rust_string(s)?;
    Ok(new_uint8_array(cx, text.as_bytes())?.into())
}

/// A new Uint8Array of the current realm with `bytes`.
fn new_uint8_array<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> JsResult<Local<'s, JsObject>> {
    let len = bytes.len() as u64;
    let ab_proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let buffer = cx.allocate_array_buffer(ab_proto, len, None)?;
    write_bytes(cx, buffer, 0, bytes, true)?;
    let proto = cx.intrinsic(IntrinsicId::Uint8ArrayPrototype);
    cx.new_typed_array(proto, UINT8, buffer, 0, Some(len))
}

/// `n.encodeInto(src, dest)`: the standard's encodeInto (the caller checked that `src` is a
/// string): `{ read, written }`, or null if `dest` is not a Uint8Array (the caller throws). An
/// out-of-bounds or detached `dest` has room 0.
fn host_encode_into<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(src) = args.get(0).as_string() else {
        return Err(cx.throw_type_error("ep9_rt: n.encodeInto needs a string"));
    };
    let dest = match args.get(1).as_object() {
        Some(d) if cx.typed_array_element(d) == Some(UINT8) => d,
        _ => return Ok(Local::null()),
    };
    let room = cx.typed_array_length(dest)?.unwrap_or(0);
    let room = usize::try_from(room).unwrap_or(usize::MAX);
    let (read, written) = if room == 0 {
        (0, 0)
    } else {
        let flat = cx.flatten(src)?;
        let len = cx.string_len(src);
        // Each code unit gives at least 1 byte; 1 more unit shows a trail surrogate.
        let take = len.min(room.saturating_add(1));
        let mut units: Vec<u16> = Vec::with_capacity(take);
        cx.push_code_units(flat, 0, take, &mut units);
        let (read, bytes) = codec::encode_into_prefix(&units, room);
        let buffer = cx.typed_array_buffer(dest)?;
        let offset = cx.typed_array_byte_offset(dest)?;
        write_bytes(cx, buffer, offset, &bytes, false)?;
        (read, bytes.len())
    };
    let o = cx.new_object();
    cx.create_data_property_or_throw(o, "read", Local::number(read as f64))?;
    cx.create_data_property_or_throw(o, "written", Local::number(written as f64))?;
    Ok(o.into())
}

/// The buffer, byte offset and byte length of a BufferSource (an ArrayBuffer, a
/// SharedArrayBuffer, a TypedArray or a DataView), or `None` for another value. A detached or
/// out-of-bounds view has length 0.
fn buffer_source<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
) -> JsResult<Option<(Local<'s, JsObject>, u64, u64)>> {
    let Some(o) = v.as_object() else {
        return Ok(None);
    };
    if cx.is_array_buffer(o) || cx.is_shared_array_buffer(o) {
        let len = cx.array_buffer_byte_length(o)?;
        return Ok(Some((o, 0, len)));
    }
    if let Some(e) = cx.typed_array_element(o) {
        let size = ELEMENT_SIZE.get(usize::from(e)).copied().unwrap_or(1);
        let Some(n) = cx.typed_array_length(o)? else {
            let b = cx.typed_array_buffer(o)?;
            return Ok(Some((b, 0, 0)));
        };
        let b = cx.typed_array_buffer(o)?;
        let off = cx.typed_array_byte_offset(o)?;
        return Ok(Some((b, off, n.saturating_mul(size))));
    }
    if cx.is_data_view(o) {
        let b = cx.data_view_buffer(o)?;
        let len = cx.data_view_byte_length(o)?;
        let off = cx.data_view_byte_offset(o)?;
        return Ok(Some(match (len, off) {
            (Some(len), Some(off)) => (b, off, len),
            _ => (b, 0, 0),
        }));
    }
    Ok(None)
}

/// `n.decode(input, encodingId, flags, state)`: the text of one `decode` call (undefined
/// `input` is no bytes), or null if `input` is not a BufferSource (the caller throws node's
/// error for its path). A fatal error
/// throws node's `ERR_ENCODING_INVALID_ENCODED_DATA` TypeError. The next state goes to
/// `n.state()`.
fn host_decode<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state_in = args.get(3).as_number().unwrap_or(0.0);
    let state_in = if (0.0..=f64::from(u32::MAX)).contains(&state_in) {
        state_in as u32
    } else {
        0
    };
    LAST_STATE.with(|c| c.set(state_in));
    let Some(enc) = encoding_of_id(args.get(1).as_number().unwrap_or(-1.0)) else {
        return Err(cx.throw_type_error("ep9_rt: n.decode has no such encoding"));
    };
    let bits = args.get(2).as_number().unwrap_or(0.0) as u32;
    let flags = Flags {
        stream: bits & FLAG_STREAM != 0,
        fatal: bits & FLAG_FATAL != 0,
        ignore_bom: bits & FLAG_IGNORE_BOM != 0,
    };
    let input = args.get(0);
    // undefined: the default input of decode (no bytes).
    let source = if input.is_undefined() {
        None
    } else {
        match buffer_source(cx, input)? {
            Some(s) => Some(s),
            None => return Ok(Local::null()),
        }
    };
    let state = State::unpack(state_in);
    let mut bytes: Vec<u8> = Vec::new();
    bytes.extend_from_slice(state.pending());
    if let Some((buffer, offset, len)) = source {
        bytes.reserve(usize::try_from(len).unwrap_or(0));
        read_bytes(cx, buffer, offset, len, &mut bytes)?;
    }
    match codec::decode(enc, state, bytes, flags) {
        Ok((text, next)) => {
            LAST_STATE.with(|c| c.set(next.pack()));
            let s = match &text {
                Text::Utf8(s, skip) => cx.new_string(s.get(*skip..).unwrap_or_default())?,
                Text::Utf16(u, skip) => cx.new_string_utf16(u.get(*skip..).unwrap_or_default())?,
            };
            Ok(s.into())
        }
        Err(next) => {
            LAST_STATE.with(|c| c.set(next.pack()));
            let msg = format!(
                "The encoded data was not valid for encoding {}",
                encoding_name(enc)
            );
            Err(throw_code(
                cx,
                ErrorKind::TypeError,
                &msg,
                "ERR_ENCODING_INVALID_ENCODED_DATA",
            ))
        }
    }
}

/// `n.state()`: the decoder state after the last `n.decode` call.
fn host_state<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(f64::from(LAST_STATE.with(Cell::get))))
}

/// Appends `len` bytes of `buffer` from byte `offset` to `out`, 8 bytes per host call.
pub(crate) fn read_bytes<'s>(
    cx: &mut Cx<'s>,
    buffer: Local<'s, JsObject>,
    offset: u64,
    len: u64,
    out: &mut Vec<u8>,
) -> JsResult<()> {
    let end = offset.saturating_add(len);
    let mut i = offset;
    while i + 8 <= end {
        let v = cx.get_value_from_buffer(buffer, i, FLOAT64, true)?;
        let f = v.as_number().unwrap_or(f64::NAN);
        if f.is_nan() {
            // The VM gives one NaN for every NaN pattern: read the 8 bytes as 2 words.
            for at in [i, i + 4] {
                let w = cx.get_value_from_buffer(buffer, at, UINT32, true)?;
                let w = w.as_number().map_or(0, |n| n as u32);
                out.extend_from_slice(&w.to_le_bytes());
            }
        } else {
            out.extend_from_slice(&f.to_bits().to_le_bytes());
        }
        i += 8;
    }
    while i < end {
        let v = cx.get_value_from_buffer(buffer, i, UINT8, true)?;
        out.push(v.as_number().map_or(0, |n| n as u8));
        i += 1;
    }
    Ok(())
}

/// Writes `bytes` to `buffer` from byte `offset`, 8 bytes per host call. `fresh`: the range
/// is all 0 now (a new buffer), so a 0 word or byte needs no call.
pub(crate) fn write_bytes<'s>(
    cx: &mut Cx<'s>,
    buffer: Local<'s, JsObject>,
    offset: u64,
    bytes: &[u8],
    fresh: bool,
) -> JsResult<()> {
    let (words, rest) = bytes.as_chunks::<8>();
    let mut i = offset;
    for w in words {
        let x = u64::from_le_bytes(*w);
        if !(fresh && x == 0) {
            let f = f64::from_bits(x);
            if f.is_nan() {
                // A NaN pattern would be stored as the VM's one NaN: 2 words.
                let lo = Local::number(f64::from(x as u32));
                let hi = Local::number(f64::from((x >> 32) as u32));
                cx.set_value_in_buffer(buffer, i, UINT32, lo, true)?;
                cx.set_value_in_buffer(buffer, i + 4, UINT32, hi, true)?;
            } else {
                cx.set_value_in_buffer(buffer, i, FLOAT64, Local::number(f), true)?;
            }
        }
        i += 8;
    }
    for &b in rest {
        if !(fresh && b == 0) {
            cx.set_value_in_buffer(buffer, i, UINT8, Local::number(f64::from(b)), true)?;
        }
        i += 1;
    }
    Ok(())
}

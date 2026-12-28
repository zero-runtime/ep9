//! `TextEncoder` and `TextDecoder` (map M4 W7 piece P1 ENC): the label table, and the moves of bytes
//! between JS buffers and the codecs of `codec.rs`. The classes are host functions
//! (`encoding/class.rs`, a port of node's `lib/internal/encoding.js`, MIT).
//!
//! ```text
//!  encoding/class.rs (the classes, node's checks and codes) ─► encode_string / encode_into /
//!      decode_step (here) ─► codec.rs
//!  bytes in:  Cx::read_buffer_bytes, one copy
//!  bytes out: Cx::write_buffer_bytes, one copy
//! ```
//!
//! `decode_step` keeps no JS value and no state in Rust: the state of a stream is a number that the
//! decoder object holds (`codec::State::pack`). It gives the next state back, also for a fatal error,
//! and runs no JS.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Cx, IntrinsicId, JsObject, JsResult, JsStr, JsString, Local};

use super::codec::{self, Encoding, Flags, State, Text};

mod class;

/// The `K.mods` key of the record of the classes (`TextEncoder`, `TextDecoder`): not a module id.
pub(crate) const RECORD: &str = "ep9:encoding";

/// The element type of a Uint8Array (a row of spec Table 71; `ep9_vm::abi::typed` module docs).
const UINT8: u8 = 1;

/// The byte size of the element type of each Table 71 row.
const ELEMENT_SIZE: [u64; 12] = [1, 1, 1, 2, 2, 4, 4, 8, 8, 2, 4, 8];

/// The `flags` bits of [`decode_step`]; the last 2 are node's `CONVERTER_FLAGS_FATAL` and
/// `CONVERTER_FLAGS_IGNORE_BOM`.
const FLAG_STREAM: u32 = 1;
const FLAG_FATAL: u32 = 2;
const FLAG_IGNORE_BOM: u32 = 4;

/// Makes the record of the 2 classes.
pub(crate) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    class::make(cx)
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

/// The encoding with the id `id`, which each decoder object keeps.
fn encoding_of_id(id: f64) -> Option<Encoding> {
    match id as i32 {
        0 => Some(Encoding::Utf8),
        1 => Some(Encoding::Utf16Le),
        2 => Some(Encoding::Utf16Be),
        _ => None,
    }
}

/// A new Uint8Array (on a new ArrayBuffer of that length) with the UTF-8 bytes of `s` (a lone
/// surrogate gives U+FFFD).
fn encode_string<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Local<'s>> {
    // ToString of a string is the string; the lossy form gives U+FFFD for a lone surrogate
    // (the USVString conversion of the standard).
    let text = cx.to_rust_string(s)?;
    Ok(new_uint8_array(cx, text.as_bytes())?.into())
}

/// A new Uint8Array of the current realm with `bytes`.
pub(crate) fn new_uint8_array<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> JsResult<Local<'s, JsObject>> {
    let len = bytes.len() as u64;
    let buffer = new_array_buffer(cx, len)?;
    cx.write_buffer_bytes(buffer, 0, bytes)?;
    uint8_array_on(cx, buffer, len)
}

/// A new ArrayBuffer of the current realm of `len` bytes, all 0.
pub(super) fn new_array_buffer<'s>(cx: &mut Cx<'s>, len: u64) -> JsResult<Local<'s, JsObject>> {
    let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    cx.allocate_array_buffer(proto, len, None)
}

/// A new Uint8Array of the current realm on the `len` bytes of `buffer`.
pub(super) fn uint8_array_on<'s>(
    cx: &mut Cx<'s>,
    buffer: Local<'s, JsObject>,
    len: u64,
) -> JsResult<Local<'s, JsObject>> {
    let proto = cx.intrinsic(IntrinsicId::Uint8ArrayPrototype);
    cx.new_typed_array(proto, UINT8, buffer, 0, Some(len))
}

/// The standard's encodeInto: the counts `read` and `written`, or `None` if `dest` is not a Uint8Array
/// (the caller throws). An out-of-bounds or detached `dest` has room 0.
fn encode_into<'s>(
    cx: &mut Cx<'s>,
    src: Local<'s, JsString>,
    dest: Local<'s>,
) -> JsResult<Option<(usize, usize)>> {
    let dest = match dest.as_object() {
        Some(d) if cx.typed_array_element(d) == Some(UINT8) => d,
        _ => return Ok(None),
    };
    let room = cx.typed_array_length(dest)?.unwrap_or(0);
    let room = usize::try_from(room).unwrap_or(usize::MAX);
    let (read, written) = if room == 0 {
        (0, 0)
    } else {
        let flat = cx.flatten(src)?;
        let len = cx.string_len(src);
        // ASCII: a unit is a byte.
        let ascii = match cx.json_units(flat) {
            JsStr::Latin1(units) => units.get(..len.min(room)).filter(|part| part.is_ascii()),
            JsStr::Utf16(_) => None,
        };
        if let Some(bytes) = ascii.map(<[u8]>::to_vec) {
            let buffer = cx.typed_array_buffer(dest)?;
            let offset = cx.typed_array_byte_offset(dest)?;
            cx.write_buffer_bytes(buffer, offset, &bytes)?;
            return Ok(Some((bytes.len(), bytes.len())));
        }
        // Each code unit gives at least 1 byte; 1 more unit shows a trail surrogate.
        let take = len.min(room.saturating_add(1));
        let mut units: Vec<u16> = Vec::with_capacity(take);
        cx.push_code_units(flat, 0, take, &mut units);
        let (read, bytes) = codec::encode_into_prefix(&units, room);
        let buffer = cx.typed_array_buffer(dest)?;
        let offset = cx.typed_array_byte_offset(dest)?;
        cx.write_buffer_bytes(buffer, offset, &bytes)?;
        (read, bytes.len())
    };
    Ok(Some((read, written)))
}

/// The buffer, byte offset and byte length of a BufferSource (an ArrayBuffer, a
/// SharedArrayBuffer, a TypedArray or a DataView), or `None` for another value. A detached or
/// out-of-bounds view has length 0.
pub(crate) fn buffer_source<'s>(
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

/// What one `decode` call gives; the number is the next state.
enum Decoded<'s> {
    Text(Local<'s, JsString>, u32),
    /// The bytes are not valid and the decoder is fatal: the caller throws.
    Fatal(u32),
    /// The input is no BufferSource (the state stays): the caller throws node's error for its path.
    NoSource,
}

/// One `decode` call of a decoder of `enc` with the flags `bits` and the state `state` (undefined
/// `input` is no bytes). No JS runs in this call.
fn decode_step<'s>(
    cx: &mut Cx<'s>,
    input: Local<'s>,
    enc: Encoding,
    bits: u32,
    state: u32,
) -> JsResult<Decoded<'s>> {
    let flags = Flags {
        stream: bits & FLAG_STREAM != 0,
        fatal: bits & FLAG_FATAL != 0,
        ignore_bom: bits & FLAG_IGNORE_BOM != 0,
    };
    // undefined: the default input of decode (no bytes).
    let source = if input.is_undefined() {
        None
    } else {
        match buffer_source(cx, input)? {
            Some(s) => Some(s),
            None => return Ok(Decoded::NoSource),
        }
    };
    let state = State::unpack(state);
    let mut bytes: Vec<u8> = Vec::new();
    bytes.extend_from_slice(state.pending());
    if let Some((buffer, offset, len)) = source {
        bytes.reserve(usize::try_from(len).unwrap_or(0));
        cx.read_buffer_bytes(buffer, offset, len, &mut bytes)?;
    }
    Ok(match codec::decode(enc, state, bytes, flags) {
        Ok((text, next)) => {
            let text = match &text {
                Text::Utf8(s, skip) => cx.new_string(s.get(*skip..).unwrap_or_default())?,
                Text::Utf16(u, skip) => cx.new_string_utf16(u.get(*skip..).unwrap_or_default())?,
            };
            Decoded::Text(text, next.pack())
        }
        Err(next) => Decoded::Fatal(next.pack()),
    })
}

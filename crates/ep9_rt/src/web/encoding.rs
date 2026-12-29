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

use std::cell::RefCell;

use ep9_platform::simd_codec::{self, Utf8DecodeStatus};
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
            JsStr::Latin1(units) => units
                .get(..len.min(room))
                .filter(|part| simd_codec::is_ascii(part)),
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
    if cx.is_array_buffer(o) || cx.is_shared_array_buffer(o) {
        let len = cx.array_buffer_byte_length(o)?;
        return Ok(Some((o, 0, len)));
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

/// Stack thresholds for direct zero-heap UTF-8 decoding (64B tiny avoids zeroing 1.5 KiB).
const DECODE_TINY: usize = 64;
const DECODE_STACK: usize = 512;

/// Longest JS string (`ep9_vm` `MAX_STRING_LENGTH`).
const MAX_STRING: usize = 0x1FFF_FFE8;

/// Retained capacity caps for thread-local UTF-8 decode scratch buffers.
const SCRATCH_U8_KEEP: usize = 128 * 1024;
const SCRATCH_U16_KEEP: usize = 64 * 1024;

#[derive(Default)]
struct DecodeScratch {
    u8_buf: Vec<u8>,
    u16_buf: Vec<u16>,
}

thread_local! {
    /// Reused buffers for `TextDecoder.decode` UTF-8 output (bytes/u16s only, never JS values).
    static DECODE_SCRATCH: RefCell<DecodeScratch> = RefCell::new(DecodeScratch::default());
}

/// Outcome of decoding a UTF-8 byte slice into either Latin-1 (pure ASCII) or UTF-16 output.
/// For `Ascii(arg, state)`, `arg` is the byte length on the stack path or the scratch lead offset
/// on the scratch path.
enum Utf8FastOutcome {
    Empty(State),
    Ascii(usize, State),
    Utf16(usize, State),
    Fatal(State),
    TooLong,
}

/// Reserves room in `buf` and picks a small prefix offset (`0` or `128`) for large (`>= 4096`)
/// buffers so `new_string_latin1` avoids `ep9_platform::copy::is_near` (LOS string data sits at
/// `page + 80`) and 4K-aliasing on x86-64.
#[inline]
fn scratch_pad(buf: &mut Vec<u8>, need: usize) -> usize {
    buf.clear();
    if need < 4096 {
        return 0;
    }
    buf.reserve(need.saturating_add(128));
    let dist = 80usize.wrapping_sub(buf.as_ptr().addr()) & 4095;
    if dist < 64 { 128 } else { 0 }
}

/// Strips a leading UTF-8 BOM when applicable, returning `(remaining_bytes, had_bom)`.
#[inline]
fn strip_bom(src: &[u8], state: State, flags: Flags) -> (&[u8], bool) {
    if !flags.ignore_bom && !state.bom_seen() && src.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (src.get(3..).unwrap_or_default(), true)
    } else {
        (src, false)
    }
}

/// Computes the updated `bom_seen` bit matching `codec::bom_rule`: unchanged when `ignore_bom` is
/// set, otherwise set once any scalar (including a stripped leading BOM) has been seen.
#[inline]
fn next_bom_seen(state: State, flags: Flags, emitted_any: bool) -> bool {
    if flags.ignore_bom {
        state.bom_seen()
    } else {
        state.bom_seen() || emitted_any
    }
}

/// Decodes a UTF-8 slice into stack buffers (pure ASCII -> `dst_u8`, else -> `dst_u16`).
fn decode_utf8_stack(
    src: &[u8],
    state: State,
    flags: Flags,
    dst_u8: &mut [u8],
    dst_u16: &mut [u16],
) -> Utf8FastOutcome {
    let (data, had_bom) = strip_bom(src, state, flags);
    if data.is_empty() {
        let bom_seen = next_bom_seen(state, flags, had_bom);
        return Utf8FastOutcome::Empty(state.finish_utf8(&[], bom_seen, flags.stream));
    }
    let ascii_len = if data.first().is_some_and(|&b| b < 0x80) {
        simd_codec::copy_if_ascii(data, dst_u8)
    } else {
        0
    };
    if ascii_len == data.len() {
        let bom_seen = next_bom_seen(state, flags, true);
        return Utf8FastOutcome::Ascii(ascii_len, state.finish_utf8(&[], bom_seen, flags.stream));
    }
    if ascii_len > 0
        && let (Some(src_a), Some(dst_a)) = (dst_u8.get(..ascii_len), dst_u16.get_mut(..ascii_len))
    {
        for (d, &b) in dst_a.iter_mut().zip(src_a) {
            *d = u16::from(b);
        }
    }
    let rest_in = data.get(ascii_len..).unwrap_or_default();
    let rest_out = dst_u16.get_mut(ascii_len..).unwrap_or_default();
    match simd_codec::utf8_to_utf16_into_slice(rest_in, rest_out, flags.fatal, flags.stream) {
        Utf8DecodeStatus::Ok {
            written,
            pending,
            pending_len,
        } => {
            let total = ascii_len + written;
            let bom_seen = next_bom_seen(state, flags, had_bom || total > 0);
            let pend = pending.get(..usize::from(pending_len)).unwrap_or_default();
            let next = state.finish_utf8(pend, bom_seen, flags.stream);
            if total == 0 {
                Utf8FastOutcome::Empty(next)
            } else {
                Utf8FastOutcome::Utf16(total, next)
            }
        }
        Utf8DecodeStatus::Fatal => Utf8FastOutcome::Fatal(state.on_fatal(flags.stream)),
    }
}

/// Returns `true` if `(b0, b1)` is a valid 2-byte prefix of a 4-byte UTF-8 sequence.
#[inline]
fn is_valid_utf8_4byte_prefix2(b0: u8, b1: u8) -> bool {
    match b0 {
        0xF0 => (0x90..=0xBF).contains(&b1),
        0xF1..=0xF3 => (0x80..=0xBF).contains(&b1),
        0xF4 => (0x80..=0x8F).contains(&b1),
        _ => false,
    }
}

/// Returns `true` if `(b0, b1)` is a valid 2-byte prefix of a 3-byte or 4-byte UTF-8 sequence.
#[inline]
fn is_valid_utf8_2byte_prefix(b0: u8, b1: u8) -> bool {
    match b0 {
        0xE0 => (0xA0..=0xBF).contains(&b1),
        0xED => (0x80..=0x9F).contains(&b1),
        0xE1..=0xEC | 0xEE..=0xEF => (0x80..=0xBF).contains(&b1),
        _ => is_valid_utf8_4byte_prefix2(b0, b1),
    }
}

/// Returns `true` if `data` is valid UTF-8 for a `fatal: true` decode (allowing a valid
/// incomplete trailing sequence of 1..=3 bytes when `stream` is true).
fn is_valid_utf8_fatal(data: &[u8], stream: bool) -> bool {
    if !stream {
        return simd_codec::is_utf8(data);
    }
    let len = data.len();
    let trim = if let Some(&b0) = data.last()
        && (0xC2..=0xF4).contains(&b0)
    {
        1
    } else if len >= 2
        && let (Some(&b0), Some(&b1)) = (data.get(len - 2), data.get(len - 1))
        && is_valid_utf8_2byte_prefix(b0, b1)
    {
        2
    } else if len >= 3
        && let (Some(&b0), Some(&b1), Some(&b2)) =
            (data.get(len - 3), data.get(len - 2), data.get(len - 1))
        && is_valid_utf8_4byte_prefix2(b0, b1)
        && (0x80..=0xBF).contains(&b2)
    {
        3
    } else {
        0
    };
    simd_codec::is_utf8(data.get(..len - trim).unwrap_or_default())
}

/// Returns `true` if decoding `data` (with WHATWG maximal-subpart replacement when non-fatal)
/// produces more than `limit` UTF-16 code units, without allocating output memory. Only called
/// when `data.len() > MAX_STRING`.
fn utf8_decoded_utf16_len_exceeds(data: &[u8], stream: bool, limit: usize) -> bool {
    let len = data.len();
    let mut i = 0usize;
    let mut units = 0usize;
    while i < len {
        let Some(&b0) = data.get(i) else {
            break;
        };
        if b0 < 0x80 {
            i += 1;
            units += 1;
        } else if (0xC2..=0xDF).contains(&b0) {
            let Some(&b1) = data.get(i + 1) else {
                if !stream {
                    units += 1;
                }
                break;
            };
            i += if b1 & 0xC0 == 0x80 { 2 } else { 1 };
            units += 1;
        } else if (0xE0..=0xEF).contains(&b0) {
            let (lo, hi) = match b0 {
                0xE0 => (0xA0, 0xBF),
                0xED => (0x80, 0x9F),
                _ => (0x80, 0xBF),
            };
            let Some(&b1) = data.get(i + 1) else {
                if !stream {
                    units += 1;
                }
                break;
            };
            if !(lo..=hi).contains(&b1) {
                i += 1;
                units += 1;
            } else {
                let Some(&b2) = data.get(i + 2) else {
                    if !stream {
                        units += 1;
                    }
                    break;
                };
                i += if b2 & 0xC0 == 0x80 { 3 } else { 2 };
                units += 1;
            }
        } else if (0xF0..=0xF4).contains(&b0) {
            let (lo, hi) = match b0 {
                0xF0 => (0x90, 0xBF),
                0xF4 => (0x80, 0x8F),
                _ => (0x80, 0xBF),
            };
            let Some(&b1) = data.get(i + 1) else {
                if !stream {
                    units += 1;
                }
                break;
            };
            if !(lo..=hi).contains(&b1) {
                i += 1;
                units += 1;
            } else {
                let Some(&b2) = data.get(i + 2) else {
                    if !stream {
                        units += 1;
                    }
                    break;
                };
                if b2 & 0xC0 != 0x80 {
                    i += 2;
                    units += 1;
                } else {
                    let Some(&b3) = data.get(i + 3) else {
                        if !stream {
                            units += 1;
                        }
                        break;
                    };
                    if b3 & 0xC0 == 0x80 {
                        i += 4;
                        units += 2;
                    } else {
                        i += 3;
                        units += 1;
                    }
                }
            }
        } else {
            i += 1;
            units += 1;
        }
        if units > limit {
            return true;
        }
    }
    units > limit
}

/// Finishes a UTF-8 -> UTF-16 decode of `rest` appended after `ascii_len` already-widened units.
fn finish_utf16_decode(
    rest: &[u8],
    ascii_len: usize,
    had_bom: bool,
    state: State,
    flags: Flags,
    u16_buf: &mut Vec<u16>,
) -> Utf8FastOutcome {
    match simd_codec::utf8_to_utf16_into_vec(rest, u16_buf, flags.fatal, flags.stream) {
        Utf8DecodeStatus::Ok {
            written,
            pending,
            pending_len,
        } => {
            let total = ascii_len + written;
            let bom_seen = next_bom_seen(state, flags, had_bom || total > 0);
            let pend = pending.get(..usize::from(pending_len)).unwrap_or_default();
            let next = state.finish_utf8(pend, bom_seen, flags.stream);
            if total == 0 {
                Utf8FastOutcome::Empty(next)
            } else {
                Utf8FastOutcome::Utf16(total, next)
            }
        }
        Utf8DecodeStatus::Fatal => Utf8FastOutcome::Fatal(state.on_fatal(flags.stream)),
    }
}

/// Decodes a UTF-8 slice into scratch `Vec<u8>` / `Vec<u16>` (single pass, zero input copy).
fn decode_utf8_scratch(
    src: &[u8],
    state: State,
    flags: Flags,
    u8_buf: &mut Vec<u8>,
    u16_buf: &mut Vec<u16>,
) -> Utf8FastOutcome {
    let (data, had_bom) = strip_bom(src, state, flags);
    if data.is_empty() {
        let bom_seen = next_bom_seen(state, flags, had_bom);
        return Utf8FastOutcome::Empty(state.finish_utf8(&[], bom_seen, flags.stream));
    }
    if data.len() > SCRATCH_U8_KEEP {
        // Large inputs (> 128 KiB): classify before allocating output scratch so mixed,
        // malformed, or oversized inputs never materialize unnecessary buffers.
        if simd_codec::is_ascii(data) {
            if data.len() > MAX_STRING {
                return Utf8FastOutcome::TooLong;
            }
            let pad = scratch_pad(u8_buf, data.len());
            if pad > 0 {
                u8_buf.resize(pad, 0);
            }
            u8_buf.extend_from_slice(data);
            let bom_seen = next_bom_seen(state, flags, true);
            return Utf8FastOutcome::Ascii(pad, state.finish_utf8(&[], bom_seen, flags.stream));
        }
        if flags.fatal && !is_valid_utf8_fatal(data, flags.stream) {
            return Utf8FastOutcome::Fatal(state.on_fatal(flags.stream));
        }
        if data.len() > MAX_STRING && utf8_decoded_utf16_len_exceeds(data, flags.stream, MAX_STRING)
        {
            return Utf8FastOutcome::TooLong;
        }
        u16_buf.clear();
        return finish_utf16_decode(data, 0, had_bom, state, flags, u16_buf);
    }
    let mut pad = 0;
    let ascii_len = if data.first().is_some_and(|&b| b < 0x80) {
        pad = scratch_pad(u8_buf, data.len());
        if pad > 0 {
            u8_buf.resize(pad, 0);
        }
        simd_codec::copy_if_ascii_vec(data, u8_buf)
    } else {
        0
    };
    if ascii_len == data.len() {
        let bom_seen = next_bom_seen(state, flags, true);
        return Utf8FastOutcome::Ascii(pad, state.finish_utf8(&[], bom_seen, flags.stream));
    }
    u16_buf.clear();
    if ascii_len > 0 {
        u16_buf.reserve(data.len());
        u16_buf.extend(
            u8_buf
                .get(pad..)
                .unwrap_or_default()
                .iter()
                .map(|&b| u16::from(b)),
        );
    }
    let rest = data.get(ascii_len..).unwrap_or_default();
    finish_utf16_decode(rest, ascii_len, had_bom, state, flags, u16_buf)
}

/// Decodes a UTF-8 slice from `DECODE_SCRATCH` into a JS string (ASCII -> `new_string_latin1`,
/// else -> `new_string_utf16`) and shrinks oversized scratch capacity on both success and error.
fn finish_utf8_scratch<'s>(
    cx: &mut Cx<'s>,
    src_run: impl FnOnce(&mut Cx<'s>, &mut Vec<u8>, &mut Vec<u16>) -> JsResult<Utf8FastOutcome>,
) -> JsResult<Decoded<'s>> {
    DECODE_SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut sc) => {
            let DecodeScratch { u8_buf, u16_buf } = &mut *sc;
            let res = match src_run(cx, u8_buf, u16_buf) {
                Ok(Utf8FastOutcome::Empty(next)) => cx
                    .new_string_latin1(&[])
                    .map(|s| Decoded::Text(s, next.pack())),
                Ok(Utf8FastOutcome::Ascii(pad, next)) => cx
                    .new_string_latin1(u8_buf.get(pad..).unwrap_or_default())
                    .map(|s| Decoded::Text(s, next.pack())),
                Ok(Utf8FastOutcome::Utf16(_, next)) => cx
                    .new_string_utf16(u16_buf)
                    .map(|s| Decoded::Text(s, next.pack())),
                Ok(Utf8FastOutcome::Fatal(next)) => Ok(Decoded::Fatal(next.pack())),
                Ok(Utf8FastOutcome::TooLong) => Err(cx.throw_range_error("Invalid string length")),
                Err(t) => Err(t),
            };
            if u8_buf.capacity() > SCRATCH_U8_KEEP {
                u8_buf.clear();
                u8_buf.shrink_to_fit();
            }
            if u16_buf.capacity() > SCRATCH_U16_KEEP {
                u16_buf.clear();
                u16_buf.shrink_to_fit();
            }
            res
        }
        Err(_) => {
            let mut u8_buf: Vec<u8> = Vec::new();
            let mut u16_buf: Vec<u16> = Vec::new();
            let outcome = src_run(cx, &mut u8_buf, &mut u16_buf)?;
            match outcome {
                Utf8FastOutcome::Empty(next) => {
                    Ok(Decoded::Text(cx.new_string_latin1(&[])?, next.pack()))
                }
                Utf8FastOutcome::Ascii(pad, next) => Ok(Decoded::Text(
                    cx.new_string_latin1(u8_buf.get(pad..).unwrap_or_default())?,
                    next.pack(),
                )),
                Utf8FastOutcome::Utf16(_, next) => {
                    Ok(Decoded::Text(cx.new_string_utf16(&u16_buf)?, next.pack()))
                }
                Utf8FastOutcome::Fatal(next) => Ok(Decoded::Fatal(next.pack())),
                Utf8FastOutcome::TooLong => Err(cx.throw_range_error("Invalid string length")),
            }
        }
    })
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

    // Direct zero-copy UTF-8 fast path when non-shared and no pending bytes from a prior chunk.
    if enc == Encoding::Utf8 && state.pending().is_empty() {
        let Some((buffer, offset, len)) = source else {
            let next = if flags.stream {
                state
            } else {
                State::default()
            };
            return Ok(Decoded::Text(cx.new_string_latin1(&[])?, next.pack()));
        };
        if len == 0 {
            let next = if flags.stream {
                state
            } else {
                State::default()
            };
            return Ok(Decoded::Text(cx.new_string_latin1(&[])?, next.pack()));
        }
        if !cx.is_shared_array_buffer(buffer) {
            if len <= DECODE_TINY as u64 {
                let mut dst_u8 = [0u8; DECODE_TINY];
                let mut dst_u16 = [0u16; DECODE_TINY];
                let outcome = cx.fill_buffer_bytes(buffer, offset, len, |src| {
                    decode_utf8_stack(src, state, flags, &mut dst_u8, &mut dst_u16)
                })?;
                return match outcome {
                    Utf8FastOutcome::Empty(next) => {
                        Ok(Decoded::Text(cx.new_string_latin1(&[])?, next.pack()))
                    }
                    Utf8FastOutcome::Ascii(n, next) => Ok(Decoded::Text(
                        cx.new_string_latin1(dst_u8.get(..n).unwrap_or_default())?,
                        next.pack(),
                    )),
                    Utf8FastOutcome::Utf16(n, next) => Ok(Decoded::Text(
                        cx.new_string_utf16(dst_u16.get(..n).unwrap_or_default())?,
                        next.pack(),
                    )),
                    Utf8FastOutcome::Fatal(next) => Ok(Decoded::Fatal(next.pack())),
                    Utf8FastOutcome::TooLong => Err(cx.throw_range_error("Invalid string length")),
                };
            }
            if len <= DECODE_STACK as u64 {
                let mut dst_u8 = [0u8; DECODE_STACK];
                let mut dst_u16 = [0u16; DECODE_STACK];
                let outcome = cx.fill_buffer_bytes(buffer, offset, len, |src| {
                    decode_utf8_stack(src, state, flags, &mut dst_u8, &mut dst_u16)
                })?;
                return match outcome {
                    Utf8FastOutcome::Empty(next) => {
                        Ok(Decoded::Text(cx.new_string_latin1(&[])?, next.pack()))
                    }
                    Utf8FastOutcome::Ascii(n, next) => Ok(Decoded::Text(
                        cx.new_string_latin1(dst_u8.get(..n).unwrap_or_default())?,
                        next.pack(),
                    )),
                    Utf8FastOutcome::Utf16(n, next) => Ok(Decoded::Text(
                        cx.new_string_utf16(dst_u16.get(..n).unwrap_or_default())?,
                        next.pack(),
                    )),
                    Utf8FastOutcome::Fatal(next) => Ok(Decoded::Fatal(next.pack())),
                    Utf8FastOutcome::TooLong => Err(cx.throw_range_error("Invalid string length")),
                };
            }
            return finish_utf8_scratch(cx, |cx, u8_buf, u16_buf| {
                cx.fill_buffer_bytes(buffer, offset, len, |src| {
                    decode_utf8_scratch(src, state, flags, u8_buf, u16_buf)
                })
            });
        }
    }

    let mut bytes: Vec<u8> = Vec::new();
    bytes.extend_from_slice(state.pending());
    if let Some((buffer, offset, len)) = source {
        bytes.reserve(usize::try_from(len).unwrap_or(0));
        cx.read_buffer_bytes(buffer, offset, len, &mut bytes)?;
    }
    if enc == Encoding::Utf8 {
        if bytes.len() > SCRATCH_U8_KEEP {
            // Large owned snapshot (e.g. SharedArrayBuffer): pass ASCII straight to the VM
            // without duplicating into `u8_buf`, and reject fatal invalid input before reserving
            // `u16_buf`.
            let (data, had_bom) = strip_bom(&bytes, state, flags);
            if data.is_empty() {
                let bom_seen = next_bom_seen(state, flags, had_bom);
                let next = state.finish_utf8(&[], bom_seen, flags.stream);
                return Ok(Decoded::Text(cx.new_string_latin1(&[])?, next.pack()));
            }
            if simd_codec::is_ascii(data) {
                if data.len() > MAX_STRING {
                    return Err(cx.throw_range_error("Invalid string length"));
                }
                let bom_seen = next_bom_seen(state, flags, true);
                let next = state.finish_utf8(&[], bom_seen, flags.stream);
                return Ok(Decoded::Text(cx.new_string_latin1(data)?, next.pack()));
            }
            if flags.fatal && !is_valid_utf8_fatal(data, flags.stream) {
                return Ok(Decoded::Fatal(state.on_fatal(flags.stream).pack()));
            }
            if data.len() > MAX_STRING
                && utf8_decoded_utf16_len_exceeds(data, flags.stream, MAX_STRING)
            {
                return Err(cx.throw_range_error("Invalid string length"));
            }
            return finish_utf8_scratch(cx, |_cx, _u8_buf, u16_buf| {
                u16_buf.clear();
                Ok(finish_utf16_decode(data, 0, had_bom, state, flags, u16_buf))
            });
        }
        return finish_utf8_scratch(cx, |_cx, u8_buf, u16_buf| {
            Ok(decode_utf8_scratch(&bytes, state, flags, u8_buf, u16_buf))
        });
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

#[cfg(test)]
mod tests {
    use ep9_vm::{Isolate, IsolateConfig};

    use super::*;

    /// Oversized scratch buffers must be reclaimed even when `finish_utf8_scratch` fails (e.g.,
    /// when `src_run` or string allocation returns an error).
    #[test]
    fn scratch_buffers_shrink_on_error() {
        let res = Isolate::new(IsolateConfig::default()).map(|mut iso| {
            iso.with_cx(|cx| {
                let err = finish_utf8_scratch(cx, |cx, u8_buf, u16_buf| {
                    u8_buf.reserve(SCRATCH_U8_KEEP + 4096);
                    u16_buf.reserve(SCRATCH_U16_KEEP + 4096);
                    Err(cx.throw_range_error("injected failure"))
                });
                DECODE_SCRATCH.with(|cell| {
                    let sc = cell.borrow();
                    assert!(sc.u8_buf.capacity() <= SCRATCH_U8_KEEP);
                    assert!(sc.u16_buf.capacity() <= SCRATCH_U16_KEEP);
                });
                match err {
                    Ok(_) => Ok(()),
                    Err(t) => Err(t),
                }
            })
        });
        assert!(matches!(res, Ok(Err(_))));
    }

    /// `is_valid_utf8_fatal` must agree with `utf8_to_utf16_into_vec(..., fatal=true, stream)` on
    /// every valid, invalid, and incomplete trailing UTF-8 sequence.
    #[test]
    fn valid_utf8_fatal_matches_decoder() {
        let tails: &[&[u8]] = &[
            b"",
            b"a",
            "你".as_bytes(),
            "😀".as_bytes(),
            &[0x80],
            &[0xC0],
            &[0xC1],
            &[0xC2],
            &[0xDF],
            &[0xE0],
            &[0xE0, 0x80],
            &[0xE0, 0x9F],
            &[0xE0, 0xA0],
            &[0xE0, 0xBF],
            &[0xED],
            &[0xED, 0x80],
            &[0xED, 0x9F],
            &[0xED, 0xA0],
            &[0xED, 0xBF],
            &[0xEE, 0x80],
            &[0xF0],
            &[0xF0, 0x8F],
            &[0xF0, 0x90],
            &[0xF0, 0x8F, 0x80],
            &[0xF0, 0x90, 0x80],
            &[0xF0, 0x90, 0x41],
            &[0xF4],
            &[0xF4, 0x8F],
            &[0xF4, 0x90],
            &[0xF4, 0x8F, 0x80],
            &[0xF4, 0x90, 0x80],
            &[0xF5],
            &[0xFF],
            &[0xE2, 0x82, 0xC2],
            &[0xF0, 0xE2, 0x82],
        ];
        for &prefix in &[&b""[..], b"hello", "你好".as_bytes(), &[0xFF]] {
            for &tail in tails {
                let mut v: Vec<u8> = prefix.to_vec();
                v.extend_from_slice(tail);
                for stream in [false, true] {
                    let mut out: Vec<u16> = Vec::new();
                    let want = !matches!(
                        simd_codec::utf8_to_utf16_into_vec(&v, &mut out, true, stream),
                        Utf8DecodeStatus::Fatal
                    );
                    assert_eq!(
                        is_valid_utf8_fatal(&v, stream),
                        want,
                        "mismatch prefix={prefix:02x?} tail={tail:02x?} stream={stream}"
                    );
                    let mut lossy_out: Vec<u16> = Vec::new();
                    if let Utf8DecodeStatus::Ok { written, .. } =
                        simd_codec::utf8_to_utf16_into_vec(&v, &mut lossy_out, false, stream)
                    {
                        assert!(!utf8_decoded_utf16_len_exceeds(&v, stream, written));
                        if written > 0 {
                            assert!(utf8_decoded_utf16_len_exceeds(&v, stream, written - 1));
                        }
                    }
                }
            }
        }
    }

    /// Large (`> SCRATCH_U8_KEEP`) mostly-ASCII inputs with a late invalid byte must reject
    /// before allocating either `u8_buf` or `u16_buf`, and large mixed inputs must not allocate
    /// `u8_buf`.
    #[test]
    fn large_fatal_and_mixed_avoid_double_scratch() {
        let mut big: Vec<u8> = vec![b'a'; SCRATCH_U8_KEEP + 4096];
        if let Some(last) = big.last_mut() {
            *last = 0xFF;
        }
        let mut u8_buf: Vec<u8> = Vec::new();
        let mut u16_buf: Vec<u16> = Vec::new();
        for stream in [false, true] {
            let flags = Flags {
                fatal: true,
                ignore_bom: false,
                stream,
            };
            let out = decode_utf8_scratch(&big, State::default(), flags, &mut u8_buf, &mut u16_buf);
            assert!(matches!(out, Utf8FastOutcome::Fatal(_)));
            assert_eq!(u8_buf.capacity(), 0);
            assert_eq!(u16_buf.capacity(), 0);
        }
        // Valid mixed input > SCRATCH_U8_KEEP: only `u16_buf` is allocated, never `u8_buf`.
        let mut mixed: Vec<u8> = vec![b'a'; SCRATCH_U8_KEEP + 4096];
        mixed.extend_from_slice("你".as_bytes());
        let flags = Flags {
            fatal: true,
            ignore_bom: false,
            stream: false,
        };
        let out = decode_utf8_scratch(&mixed, State::default(), flags, &mut u8_buf, &mut u16_buf);
        assert!(matches!(out, Utf8FastOutcome::Utf16(n, _) if n == SCRATCH_U8_KEEP + 4097));
        assert_eq!(u8_buf.capacity(), 0);
    }

    /// End-to-end JS check for large (`> SCRATCH_U8_KEEP`) SharedArrayBuffer inputs (pure ASCII,
    /// mixed UTF-8, and late-byte fatal errors in streaming and non-streaming modes).
    #[test]
    fn large_shared_array_buffer_decode() {
        use std::sync::{Arc, Mutex};

        use crate::{Entry, EntryKind, RuntimeOptions, Stdio};

        const CODE: &str = r#"
const N = 200 * 1024;
const sab = new SharedArrayBuffer(N);
const u = new Uint8Array(sab);
u.fill(0x61);

const d = new TextDecoder('utf-8', { fatal: true });
console.log('ascii', d.decode(u).length);

u[N - 1] = 0xFF;
let errs = 0;
for (const stream of [false, true]) {
  try { new TextDecoder('utf-8', { fatal: true }).decode(u, { stream }); }
  catch (e) { if (e instanceof TypeError) errs++; }
}
console.log('fatal', errs);

// Valid incomplete 3-byte prefix at the end of a large streaming SAB chunk.
u[N - 2] = 0xE4;
u[N - 1] = 0xBD;
const ds = new TextDecoder('utf-8', { fatal: true });
const p1 = ds.decode(u, { stream: true });
const p2 = ds.decode(new Uint8Array([0xA0]));
console.log('stream', p1.length, p2);
"#;
        let out = Arc::<Mutex<Vec<u8>>>::default();
        let status = crate::run(RuntimeOptions {
            entry: Entry::Eval {
                code: CODE.into(),
                kind: EntryKind::Script,
            },
            stdio: Stdio::Capture(Arc::clone(&out)),
            ..RuntimeOptions::default()
        });
        let text = out
            .lock()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        assert_eq!(
            (status, text),
            (0, "ascii 204800\nfatal 2\nstream 204798 你\n".to_string())
        );
    }

    /// Flipping writable `kIgnoreBOM` from true to false mid-stream must preserve `bom_seen` as
    /// false across tiny, stack, scratch, and large shared/non-shared UTF-8 fast paths.
    #[test]
    fn ignore_bom_change_mid_stream_strips_next_bom() {
        use std::sync::{Arc, Mutex};

        use crate::{Entry, EntryKind, RuntimeOptions, Stdio};

        const CODE: &str = r#"
function check(label, chunk) {
  const d = new TextDecoder('utf-8', { ignoreBOM: true });
  const kIgnore = Object.getOwnPropertySymbols(d).find((s) => s.description === 'kIgnoreBOM');
  d.decode(chunk, { stream: true });
  d[kIgnore] = false;
  const next = d.decode(new Uint8Array([0xEF, 0xBB, 0xBF, 0x42]));
  console.log(label, next === 'B', next.charCodeAt(0));
}

// Tiny stack (<= 64B) ASCII & UTF-8
check('tiny-ascii', new Uint8Array([0x41]));
check('tiny-cjk', new Uint8Array([0xE4, 0xBD, 0xA0]));

// Medium stack (65..=512B) ASCII & UTF-8
const medAscii = new Uint8Array(200).fill(0x41);
check('stack-ascii', medAscii);
const medMixed = new Uint8Array(200).fill(0x41);
medMixed.set([0xE4, 0xBD, 0xA0], 100);
check('stack-mixed', medMixed);

// Scratch (513B..=128KiB) ASCII & UTF-8
const scrAscii = new Uint8Array(2048).fill(0x41);
check('scratch-ascii', scrAscii);
const scrMixed = new Uint8Array(2048).fill(0x41);
scrMixed.set([0xE4, 0xBD, 0xA0], 1000);
check('scratch-mixed', scrMixed);

// Large (> 128KiB) ArrayBuffer & SharedArrayBuffer ASCII & mixed
const bigAscii = new Uint8Array(200 * 1024).fill(0x41);
check('big-ab-ascii', bigAscii);
const bigSab = new Uint8Array(new SharedArrayBuffer(200 * 1024));
bigSab.fill(0x41);
check('big-sab-ascii', bigSab);
bigSab.set([0xE4, 0xBD, 0xA0], 100);
check('big-sab-mixed', bigSab);
"#;
        let out = Arc::<Mutex<Vec<u8>>>::default();
        let status = crate::run(RuntimeOptions {
            entry: Entry::Eval {
                code: CODE.into(),
                kind: EntryKind::Script,
            },
            stdio: Stdio::Capture(Arc::clone(&out)),
            ..RuntimeOptions::default()
        });
        let text = out
            .lock()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let want = "\
tiny-ascii true 66
tiny-cjk true 66
stack-ascii true 66
stack-mixed true 66
scratch-ascii true 66
scratch-mixed true 66
big-ab-ascii true 66
big-sab-ascii true 66
big-sab-mixed true 66
";
        assert_eq!((status, text), (0, want.to_string()));
    }
}

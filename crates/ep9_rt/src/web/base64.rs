//! The globals `atob` and `btoa` (R40 W2-2): 2 host functions over a forgiving-base64 codec in
//! `ep9_platform::simd_codec`, with the rules and texts of node v24.22.1 (`lib/buffer.js` over
//! simdutf's `base64_to_binary_safe`, loose last chunk; measured on node 24.22.1, 2026-12-16).
//!
//! ```text
//!  atob(input)  no argument ─► TypeError ERR_MISSING_ARGS
//!               ToString ─► flatten (a GC point) ─► view ─► SIMD decode ─► Cx::new_string_latin1
//!               (stack buffer <= 512 chars, else thread-local scratch; 0 UTF-8 round-trip)
//!    decode:    drop the ASCII whitespace (tab, LF, FF, CR, space); then, in this order:
//!               a char out of A-Z a-z 0-9 + / =, a char after a '=', 3 or more '='  ─► Char
//!               data chars % 4 == 1 (with 0, 1 or 2 '=')                           ─► Remainder
//!               1 or 2 '=' and (data chars + '=') % 4 != 0                         ─► Char
//!               else the bytes (the bits past the last whole byte are dropped)
//!               Char      ─► DOMException InvalidCharacterError "Invalid character"
//!               Remainder ─► DOMException InvalidCharacterError "The string to be decoded is
//!                            not correctly encoded."
//!  btoa(input)  no argument ─► TypeError ERR_MISSING_ARGS
//!               ToString ─► a code unit above 0xFF ─► InvalidCharacterError "Invalid character"
//!               else SIMD base64 of the units as bytes with '=' padding ─► Cx::new_string_latin1
//! ```
//!
//! Both are data properties of the global (writable, enumerable, configurable; `length` 1), as
//! node's. node's are plain functions with an own `prototype`; these are host functions with
//! none (a gap: `docs/plan/notes/mvp-fetch-gaps.md`).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::RefCell;

use ep9_platform::simd_codec::{self, Base64Error};
use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, JsObject, JsResult, JsStr, Local, PropertyDescriptor, Throw,
};

use crate::keep;

/// node's text for a bad char (`-2` of its `_atob`, and `btoa`).
const INVALID_CHARACTER: &str = "Invalid character";
/// node's text for one data char left over (`-1` of its `_atob`).
const NOT_CORRECTLY_ENCODED: &str = "The string to be decoded is not correctly encoded.";

/// Longest JS string (`ep9_vm` `MAX_STRING_LENGTH`).
const MAX_STRING: usize = 0x1FFF_FFE8;

/// Stack decode fast paths: tiny inputs (<= 128B, e.g. atob(64B)) avoid zeroing 384B.
const ATOB_TINY_IN: usize = 128;
const ATOB_TINY_OUT: usize = 96;
const ATOB_STACK_IN: usize = 512;
const ATOB_STACK_OUT: usize = 384;

/// Stack encode fast paths: tiny inputs (<= 128B, e.g. btoa(64B)) avoid zeroing 512B.
const BTOA_TINY_IN: usize = 128;
const BTOA_TINY_OUT: usize = 172;
const BTOA_STACK_IN: usize = 384;
const BTOA_STACK_OUT: usize = 512;

/// Cap for retained thread-local scratch capacity.
const SCRATCH_KEEP: usize = 64 * 1024;

thread_local! {
    /// Reused byte buffer for large `atob` / `btoa` calls (bytes only, never JS values: H40 rule 3).
    static SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Why a decode failed: node's 2 texts.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Bad {
    /// A char out of the alphabet, a char after a `=`, or a bad `=` count.
    Char,
    /// One data char left over (length % 4 == 1).
    Remainder,
}

impl From<Base64Error> for Bad {
    #[inline]
    fn from(e: Base64Error) -> Self {
        match e {
            Base64Error::Char => Bad::Char,
            Base64Error::Remainder => Bad::Remainder,
        }
    }
}

/// The names and the functions of the module.
const FUNCTIONS: [(&str, HostFn); 2] = [("atob", host_atob), ("btoa", host_btoa)];

/// `atob` and `btoa` for the exports of `node:buffer`: the functions of the global, or new ones where a
/// program has changed the global before.
pub(crate) fn functions<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<[Local<'s>; 2]> {
    let mut found = [Local::undefined(); 2];
    for ((name, f), to) in FUNCTIONS.into_iter().zip(&mut found) {
        let g = cx.global();
        let v = cx.get_own_property(g, name)?.and_then(|d| d.value);
        *to = match v.filter(|v| cx.runs_host(*v, f)) {
            Some(v) => v,
            None => cx.new_builtin_closure(f, name, 1, k).into(),
        };
    }
    Ok(found)
}

/// Defines `atob` and `btoa` on the global (the bootstrap; closure data `K`).
pub(super) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    for (name, f) in FUNCTIONS {
        let func = cx.new_builtin_closure(f, name, 1, k);
        let g = cx.global();
        cx.define_property_or_throw(
            g,
            name,
            PropertyDescriptor::data(func.into(), true, true, true),
        )?;
    }
    Ok(())
}

/// The forgiving-base64 decode of node v24.22.1 over Latin-1 bytes (`data:` URLs & tests).
pub(crate) fn decode(bytes: &[u8]) -> Result<Vec<u8>, Bad> {
    let mut out: Vec<u8> = Vec::new();
    simd_codec::base64_decode_forgiving_vec(bytes, &mut out).map_err(Bad::from)?;
    Ok(out)
}

#[cfg(test)]
fn decode_utf16(units: &[u16]) -> Result<Vec<u8>, Bad> {
    let mut out: Vec<u8> = Vec::new();
    simd_codec::base64_decode_forgiving_utf16_vec(units, &mut out).map_err(Bad::from)?;
    Ok(out)
}

#[cfg(test)]
fn encode(bytes: &[u8]) -> String {
    let mut out: Vec<u8> = Vec::new();
    simd_codec::base64_encode_vec(bytes, false, true, &mut out);
    String::from_utf8(out).unwrap_or_default()
}

/// node's `ERR_MISSING_ARGS` TypeError of `atob()` and `btoa()`.
fn missing_input(cx: &mut Cx<'_>) -> Throw {
    crate::node::coded_error(
        cx,
        ErrorKind::TypeError,
        "The \"input\" argument must be specified",
        "ERR_MISSING_ARGS",
    )
}

/// Throws a DOMException InvalidCharacterError (code 5) with `message`.
fn invalid<'s>(cx: &mut Cx<'s>, args: &Args<'s>, message: &str) -> Throw {
    let k = match keep::of_callee(cx, args) {
        Ok(k) => k,
        Err(t) => return t,
    };
    match crate::clone::new_dom_exception(cx, k, message, "InvalidCharacterError") {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

/// Reserves room in `buf` and picks a small prefix offset (`0` or `128`) for large (`>= 4096`)
/// outputs so `new_string_latin1` avoids `ep9_platform::copy::is_near` (LOS string data sits at
/// `page + 80`) and 4K-aliasing on x86-64.
#[inline]
fn scratch_pad(buf: &mut Vec<u8>, need: usize) -> usize {
    buf.clear();
    if need < 4096 {
        return 0;
    }
    buf.reserve(need.saturating_add(128));
    let dist = 80usize.wrapping_sub(buf.as_ptr().addr()) & 4095;
    if dist < 64 {
        buf.resize(128, 0);
        128
    } else {
        0
    }
}

/// Runs `fill` with a cleared scratch buffer, then builds a Latin-1 JS string from the bytes
/// produced (no extra copy or UTF-8 re-parse) and drops oversized scratch capacity.
fn with_scratch_latin1<'s, E>(
    cx: &mut Cx<'s>,
    need: usize,
    fill: impl FnOnce(&Cx<'s>, &mut Vec<u8>) -> Result<(), E>,
) -> Result<JsResult<Local<'s>>, E> {
    SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut buf) => {
            let pad = scratch_pad(&mut buf, need);
            let r = fill(cx, &mut buf);
            let out = match r {
                Ok(()) => Ok(cx
                    .new_string_latin1(buf.get(pad..).unwrap_or_default())
                    .map(Into::into)),
                Err(e) => Err(e),
            };
            if buf.capacity() > SCRATCH_KEEP {
                buf.clear();
                buf.shrink_to_fit();
            }
            out
        }
        Err(_) => {
            let mut buf: Vec<u8> = Vec::new();
            let pad = scratch_pad(&mut buf, need);
            fill(cx, &mut buf)?;
            Ok(cx
                .new_string_latin1(buf.get(pad..).unwrap_or_default())
                .map(Into::into))
        }
    })
}

/// `atob(input)`.
fn host_atob<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if args.is_empty() {
        return Err(missing_input(cx));
    }
    let arg = args.get(0);
    let s = match arg.as_string() {
        Some(s) => s,
        None => cx.to_string(arg)?,
    };
    let len = cx.string_len(s);
    let flat = cx.flatten(s)?;
    if len <= ATOB_TINY_IN {
        let mut stack = [0u8; ATOB_TINY_OUT];
        let res = match cx.json_units(flat) {
            JsStr::Latin1(b) => simd_codec::base64_decode_forgiving_slice(b, &mut stack),
            JsStr::Utf16(u) => simd_codec::base64_decode_forgiving_utf16_slice(u, &mut stack),
        };
        return match res {
            Ok(n) => Ok(cx
                .new_string_latin1(stack.get(..n).unwrap_or_default())?
                .into()),
            Err(Base64Error::Char) => Err(invalid(cx, &args, INVALID_CHARACTER)),
            Err(Base64Error::Remainder) => Err(invalid(cx, &args, NOT_CORRECTLY_ENCODED)),
        };
    }
    if len <= ATOB_STACK_IN {
        let mut stack = [0u8; ATOB_STACK_OUT];
        let res = match cx.json_units(flat) {
            JsStr::Latin1(b) => simd_codec::base64_decode_forgiving_slice(b, &mut stack),
            JsStr::Utf16(u) => simd_codec::base64_decode_forgiving_utf16_slice(u, &mut stack),
        };
        return match res {
            Ok(n) => Ok(cx
                .new_string_latin1(stack.get(..n).unwrap_or_default())?
                .into()),
            Err(Base64Error::Char) => Err(invalid(cx, &args, INVALID_CHARACTER)),
            Err(Base64Error::Remainder) => Err(invalid(cx, &args, NOT_CORRECTLY_ENCODED)),
        };
    }
    let need = simd_codec::base64_decoded_max_len(len);
    match with_scratch_latin1(cx, need, |cx, buf| match cx.json_units(flat) {
        JsStr::Latin1(b) => simd_codec::base64_decode_forgiving_vec(b, buf),
        JsStr::Utf16(u) => simd_codec::base64_decode_forgiving_utf16_vec(u, buf),
    }) {
        Ok(res) => res,
        Err(Base64Error::Char) => Err(invalid(cx, &args, INVALID_CHARACTER)),
        Err(Base64Error::Remainder) => Err(invalid(cx, &args, NOT_CORRECTLY_ENCODED)),
    }
}

/// `btoa(input)`.
fn host_btoa<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if args.is_empty() {
        return Err(missing_input(cx));
    }
    let arg = args.get(0);
    let s = match arg.as_string() {
        Some(s) => s,
        None => cx.to_string(arg)?,
    };
    let len = cx.string_len(s);
    let Some(need) = simd_codec::base64_encoded_len(len, true).filter(|&n| n <= MAX_STRING) else {
        // HTML `btoa` validates code units <= 0xFF before checking output string length.
        let flat = cx.flatten(s)?;
        if let JsStr::Utf16(u) = cx.json_units(flat)
            && u.iter().any(|&c| c > 0xFF)
        {
            return Err(invalid(cx, &args, INVALID_CHARACTER));
        }
        return Err(cx.throw_range_error("Invalid string length"));
    };
    let flat = cx.flatten(s)?;
    if len <= BTOA_TINY_IN {
        let mut stack = [0u8; BTOA_TINY_OUT];
        let encoded = match cx.json_units(flat) {
            JsStr::Latin1(b) => Some(simd_codec::base64_encode(b, &mut stack, false, true)),
            JsStr::Utf16(u) => {
                let mut raw = [0u8; BTOA_TINY_IN];
                if simd_codec::utf16_narrow_latin1(u, &mut raw) {
                    let src = raw.get(..u.len()).unwrap_or_default();
                    Some(simd_codec::base64_encode(src, &mut stack, false, true))
                } else {
                    None
                }
            }
        };
        return match encoded {
            Some(n) => Ok(cx
                .new_string_latin1(stack.get(..n).unwrap_or_default())?
                .into()),
            None => Err(invalid(cx, &args, INVALID_CHARACTER)),
        };
    }
    if len <= BTOA_STACK_IN {
        let mut stack = [0u8; BTOA_STACK_OUT];
        let encoded = match cx.json_units(flat) {
            JsStr::Latin1(b) => Some(simd_codec::base64_encode(b, &mut stack, false, true)),
            JsStr::Utf16(u) => {
                let mut raw = [0u8; BTOA_STACK_IN];
                if simd_codec::utf16_narrow_latin1(u, &mut raw) {
                    let src = raw.get(..u.len()).unwrap_or_default();
                    Some(simd_codec::base64_encode(src, &mut stack, false, true))
                } else {
                    None
                }
            }
        };
        return match encoded {
            Some(n) => Ok(cx
                .new_string_latin1(stack.get(..n).unwrap_or_default())?
                .into()),
            None => Err(invalid(cx, &args, INVALID_CHARACTER)),
        };
    }
    // Validate UTF-16 input before reserving scratch or narrowing buffers so large malformed
    // inputs throw `InvalidCharacterError` immediately without allocating hundreds of MiB.
    if let JsStr::Utf16(u) = cx.json_units(flat)
        && u.iter().any(|&c| c > 0xFF)
    {
        return Err(invalid(cx, &args, INVALID_CHARACTER));
    }
    match with_scratch_latin1(cx, need, |cx, buf| match cx.json_units(flat) {
        JsStr::Latin1(b) => {
            simd_codec::base64_encode_vec(b, false, true, buf);
            Ok(())
        }
        JsStr::Utf16(u) => {
            let mut raw: Vec<u8> = vec![0; u.len()];
            if !simd_codec::utf16_narrow_latin1(u, &mut raw) {
                return Err(());
            }
            simd_codec::base64_encode_vec(&raw, false, true, buf);
            Ok(())
        }
    }) {
        Ok(res) => res,
        Err(()) => Err(invalid(cx, &args, INVALID_CHARACTER)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atob(s: &str) -> Result<Vec<u8>, Bad> {
        let units: Vec<u16> = s.encode_utf16().collect::<Vec<u16>>();
        decode_utf16(&units)
    }

    /// The atob rows of plan section 3.6 and the node 24.22.1 probes of 2026-12-16.
    #[test]
    fn decode_gives_node_results() {
        assert_eq!(atob(" YW Jj "), Ok(b"abc".to_vec()));
        assert_eq!(atob("\tYW\nJj\x0c\r"), Ok(b"abc".to_vec()));
        assert_eq!(atob("YQ"), Ok(b"a".to_vec()));
        assert_eq!(atob("YQ=="), Ok(b"a".to_vec()));
        assert_eq!(atob("YQ= ="), Ok(b"a".to_vec()));
        assert_eq!(atob("Y Q = ="), Ok(b"a".to_vec()));
        assert_eq!(atob("YWJ="), Ok(b"ab".to_vec()));
        assert_eq!(atob("YR"), Ok(b"a".to_vec()));
        assert_eq!(atob(""), Ok(b"".to_vec()));
        assert_eq!(atob(" "), Ok(b"".to_vec()));
        assert_eq!(atob("bnVsbA=="), Ok(b"null".to_vec()));
        assert_eq!(atob("12"), Ok(b"\xD7".to_vec()));
        assert_eq!(atob("Y+/Q"), Ok(b"\x63\xEF\xD0".to_vec()));
        for bad in [
            "YQ=",
            "YQ===",
            "YQ==a",
            "YQ=a",
            "Yé",
            "YW=j",
            "Y===",
            "=",
            "==",
            "====",
            "YQ==YQ==",
            "a\u{a0}b",
            "YQ\0",
            "Y-_Q",
            "Y\u{100}Q",
            "YQ= ",
            "Y\u{b}Q",
            "AA=",
            "AAA==",
            "AAAA=",
            "AAAA==",
            "AAAAA===",
            "AAAAAA=",
            "AAAAAAA==",
            "abcd!",
            "abcde!",
            "AAAAA\u{100}",
        ] {
            assert_eq!(atob(bad), Err(Bad::Char), "{bad:?}");
        }
        for rem in [
            "Y",
            "A",
            "abcde",
            "ab cd e",
            "undefined",
            "A=",
            "A==",
            "AAAAA=",
            "AAAAA==",
            "abcde=",
            "AAAAAAAAA",
            "AAAA AAAA A",
        ] {
            assert_eq!(atob(rem), Err(Bad::Remainder), "{rem:?}");
        }
    }

    #[test]
    fn encode_gives_node_results() {
        assert_eq!(encode(&[0xFF]), "/w==");
        assert_eq!(encode(b"null"), "bnVsbA==");
        assert_eq!(encode(b""), "");
        assert_eq!(encode(b"a"), "YQ==");
        assert_eq!(encode(b"ab"), "YWI=");
        assert_eq!(encode(b"abc"), "YWJj");
        assert_eq!(encode(b"undefined"), "dW5kZWZpbmVk");
        assert_eq!(encode(&[0, 0xFF]), "AP8=");
    }

    /// All 256 byte values, at each of the 3 places of a group, round trip; so do the Latin-1
    /// view and the UTF-16 view of the same text.
    #[test]
    fn every_byte_round_trips() {
        let all: Vec<u8> = (0u8..=255).collect::<Vec<u8>>();
        for lead in 0..3 {
            let mut bytes: Vec<u8> = vec![0x41; lead];
            bytes.extend_from_slice(&all);
            let text = encode(&bytes);
            assert_eq!(decode(text.as_bytes()), Ok(bytes.clone()));
            let units: Vec<u16> = text.encode_utf16().collect::<Vec<u16>>();
            assert_eq!(decode_utf16(&units), Ok(bytes));
        }
    }

    /// Every length 0 to 16 of `A` repeats: length % 4 == 1 is the remainder error, the rest
    /// decode to zero bytes of length * 3 / 4.
    #[test]
    fn every_length_of_a() {
        for n in 0..=16usize {
            let s = "A".repeat(n);
            if n % 4 == 1 {
                assert_eq!(atob(&s), Err(Bad::Remainder), "{n}");
            } else {
                let zeros: Vec<u8> = vec![0; n * 3 / 4];
                assert_eq!(atob(&s), Ok(zeros), "{n}");
            }
        }
    }

    /// `btoa` / `atob` across tiny, stack, and scratch-buffered Latin-1 & UTF-16 strings.
    #[test]
    fn large_utf16_btoa_and_atob() {
        use std::sync::{Arc, Mutex};

        use crate::{Entry, EntryKind, RuntimeOptions, Stdio};

        const CODE: &str = r#"
// Valid UTF-16-backed string (>384 code units) containing only Latin-1 code points.
const u16Valid = ('\u0100' + 'abc\xff'.repeat(256)).slice(1);
const enc = btoa(u16Valid);
console.log('rt', atob(enc) === u16Valid, enc.length);

// Invalid >0xFF at start and end of >384 UTF-16 string throws InvalidCharacterError.
for (const bad of ['\u0100' + 'a'.repeat(1024), 'a'.repeat(1024) + '\u0100']) {
  let name = '';
  try { btoa(bad); } catch (e) { name = e.name; }
  console.log('bad', name);
}

// Large UTF-16-backed base64 input to atob (>512 code units).
const u16B64 = ('\u0100' + enc).slice(1);
console.log('atob16', atob(u16B64) === u16Valid);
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
            (
                0,
                "rt true 1368\nbad InvalidCharacterError\nbad InvalidCharacterError\natob16 true\n"
                    .to_string()
            )
        );
    }
}

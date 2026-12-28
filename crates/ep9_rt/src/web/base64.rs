//! The globals `atob` and `btoa` (R40 W2-2): 2 host functions over a forgiving-base64 codec in
//! plain Rust, with the rules and texts of node v24.22.1 (`lib/buffer.js` over simdutf's
//! `base64_to_binary_safe`, loose last chunk; measured on node 24.22.1, 2026-12-16).
//!
//! ```text
//!  atob(input)  no argument ─► TypeError ERR_MISSING_ARGS
//!               ToString ─► flatten (a GC point) ─► view ─► decode ─► a Latin-1 string (a char
//!               per byte); the view ends before the new string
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
//!               else base64 of the units as bytes, with '=' padding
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

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, JsObject, JsResult, JsStr, Local, PropertyDescriptor, Throw,
};

use crate::keep;

/// node's text for a bad char (`-2` of its `_atob`, and `btoa`).
const INVALID_CHARACTER: &str = "Invalid character";
/// node's text for one data char left over (`-1` of its `_atob`).
const NOT_CORRECTLY_ENCODED: &str = "The string to be decoded is not correctly encoded.";

/// The base64 alphabet (RFC 4648 section 4).
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Why a decode failed: node's 2 texts.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Bad {
    /// A char out of the alphabet, a char after a `=`, or a bad `=` count.
    Char,
    /// One data char left over (length % 4 == 1).
    Remainder,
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

/// The value of a base64 char, or `None`.
fn sextet(c: u32) -> Option<u8> {
    Some(match c {
        0x41..=0x5A => (c - 0x41) as u8,
        0x61..=0x7A => (c - 0x61 + 26) as u8,
        0x30..=0x39 => (c - 0x30 + 52) as u8,
        0x2B => 62,
        0x2F => 63,
        _ => return None,
    })
}

/// The forgiving-base64 decode of node v24.22.1 (module docs) over code units (Latin-1 bytes
/// or UTF-16 units).
pub(crate) fn decode<T: Copy + Into<u32>>(units: &[T]) -> Result<Vec<u8>, Bad> {
    let mut vals: Vec<u8> = Vec::with_capacity(units.len());
    let mut pad = 0usize;
    for &u in units {
        let c: u32 = u.into();
        if matches!(c, 0x09 | 0x0A | 0x0C | 0x0D | 0x20) {
            continue;
        }
        if c == 0x3D {
            pad += 1;
            continue;
        }
        if pad > 0 {
            return Err(Bad::Char);
        }
        match sextet(c) {
            Some(v) => vals.push(v),
            None => return Err(Bad::Char),
        }
    }
    if pad > 2 {
        return Err(Bad::Char);
    }
    if vals.len() % 4 == 1 {
        return Err(Bad::Remainder);
    }
    if pad > 0 && !(vals.len() + pad).is_multiple_of(4) {
        return Err(Bad::Char);
    }
    let mut out: Vec<u8> = Vec::with_capacity(vals.len() / 4 * 3 + 2);
    for chunk in vals.chunks(4) {
        let mut acc = 0u32;
        let mut shift = 18u32;
        for &v in chunk {
            acc |= u32::from(v) << shift;
            shift = shift.saturating_sub(6);
        }
        out.push((acc >> 16) as u8);
        if chunk.len() >= 3 {
            out.push((acc >> 8) as u8);
        }
        if chunk.len() == 4 {
            out.push(acc as u8);
        }
    }
    Ok(out)
}

/// Base64 of `bytes` with `=` padding (RFC 4648 section 4).
pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk.first().copied().unwrap_or(0);
        let b1 = chunk.get(1).copied();
        let b2 = chunk.get(2).copied();
        let acc =
            (u32::from(b0) << 16) | (u32::from(b1.unwrap_or(0)) << 8) | u32::from(b2.unwrap_or(0));
        let ch = |shift: u32| {
            let i = ((acc >> shift) & 63) as usize;
            char::from(ALPHABET.get(i).copied().unwrap_or(b'A'))
        };
        out.push(ch(18));
        out.push(ch(12));
        out.push(if b1.is_some() { ch(6) } else { '=' });
        out.push(if b2.is_some() { ch(0) } else { '=' });
    }
    out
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
    let s = cx.to_string(args.get(0))?;
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let decoded = match cx.json_units(flat) {
        JsStr::Latin1(b) => decode(b),
        JsStr::Utf16(u) => decode(u),
    };
    match decoded {
        Ok(bytes) => {
            let text = bytes.iter().map(|&b| char::from(b)).collect::<String>();
            Ok(cx.new_string(&text)?.into())
        }
        Err(Bad::Char) => Err(invalid(cx, &args, INVALID_CHARACTER)),
        Err(Bad::Remainder) => Err(invalid(cx, &args, NOT_CORRECTLY_ENCODED)),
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
    let s = cx.to_string(args.get(0))?;
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let text: Option<String> = match cx.json_units(flat) {
        JsStr::Latin1(b) => Some(encode(b)),
        JsStr::Utf16(u) => u
            .iter()
            .map(|&c| u8::try_from(c).ok())
            .collect::<Option<Vec<u8>>>()
            .map(|b| encode(&b)),
    };
    match text {
        Some(t) => Ok(cx.new_string(&t)?.into()),
        None => Err(invalid(cx, &args, INVALID_CHARACTER)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atob(s: &str) -> Result<Vec<u8>, Bad> {
        let units = s.encode_utf16().collect::<Vec<u16>>();
        decode(&units)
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
        let all = (0u8..=255).collect::<Vec<u8>>();
        for lead in 0..3 {
            let mut bytes: Vec<u8> = vec![0x41; lead];
            bytes.extend_from_slice(&all);
            let text = encode(&bytes);
            assert_eq!(decode(text.as_bytes()), Ok(bytes.clone()));
            let units = text.encode_utf16().collect::<Vec<u16>>();
            assert_eq!(decode(&units), Ok(bytes));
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
}

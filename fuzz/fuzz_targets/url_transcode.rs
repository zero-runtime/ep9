//! The string boundary of ep9_url (R38 sections 5.1 and 9.5; phase U1c): the 2 transcoders
//! of `ep9_url::transcode` against the standard library, the part of ada-url's
//! `fuzz/unicode.cc` that the port has in its own form (ada takes UTF-8 only; the transcoders
//! are ep9 code). Month-end fuzz only: not in FUZZ_SMOKE (R38 section 9.5); CI builds it and
//! replays its seeds (`-runs=0`).
//!
//! ```text
//! input: the bytes, read 2 ways
//!   Latin-1        latin1_to_utf8(bytes)        = a char loop (each byte is U+0000 ..= U+00FF)
//!   UTF-16 LE      utf16_to_utf8_lossy(units)   = String::from_utf16_lossy(units)
//!                  (pairs of bytes; an odd last byte is not read)
//! each call: appends after the bytes already in `out`; with room for the output in `out`, the
//!            capacity does not change (the exact reserve of the module docs)
//! the UTF-8 of each form then goes through ep9_url::parse: no panic, an ASCII href
//! crash = a panic or an abort anywhere, or a result that differs
//! ```
#![no_main]

use ep9_url::transcode::{latin1_to_utf8, utf16_to_utf8_lossy};
use libfuzzer_sys::fuzz_target;

/// Bytes put in `out` first: the transcoders append.
const PREFIX: &[u8] = b"pre:";

fuzz_target!(|data: &[u8]| {
    let latin1: String = data.iter().map(|&b| char::from(b)).collect();
    check(latin1.as_bytes(), |out| latin1_to_utf8(data, out));

    let units: Vec<u16> = data
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let utf16 = String::from_utf16_lossy(&units);
    check(utf16.as_bytes(), |out| utf16_to_utf8_lossy(&units, out));
});

/// Runs `transcode` into a buffer that holds PREFIX and into one with room for the output, and
/// checks both against `want`; then parses `want`.
fn check(want: &[u8], transcode: impl Fn(&mut Vec<u8>)) {
    let mut out = PREFIX.to_vec();
    transcode(&mut out);
    assert!(
        out.starts_with(PREFIX),
        "the bytes before the output changed"
    );
    assert!(out[PREFIX.len()..] == *want, "the output differs");

    let mut roomy = Vec::with_capacity(want.len());
    let room = roomy.capacity();
    transcode(&mut roomy);
    assert!(roomy == want, "the output differs");
    assert_eq!(roomy.capacity(), room, "it grew a buffer that had room");

    if let Ok(url) = ep9_url::parse(want, None) {
        assert!(url.as_bytes().is_ascii(), "the href is not ASCII (I-1)");
    }
}

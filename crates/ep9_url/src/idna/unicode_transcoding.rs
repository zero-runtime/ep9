// Ported for ep9 from ada-url src/ada_idna.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! UTF-8 to UTF-32 and back for the IDNA steps: ada's `unicode_transcoding.cpp`, the first
//! part of the amalgamated `src/ada_idna.cpp` (`:3-206`, declared at `:13-19`).
//!
//! ```text
//!  utf8_to_utf32(bytes, &mut out)     appends the code points; 0 on bad UTF-8      :32-127
//!  utf32_length_from_utf8(bytes)      the count of bytes that start a code point   :142-149
//!  utf8_length_from_utf32(cps)        the UTF-8 length of the code points          :129-140
//!  utf32_to_utf8(cps, &mut out)       appends the bytes; 0 on a surrogate or a     :151-204
//!                                     value above U+10FFFF
//! ```
//!
//! A code point is a `u32`, as ada's `char32_t` (R38 section 4.5): the decoded Punycode of a
//! label can hold a surrogate or a value above U+10FFFF, and the map step rejects it later.
//! ada writes into a buffer that its caller sized; here the functions append to a `Vec` and
//! return the count they appended, so the callers keep ada's checks of that count. On a
//! failure the `Vec` may hold a part of the output, as ada's buffer does; every caller then
//! drops it.

/// The 16 high bits of 16 bytes: a block with none of them set is ASCII.
const HIGH_BITS_16: u128 = 0x8080_8080_8080_8080_8080_8080_8080_8080;

/// Decodes the UTF-8 bytes `buf` and appends their code points to `utf32_output`. Returns the
/// count appended, or 0 for bytes that are not UTF-8 (a bad lead or continuation byte, a cut
/// sequence, an overlong form, a surrogate, a value above U+10FFFF). ada `utf8_to_utf32`
/// (`ada_idna.cpp:32-127`): a block of 16 ASCII bytes is copied in one step, then one code
/// point at a time.
pub(crate) fn utf8_to_utf32(buf: &[u8], utf32_output: &mut Vec<u32>) -> usize {
    let start = utf32_output.len();
    let len = buf.len();
    let mut pos = 0usize;
    while pos < len {
        // The next 16 bytes, when they are ASCII, in one step (ada loads 2 words).
        if let Some(block) = buf.get(pos..).and_then(<[u8]>::first_chunk::<16>)
            && u128::from_le_bytes(*block) & HIGH_BITS_16 == 0
        {
            utf32_output.extend(block.iter().map(|&b| u32::from(b)));
            pos += 16;
            continue;
        }
        let Some(&leading_byte) = buf.get(pos) else {
            break;
        };
        // A continuation byte at `i`, or None when it is missing or is not 10xxxxxx.
        let cont = |i: usize| {
            buf.get(i)
                .copied()
                .filter(|&b| b & 0b1100_0000 == 0b1000_0000)
                .map(|b| u32::from(b & 0b0011_1111))
        };
        if leading_byte < 0b1000_0000 {
            utf32_output.push(u32::from(leading_byte));
            pos += 1;
        } else if leading_byte & 0b1110_0000 == 0b1100_0000 {
            // A 2-byte sequence.
            let Some(c1) = cont(pos + 1) else {
                return 0;
            };
            let code_point = (u32::from(leading_byte & 0b0001_1111) << 6) | c1;
            if !(0x80..=0x7FF).contains(&code_point) {
                return 0;
            }
            utf32_output.push(code_point);
            pos += 2;
        } else if leading_byte & 0b1111_0000 == 0b1110_0000 {
            // A 3-byte sequence.
            let (Some(c1), Some(c2)) = (cont(pos + 1), cont(pos + 2)) else {
                return 0;
            };
            let code_point = (u32::from(leading_byte & 0b0000_1111) << 12) | (c1 << 6) | c2;
            if !(0x800..=0xFFFF).contains(&code_point) || (0xD800..=0xDFFF).contains(&code_point) {
                return 0;
            }
            utf32_output.push(code_point);
            pos += 3;
        } else if leading_byte & 0b1111_1000 == 0b1111_0000 {
            // A 4-byte sequence.
            let (Some(c1), Some(c2), Some(c3)) = (cont(pos + 1), cont(pos + 2), cont(pos + 3))
            else {
                return 0;
            };
            let code_point =
                (u32::from(leading_byte & 0b0000_0111) << 18) | (c1 << 12) | (c2 << 6) | c3;
            if !(0x1_0000..=0x10_FFFF).contains(&code_point) {
                return 0;
            }
            utf32_output.push(code_point);
            pos += 4;
        } else {
            return 0;
        }
    }
    utf32_output.len() - start
}

/// The UTF-8 length of the code points `buf` (not checked: a surrogate counts 3 bytes, a
/// value above U+FFFF 4). ada `utf8_length_from_utf32` (`ada_idna.cpp:129-140`).
pub(crate) fn utf8_length_from_utf32(buf: &[u32]) -> usize {
    buf.iter()
        .map(|&c| 1 + usize::from(c > 0x7F) + usize::from(c > 0x7FF) + usize::from(c > 0xFFFF))
        .sum()
}

/// The count of bytes of `buf` that start a code point (every byte that is not 10xxxxxx): the
/// length of its UTF-32 form when it is UTF-8. ada `utf32_length_from_utf8`
/// (`ada_idna.cpp:142-149`; ada counts the signed bytes above -65, the same bytes).
pub(crate) fn utf32_length_from_utf8(buf: &[u8]) -> usize {
    buf.iter()
        .filter(|&&b| b & 0b1100_0000 != 0b1000_0000)
        .count()
}

/// Encodes the code points `buf` as UTF-8 and appends the bytes to `utf8_output`. Returns the
/// count appended, or 0 for a surrogate or a value above U+10FFFF. ada `utf32_to_utf8`
/// (`ada_idna.cpp:151-204`; its step of 2 ASCII code points at a time gives the same bytes as
/// the step of one, so it is folded into it).
pub(crate) fn utf32_to_utf8(buf: &[u32], utf8_output: &mut Vec<u8>) -> usize {
    let start = utf8_output.len();
    for &word in buf {
        // The `as u8` casts keep the low 8 bits, as ada's `char(...)`: each value is masked
        // or shifted below 0x100 first.
        if word & 0xFFFF_FF80 == 0 {
            // One byte.
            utf8_output.push(word as u8);
        } else if word & 0xFFFF_F800 == 0 {
            // 2 bytes: 110xxxxx 10xxxxxx.
            utf8_output.push(((word >> 6) | 0b1100_0000) as u8);
            utf8_output.push(((word & 0b11_1111) | 0b1000_0000) as u8);
        } else if word & 0xFFFF_0000 == 0 {
            // 3 bytes: 1110xxxx 10xxxxxx 10xxxxxx.
            if (0xD800..=0xDFFF).contains(&word) {
                return 0;
            }
            utf8_output.push(((word >> 12) | 0b1110_0000) as u8);
            utf8_output.push((((word >> 6) & 0b11_1111) | 0b1000_0000) as u8);
            utf8_output.push(((word & 0b11_1111) | 0b1000_0000) as u8);
        } else {
            // 4 bytes: 11110xxx 10xxxxxx 10xxxxxx 10xxxxxx.
            if word > 0x10_FFFF {
                return 0;
            }
            utf8_output.push(((word >> 18) | 0b1111_0000) as u8);
            utf8_output.push((((word >> 12) & 0b11_1111) | 0b1000_0000) as u8);
            utf8_output.push((((word >> 6) & 0b11_1111) | 0b1000_0000) as u8);
            utf8_output.push(((word & 0b11_1111) | 0b1000_0000) as u8);
        }
    }
    utf8_output.len() - start
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, reason = "test code")]
mod tests {
    //! Each function against its twin in the Rust standard library (`str::from_utf8`,
    //! `char::encode_utf8`), which follows the same UTF-8 rules (RFC 3629).
    use super::*;

    /// The code points of `bytes`, or None when they are not UTF-8: ada's form of the result.
    fn decode(bytes: &[u8]) -> Option<Vec<u32>> {
        let mut out = Vec::new();
        let n = utf8_to_utf32(bytes, &mut out);
        (n != 0 || bytes.is_empty()).then(|| {
            assert_eq!(n, out.len());
            out
        })
    }

    /// The twin: `str::from_utf8`, then the chars.
    fn std_decode(bytes: &[u8]) -> Option<Vec<u32>> {
        std::str::from_utf8(bytes)
            .ok()
            .map(|s| s.chars().map(u32::from).collect())
    }

    #[test]
    fn every_scalar_value_round_trips() {
        let mut bytes = Vec::new();
        let mut cps = Vec::new();
        for c in (0..=0x10_FFFFu32).filter_map(char::from_u32) {
            let mut buf = [0u8; 4];
            let s = c.encode_utf8(&mut buf);
            let mut one = Vec::new();
            assert_eq!(utf32_to_utf8(&[u32::from(c)], &mut one), s.len());
            assert_eq!(one, s.as_bytes(), "U+{:04X}", u32::from(c));
            assert_eq!(utf8_length_from_utf32(&[u32::from(c)]), s.len());
            bytes.extend_from_slice(s.as_bytes());
            cps.push(u32::from(c));
        }
        // The whole range in one call: the ASCII blocks of 16 and the step of one.
        assert_eq!(decode(&bytes), Some(cps.clone()));
        assert_eq!(utf32_length_from_utf8(&bytes), cps.len());
        let mut back = Vec::new();
        assert_eq!(utf32_to_utf8(&cps, &mut back), bytes.len());
        assert_eq!(back, bytes);
    }

    #[test]
    fn surrogates_and_values_above_the_range_fail_to_encode() {
        for bad in [
            0xD800,
            0xDBFF,
            0xDC00,
            0xDFFF,
            0x11_0000,
            0x7FFF_FFFF,
            u32::MAX,
        ] {
            let mut out = b"ab".to_vec();
            assert_eq!(
                utf32_to_utf8(&[u32::from('x'), bad], &mut out),
                0,
                "{bad:X}"
            );
        }
        // The lengths do not check (ada): a surrogate is 3 bytes, a large value 4.
        assert_eq!(utf8_length_from_utf32(&[0xD800, 0x11_0000]), 7);
    }

    #[test]
    fn bad_utf8_fails_to_decode() {
        let cases: [&[u8]; 18] = [
            b"\x80",
            b"\xBF",
            b"\xC0\x80",         // overlong NUL
            b"\xC1\xBF",         // overlong
            b"\xC2",             // cut
            b"\xC2\x41",         // not a continuation
            b"\xE0\x80\x80",     // overlong
            b"\xE0\x9F\xBF",     // overlong
            b"\xED\xA0\x80",     // U+D800
            b"\xED\xBF\xBF",     // U+DFFF
            b"\xE2\x82",         // cut
            b"\xF0\x80\x80\x80", // overlong
            b"\xF0\x8F\xBF\xBF", // overlong
            b"\xF4\x90\x80\x80", // U+110000
            b"\xF5\x80\x80\x80", // lead above F4
            b"\xF8\x88\x80\x80\x80",
            b"\xFF",
            b"0123456789abcdef\x80", // after an ASCII block
        ];
        for bytes in cases {
            assert_eq!(decode(bytes), None, "{}", bytes.escape_ascii());
            assert_eq!(std_decode(bytes), None, "{}", bytes.escape_ascii());
        }
        assert_eq!(decode(b""), Some(Vec::new()));
    }

    #[test]
    fn decoding_equals_the_std_twin_on_seeded_bytes() {
        // A fixed-seed xorshift: bytes drawn from the classes that matter (ASCII, each lead
        // range, continuation bytes), 200,000 short inputs.
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        const CLASSES: [(u8, u8); 8] = [
            (0x00, 0x7F),
            (0x80, 0xBF),
            (0xC0, 0xC1),
            (0xC2, 0xDF),
            (0xE0, 0xEF),
            (0xF0, 0xF4),
            (0xF5, 0xFF),
            (0x61, 0x7A),
        ];
        let mut ok = 0;
        for _ in 0..200_000 {
            let len = (next() % 40) as usize;
            let bytes: Vec<u8> = (0..len)
                .map(|_| {
                    let (lo, hi) = CLASSES[(next() % 8) as usize];
                    lo + (next() % (u64::from(hi - lo) + 1)) as u8
                })
                .collect();
            let want = std_decode(&bytes);
            assert_eq!(decode(&bytes), want, "{}", bytes.escape_ascii());
            if let Some(cps) = want {
                ok += 1;
                assert_eq!(utf32_length_from_utf8(&bytes), cps.len());
                assert_eq!(utf8_length_from_utf32(&cps), bytes.len());
            }
        }
        // The draw makes valid inputs too, not only bad ones (6,890 with this seed).
        assert!(ok > 5_000, "{ok}");
    }
}

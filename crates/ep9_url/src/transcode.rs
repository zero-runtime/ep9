// ep9 code, not ported from ada-url (R38 section 3: the module that is not in ada).

//! The string boundary of the VM (R38 section 5.1): a JS string is Latin-1 bytes or UTF-16
//! units, and the parser takes UTF-8 bytes (ada's input contract).
//!
//! ```text
//!  JsStr::Latin1(&[u8])  all ASCII            -> parse(bytes)                     0 copies
//!                        a byte >= 0x80       -> latin1_to_utf8(bytes, &mut buf)  1 pass
//!  JsStr::Utf16(&[u16])                       -> utf16_to_utf8_lossy(units, &mut buf)
//!                                                a lone surrogate -> U+FFFD (EF BF BD)
//! ```
//!
//! node gets the same bytes from V8 (`Utf8Value`: a lone surrogate becomes U+FFFD; R38 section
//! 5.1). Both functions append to `out`, so a caller can keep one buffer and clear it between
//! uses; neither allocates when `out` already has room.

/// Appends the UTF-8 form of Latin-1 text: a byte below 0x80 is copied, a byte at or above 0x80
/// (U+0080 ..= U+00FF) becomes 2 bytes.
pub fn latin1_to_utf8(bytes: &[u8], out: &mut Vec<u8>) {
    let ascii = bytes.iter().position(|&b| b >= 0x80).unwrap_or(bytes.len());
    let (head, rest) = bytes.split_at(ascii);
    out.reserve(bytes.len() + rest.iter().filter(|&&b| b >= 0x80).count());
    out.extend_from_slice(head);
    for &b in rest {
        if b < 0x80 {
            out.push(b);
        } else {
            out.push(0xC0 | (b >> 6));
            out.push(0x80 | (b & 0x3F));
        }
    }
}

/// Appends the UTF-8 form of UTF-16 text; each lone surrogate (a high one with no low one after
/// it, or a low one with no high one before it) becomes U+FFFD.
pub fn utf16_to_utf8_lossy(units: &[u16], out: &mut Vec<u8>) {
    let ascii = units.iter().position(|&u| u >= 0x80).unwrap_or(units.len());
    let (head, rest) = units.split_at(ascii);
    out.reserve(units.len() + rest.len() * 2);
    // Every unit of the head is below 0x80: one byte each.
    out.extend(head.iter().map(|&u| u as u8));
    for r in char::decode_utf16(rest.iter().copied()) {
        let c = r.unwrap_or(char::REPLACEMENT_CHARACTER);
        let mut buf = [0u8; 4];
        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A deterministic generator (xorshift64*), so every run tests the same inputs.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn latin1(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        latin1_to_utf8(bytes, &mut out);
        out
    }

    fn utf16(units: &[u16]) -> Vec<u8> {
        let mut out = Vec::new();
        utf16_to_utf8_lossy(units, &mut out);
        out
    }

    /// A char loop: Latin-1 byte b is the code point U+00bb.
    fn latin1_reference(bytes: &[u8]) -> Vec<u8> {
        bytes
            .iter()
            .map(|&b| char::from(b))
            .collect::<String>()
            .into_bytes()
    }

    #[test]
    fn latin1_every_byte_and_seeded_strings() {
        for b in 0..=255u8 {
            assert_eq!(latin1(&[b]), latin1_reference(&[b]), "{b:#04x}");
            assert_eq!(
                latin1(&[b'a', b, b'z']),
                latin1_reference(&[b'a', b, b'z']),
                "{b:#04x}"
            );
        }
        assert_eq!(latin1(b""), b"");
        assert_eq!(latin1(b"caf\xe9"), "café".as_bytes());
        let mut rng = Rng(0x1A71_0001_0000_0000);
        for _ in 0..20_000 {
            let len = rng.below(40);
            let s: Vec<u8> = (0..len).map(|_| rng.below(256) as u8).collect();
            let out = latin1(&s);
            assert_eq!(out, latin1_reference(&s), "{s:?}");
            assert!(std::str::from_utf8(&out).is_ok());
        }
    }

    #[test]
    fn utf16_every_unit() {
        // Every single unit: a surrogate alone is U+FFFD, every other unit is its code point.
        for u in 0..=u16::MAX {
            let want = String::from_utf16_lossy(&[u]).into_bytes();
            assert_eq!(utf16(&[u]), want, "{u:#06x}");
            if (0xD800..=0xDFFF).contains(&u) {
                assert_eq!(want, "\u{FFFD}".as_bytes());
            }
        }
    }

    #[test]
    fn utf16_surrogate_pairs_and_lone_halves() {
        let edges = [
            0x0000, 0x007F, 0x0080, 0x07FF, 0x0800, 0xD7FF, 0xD800, 0xDBFF, 0xDC00, 0xDFFF, 0xE000,
            0xFFFD, 0xFFFF, 0x0041,
        ];
        for a in edges {
            for b in edges {
                for c in edges {
                    let units = [a, b, c];
                    assert_eq!(
                        utf16(&units),
                        String::from_utf16_lossy(&units).into_bytes(),
                        "{units:x?}"
                    );
                }
            }
        }
        assert_eq!(utf16(&[0xD83D, 0xDE00]), "😀".as_bytes());
        assert_eq!(utf16(&[0xDE00, 0xD83D]), "\u{FFFD}\u{FFFD}".as_bytes());
        assert_eq!(utf16(&[0xD83D, 0x0041]), "\u{FFFD}A".as_bytes());
        assert_eq!(utf16(&[0x0068, 0x0074, 0xD800]), "ht\u{FFFD}".as_bytes());
    }

    #[test]
    fn utf16_seeded_strings() {
        let mut rng = Rng(0x0016_0016_0016_0016);
        let pool = [
            0x41u16, 0x7F, 0x80, 0xE9, 0x7FF, 0x800, 0x4E2D, 0xD83D, 0xDE00, 0xDBFF, 0xDC00, 0xFFFF,
        ];
        for _ in 0..20_000 {
            let len = rng.below(30);
            let units: Vec<u16> = (0..len)
                .map(|_| {
                    if rng.below(2) == 0 {
                        pool[rng.below(pool.len())]
                    } else {
                        rng.next() as u16
                    }
                })
                .collect();
            let out = utf16(&units);
            assert_eq!(
                out,
                String::from_utf16_lossy(&units).into_bytes(),
                "{units:x?}"
            );
            // The char loop of R38 section 9.5 (target url_transcode): decode, then encode.
            let chars: String = char::decode_utf16(units.iter().copied())
                .map(|r| r.unwrap_or('\u{FFFD}'))
                .collect();
            assert_eq!(out, chars.into_bytes());
        }
    }

    #[test]
    fn both_append() {
        let mut out = b"x".to_vec();
        latin1_to_utf8(b"\xff", &mut out);
        utf16_to_utf8_lossy(&[0x20AC], &mut out);
        assert_eq!(out, "xÿ€".as_bytes());
    }
}

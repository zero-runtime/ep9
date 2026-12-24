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
//! uses; each reserves its exact output size, so neither allocates when `out` already has room.
//!
//! The UTF-16 one writes through a small stack buffer (step S9): a unit writes a word of 4 bytes and
//! counts those that belong to it, and 32 characters go out in one append. (The same form of the
//! Latin-1 one was slower: a URL has few bytes at or above 0x80.)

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
///
/// It reserves the exact output size first (ada's form: `utf8_length_from_utf32`, then a resize
/// to that size, ada `src/ada_idna.cpp:129-140` and `6889-6892`), so `out` grows only when its
/// spare room is short of the output. ep9 strings stop at 2^29 - 24 units (`MAX_STRING_LENGTH`
/// of `ep9_vm`), at most 3 bytes each, so the output of a VM string fits a 32-bit `Vec` too.
pub fn utf16_to_utf8_lossy(units: &[u16], out: &mut Vec<u8>) {
    let ascii = units.iter().position(|&u| u >= 0x80).unwrap_or(units.len());
    let (head, rest) = units.split_at(ascii);
    out.reserve(head.len() + utf16_lossy_utf8_len(rest));
    // Every unit of the head is below 0x80: one byte each.
    out.extend(head.iter().map(|&u| u as u8));
    if !rest.is_empty() {
        append_utf16(rest, out);
    }
}

/// The part of [`utf16_to_utf8_lossy`] from the first unit at or above 0x80 on. Out of line, so a
/// text of ASCII units only (most URLs) does not pay for the stack buffer.
#[inline(never)]
fn append_utf16(units: &[u16], out: &mut Vec<u8>) {
    let mut units = units.iter().copied().peekable();
    while units.peek().is_some() {
        // 32 characters of at most 4 bytes.
        let mut bytes = [0u8; 128];
        let mut len = 0;
        for _ in 0..32 {
            let Some(unit) = units.next() else {
                break;
            };
            let low = |u: &u16| (0xDC00..=0xDFFF).contains(u);
            let (word, size) = match utf8_word(unit) {
                Some(one) => one,
                // A high surrogate and the low one after it: one character of 4 bytes. Any other
                // surrogate is U+FFFD.
                None if unit < 0xDC00 => match units.next_if(low) {
                    Some(low) => utf8_pair(unit, low),
                    None => REPLACEMENT,
                },
                None => REPLACEMENT,
            };
            if let Some(dst) = bytes.get_mut(len..len + 4) {
                dst.copy_from_slice(&word.to_le_bytes());
            }
            len += size;
        }
        out.extend_from_slice(bytes.get(..len).unwrap_or_default());
    }
}

/// U+FFFD (EF BF BD) as a word of [`utf8_word`].
const REPLACEMENT: (u32, usize) = (0x00BD_BFEF, 3);

/// The UTF-8 bytes of `unit` in the low bytes of a word (the first byte lowest) and their number;
/// `None` for a surrogate.
#[inline(always)]
fn utf8_word(unit: u16) -> Option<(u32, usize)> {
    let u = u32::from(unit);
    match unit {
        0..0x80 => Some((u, 1)),
        0x80..0x800 => Some(((0xC0 | u >> 6) | (0x80 | u & 0x3F) << 8, 2)),
        0xD800..0xE000 => None,
        _ => {
            let word = (0xE0 | u >> 12) | (0x80 | u >> 6 & 0x3F) << 8 | (0x80 | u & 0x3F) << 16;
            Some((word, 3))
        }
    }
}

/// [`utf8_word`] of the character of a surrogate pair (U+10000 ..= U+10FFFF).
#[inline(always)]
fn utf8_pair(high: u16, low: u16) -> (u32, usize) {
    let c = 0x1_0000 + ((u32::from(high) & 0x3FF) << 10 | u32::from(low) & 0x3FF);
    let word = (0xF0 | c >> 18)
        | (0x80 | c >> 12 & 0x3F) << 8
        | (0x80 | c >> 6 & 0x3F) << 16
        | (0x80 | c & 0x3F) << 24;
    (word, 4)
}

/// The number of bytes that `utf16_to_utf8_lossy` appends for `units`.
fn utf16_lossy_utf8_len(units: &[u16]) -> usize {
    let (mut from_0x80, mut from_0x800, mut pairs) = (0, 0, 0);
    let mut after_high = false;
    for &u in units {
        from_0x80 += usize::from(u >= 0x80);
        from_0x800 += usize::from(u >= 0x800);
        // A high surrogate and the low one right after it are one pair (char::decode_utf16).
        pairs += usize::from(after_high && (0xDC00..=0xDFFF).contains(&u));
        after_high = (0xD800..=0xDBFF).contains(&u);
    }
    utf8_len(units.len(), from_0x80, from_0x800, pairs)
}

/// The UTF-8 size rule of `utf16_to_utf8_lossy` on unit counts (ada's `utf8_length_from_utf32`
/// for UTF-16 units): 1 byte per unit, 1 more per unit at or above 0x80, 1 more per unit at or
/// above 0x800, so a surrogate counts 3 (a lone one becomes U+FFFD, 3 bytes), and 2 less per
/// surrogate pair (2 units, one char of 4 bytes). From a slice it cannot overflow: a `[u16]`
/// holds at most `isize::MAX / 2` units, so the sum is at most 1.5 times `isize::MAX`.
const fn utf8_len(units: usize, from_0x80: usize, from_0x800: usize, pairs: usize) -> usize {
    units + from_0x80 + from_0x800 - 2 * pairs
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

    /// Also checks the size rule: every UTF-16 test checks the reserved size against the output.
    fn utf16(units: &[u16]) -> Vec<u8> {
        let mut out = Vec::new();
        utf16_to_utf8_lossy(units, &mut out);
        assert_eq!(utf16_lossy_utf8_len(units), out.len(), "{units:x?}");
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

    /// The size rule at the 32-bit limit (wasm32: a `Vec<u8>` holds at most `i32::MAX` bytes),
    /// on counts, so no giant buffer: the review's input (768 Mi units, U+0080 then ASCII) needs
    /// 768 Mi + 1 bytes, which fits; the old rule (3 bytes per unit from the first non-ASCII
    /// one) asked for 2304 Mi, which does not. The longest VM string fits in every form.
    #[test]
    fn size_rule_at_the_32_bit_limit() {
        let limit = i32::MAX as usize;
        let n: usize = 768 << 20;
        assert_eq!(utf8_len(n, 1, 0, 0), n + 1);
        assert!(utf8_len(n, 1, 0, 0) <= limit);
        assert!(3 * n > limit);
        let max: usize = (1 << 29) - 24;
        assert_eq!(utf8_len(max, max, max, 0), 3 * max);
        assert!(utf8_len(max, max, max, 0) <= limit);
        assert_eq!(utf8_len(max, max, max, max / 2), 2 * max);
        assert_eq!(utf8_len(max, max, 0, 0), 2 * max);
        assert_eq!(utf8_len(max, 0, 0, 0), max);
        // The same counts, read from small slices by utf16_lossy_utf8_len.
        assert_eq!(
            utf16_lossy_utf8_len(&[0x80, 0x61, 0x61]),
            utf8_len(3, 1, 0, 0)
        );
        assert_eq!(
            utf16_lossy_utf8_len(&[0xD83D, 0xDE00, 0xD83D, 0x4E2D]),
            utf8_len(4, 4, 4, 1)
        );
        assert_eq!(utf16_lossy_utf8_len(&[]), 0);
    }

    /// A buffer with room for the whole output does not grow (the module doc's promise): the
    /// review's shape (one U+0080, then ASCII) in small, then the same buffer reused for a pair, a
    /// lone surrogate and Latin-1.
    #[test]
    fn a_buffer_with_room_does_not_grow() {
        let mut out = Vec::with_capacity(5);
        let (ptr, cap) = (out.as_ptr(), out.capacity());
        utf16_to_utf8_lossy(&[0x80, 0x61, 0x62, 0x63], &mut out);
        assert_eq!(out, "\u{80}abc".as_bytes());
        assert_eq!((out.as_ptr(), out.capacity()), (ptr, cap));
        out.clear();
        utf16_to_utf8_lossy(&[0xD83D, 0xDE00, 0x41], &mut out);
        assert_eq!(out, "😀A".as_bytes());
        out.clear();
        utf16_to_utf8_lossy(&[0x41, 0xDC00, 0x42], &mut out);
        assert_eq!(out, "A\u{FFFD}B".as_bytes());
        out.clear();
        latin1_to_utf8(b"\xe9abc", &mut out);
        assert_eq!(out, "éabc".as_bytes());
        assert_eq!((out.as_ptr(), out.capacity()), (ptr, cap));
        // One byte short: the buffer grows and still gets the whole output.
        let mut short = Vec::with_capacity(4);
        utf16_to_utf8_lossy(&[0x80, 0x61, 0x62, 0x63], &mut short);
        assert_eq!(short, "\u{80}abc".as_bytes());
    }

    #[test]
    fn both_append() {
        let mut out = b"x".to_vec();
        latin1_to_utf8(b"\xff", &mut out);
        utf16_to_utf8_lossy(&[0x20AC], &mut out);
        assert_eq!(out, "xÿ€".as_bytes());
    }
}

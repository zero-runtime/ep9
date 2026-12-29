//! Strings of the engine to UTF-8 in a buffer of an addon, without a copy between.
//!
//! The rules of `v8::String::WriteUtf8V2` with `kReplaceInvalidUtf8`: a lone surrogate becomes U+FFFD,
//! and a character that does not fit whole is not written.

use ep9_vm::JsStr;

/// The characters of UTF-16 text, a lone surrogate as U+FFFD, with the units that each takes.
fn chars(units: &[u16]) -> impl Iterator<Item = char> + '_ {
    char::decode_utf16(units.iter().copied()).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
}

/// True if every byte of `b` is ASCII (`< 0x80`).
///
/// Uses a branchless 32-byte chunked OR-accumulator so the compiler emits SIMD OR operations
/// across the body with a single high-bit test at the end.
#[inline]
pub(crate) fn is_ascii(b: &[u8]) -> bool {
    const BLOCK: usize = 32;
    let (chunks, mut tail) = b.as_chunks::<BLOCK>();
    let mut hi = 0u8;
    if !chunks.is_empty() {
        let mut or = [0u8; BLOCK];
        for block in chunks {
            for i in 0..BLOCK {
                or[i] |= block[i];
            }
        }
        for byte in or {
            hi |= byte;
        }
        if hi >= 0x80 {
            return false;
        }
    }
    let (words, rest) = tail.as_chunks::<8>();
    if !words.is_empty() {
        let mut word_or = 0u64;
        for &w in words {
            word_or |= u64::from_ne_bytes(w);
        }
        if word_or & 0x8080_8080_8080_8080 != 0 {
            return false;
        }
        tail = rest;
    }
    for &c in tail {
        hi |= c;
    }
    hi < 0x80
}

/// The bytes of `s` as UTF-8.
#[inline]
pub(crate) fn utf8_len(s: JsStr<'_>) -> usize {
    match s {
        // Pure ASCII (the common case): 1 byte per code unit.
        JsStr::Latin1(b) if is_ascii(b) => b.len(),
        // Non-ASCII Latin-1: each byte from 0x80 on takes 2 bytes.
        JsStr::Latin1(b) => b.len() + count_non_ascii(b),
        JsStr::Utf16(u) => utf16_utf8_len(u),
    }
}

#[cold]
#[inline(never)]
fn count_non_ascii(b: &[u8]) -> usize {
    const BLOCK: usize = 32;
    let (chunks, tail) = b.as_chunks::<BLOCK>();
    let mut extra = 0usize;
    for block in chunks {
        // At most 32 per block, so `u8` cannot overflow and auto-vectorizes cleanly.
        let mut count = 0u8;
        for &c in block {
            count += c >> 7;
        }
        extra += usize::from(count);
    }
    for &c in tail {
        extra += usize::from(c >> 7);
    }
    extra
}

#[cold]
#[inline(never)]
fn utf16_utf8_len(u: &[u16]) -> usize {
    chars(u).map(char::len_utf8).sum()
}

/// Writes the characters of `s` that fit in `out`: the count of bytes.
#[inline]
pub(crate) fn write_utf8(s: JsStr<'_>, out: &mut [u8]) -> usize {
    match s {
        JsStr::Latin1(b) => write_latin1(b, out),
        JsStr::Utf16(u) => write_utf16(u, out),
    }
}

#[cold]
#[inline(never)]
fn write_utf16(u: &[u16], out: &mut [u8]) -> usize {
    let mut n = 0;
    for c in chars(u) {
        let Some(place) = out.get_mut(n..n + c.len_utf8()) else {
            break;
        };
        c.encode_utf8(place);
        n += c.len_utf8();
    }
    n
}

fn write_latin1(b: &[u8], out: &mut [u8]) -> usize {
    const BLOCK: usize = 32;
    let limit = b.len().min(out.len());
    let mut n = 0usize;
    // Fast single-pass copy for the common ASCII prefix (and whole ASCII strings): each 32-byte
    // block is read once, checked for high bits in registers, and written directly to `out`.
    let (src_chunks, _) = b[..limit].as_chunks::<BLOCK>();
    let (dst_chunks, _) = out[..limit].as_chunks_mut::<BLOCK>();
    for (src, dst) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
        let mut or = 0u8;
        for &c in src {
            or |= c;
        }
        if or >= 0x80 {
            break;
        }
        *dst = *src;
        n += BLOCK;
    }
    while n < limit {
        let c = b[n];
        if c >= 0x80 {
            break;
        }
        out[n] = c;
        n += 1;
    }
    if n == limit {
        return n;
    }
    write_latin1_non_ascii(&b[n..], out, n)
}

#[cold]
#[inline(never)]
fn write_latin1_non_ascii(mut rest: &[u8], out: &mut [u8], mut n: usize) -> usize {
    while !rest.is_empty() {
        // The other bytes one by one up to the next ASCII byte.
        while let Some((&c, more)) = rest.split_first().filter(|(c, _)| **c >= 0x80) {
            let Some(place) = out.get_mut(n..n + 2) else {
                return n;
            };
            place.copy_from_slice(&[0xc0 | c >> 6, 0x80 | c & 0x3f]);
            n += 2;
            rest = more;
        }
        if rest.is_empty() || n == out.len() {
            break;
        }
        let limit = rest.len().min(out.len() - n);
        let run = ascii_run(&rest[..limit]);
        out[n..n + run].copy_from_slice(&rest[..run]);
        n += run;
        rest = &rest[run..];
    }
    n
}

/// The length of the ASCII run at the start of `b`.
fn ascii_run(b: &[u8]) -> usize {
    const BLOCK: usize = 32;
    let mut n = 0;
    // The compiler makes one vector test of each block.
    for block in b.as_chunks::<BLOCK>().0 {
        if block.iter().fold(0, |a, c| a | c) >= 0x80 {
            break;
        }
        n += BLOCK;
    }
    n + b[n..].iter().take_while(|c| **c < 0x80).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latin1(s: &str) -> Vec<u8> {
        s.chars().map(|c| u8::try_from(c as u32).unwrap()).collect()
    }

    /// What fits in `room` bytes, by the slow way.
    fn cut(s: &str, room: usize) -> &str {
        let end = s
            .char_indices()
            .map(|(i, c)| i + c.len_utf8())
            .take_while(|e| *e <= room);
        &s[..end.last().unwrap_or(0)]
    }

    #[test]
    fn every_cut_of_a_text_ends_between_characters() {
        let long = format!("{}é{}", "a".repeat(40), "b".repeat(70));
        for s in [
            "",
            "a",
            "é",
            "aé",
            "éa",
            "ééé",
            "abcéüdef",
            "\u{0}\u{7f}\u{80}\u{ff}",
            &long,
        ] {
            let b = latin1(s);
            let u: Vec<u16> = s.encode_utf16().collect();
            assert_eq!(utf8_len(JsStr::Latin1(&b)), s.len());
            assert_eq!(utf8_len(JsStr::Utf16(&u)), s.len());
            for room in 0..s.len() + 3 {
                for form in [JsStr::Latin1(&b), JsStr::Utf16(&u)] {
                    let mut out = vec![0xaa; room];
                    let n = write_utf8(form, &mut out);
                    assert_eq!(core::str::from_utf8(&out[..n]), Ok(cut(s, room)));
                    assert!(out[n..].iter().all(|b| *b == 0xaa));
                }
            }
        }
    }

    #[test]
    fn wide_text_and_lone_surrogates() {
        let u = [0x61, 0xd83d, 0xde00, 0xd800, 0x20ac, 0xdc00];
        let mut out = [0; 32];
        let n = write_utf8(JsStr::Utf16(&u), &mut out);
        let want = "a\u{1f600}\u{fffd}\u{20ac}\u{fffd}";
        assert_eq!(core::str::from_utf8(&out[..n]), Ok(want));
        assert_eq!(utf8_len(JsStr::Utf16(&u)), want.len());
        // 4 bytes do not fit in 3.
        assert_eq!(write_utf8(JsStr::Utf16(&u), &mut out[..4]), 1);
    }

    #[test]
    fn ascii_and_latin1_length_and_copy_at_chunk_boundaries() {
        for len in [0, 1, 7, 8, 9, 15, 16, 31, 32, 33, 63, 64, 65, 1024, 1055] {
            let ascii = vec![b'x'; len];
            assert!(is_ascii(&ascii));
            assert_eq!(utf8_len(JsStr::Latin1(&ascii)), len);
            let mut out = vec![0xaa; len + 4];
            assert_eq!(write_utf8(JsStr::Latin1(&ascii), &mut out[..len]), len);
            assert_eq!(&out[..len], &ascii[..]);
            assert!(out[len..].iter().all(|&b| b == 0xaa));

            // Place a single non-ASCII byte at key offsets (start, word edge, block edge, end).
            for pos in [0, 1, 7, 8, 15, 31, 32, 33, 63, 64, len.saturating_sub(1)] {
                if pos >= len {
                    continue;
                }
                let mut mixed = ascii.clone();
                mixed[pos] = 0xe9; // 'é' -> 2 UTF-8 bytes (0xc3, 0xa9)
                assert!(!is_ascii(&mixed), "len={len} pos={pos}");
                assert_eq!(utf8_len(JsStr::Latin1(&mixed)), len + 1);
                let mut buf = vec![0xaa; len + 5];
                let n = write_utf8(JsStr::Latin1(&mixed), &mut buf[..len + 1]);
                assert_eq!(n, len + 1);
                assert_eq!(&buf[..pos], &ascii[..pos]);
                assert_eq!(&buf[pos..pos + 2], &[0xc3, 0xa9]);
                assert_eq!(&buf[pos + 2..n], &ascii[pos + 1..]);
                assert!(buf[n..].iter().all(|&b| b == 0xaa));
                // Truncating right in the middle of the 2-byte char leaves it unwritten.
                let mut cut_buf = vec![0xaa; pos + 3];
                let cn = write_utf8(JsStr::Latin1(&mixed), &mut cut_buf[..pos + 1]);
                assert_eq!(cn, pos);
                assert!(cut_buf[cn..].iter().all(|&b| b == 0xaa));
            }
        }
        // Every non-ASCII Latin-1 byte value 0x80..=0xFF.
        let all_hi: Vec<u8> = (0x80u8..=0xff).collect();
        assert!(!is_ascii(&all_hi));
        assert_eq!(utf8_len(JsStr::Latin1(&all_hi)), all_hi.len() * 2);
        let mut out = vec![0u8; all_hi.len() * 2];
        assert_eq!(write_utf8(JsStr::Latin1(&all_hi), &mut out), out.len());
        let decoded = core::str::from_utf8(&out).unwrap();
        assert_eq!(decoded.chars().count(), all_hi.len());
        for (c, &b) in decoded.chars().zip(&all_hi) {
            assert_eq!(c as u32, u32::from(b));
        }
    }
}

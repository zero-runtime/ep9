//! Strings of the engine to UTF-8 in a buffer of an addon, without a copy between.
//!
//! The rules of `v8::String::WriteUtf8V2` with `kReplaceInvalidUtf8`: a lone surrogate becomes U+FFFD,
//! and a character that does not fit whole is not written.

use ep9_vm::JsStr;

/// The characters of UTF-16 text, a lone surrogate as U+FFFD, with the units that each takes.
fn chars(units: &[u16]) -> impl Iterator<Item = char> + '_ {
    char::decode_utf16(units.iter().copied()).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
}

/// The bytes of `s` as UTF-8.
pub(crate) fn utf8_len(s: JsStr<'_>) -> usize {
    match s {
        // A byte from 0x80 on takes 2.
        JsStr::Latin1(b) => b.len() + b.iter().filter(|b| **b >= 0x80).count(),
        JsStr::Utf16(u) => chars(u).map(char::len_utf8).sum(),
    }
}

/// Writes the characters of `s` that fit in `out`: the count of bytes.
pub(crate) fn write_utf8(s: JsStr<'_>, out: &mut [u8]) -> usize {
    match s {
        JsStr::Latin1(b) => write_latin1(b, out),
        JsStr::Utf16(u) => {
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
    }
}

fn write_latin1(b: &[u8], out: &mut [u8]) -> usize {
    // Most texts are ASCII: a copy of the run up to the first other byte.
    let mut n = 0;
    let mut rest = b;
    while !rest.is_empty() {
        let run = ascii_run(rest);
        let k = run.min(out.len() - n);
        out[n..n + k].copy_from_slice(&rest[..k]);
        n += k;
        if k < run {
            break;
        }
        rest = &rest[run..];
        // The other bytes one by one up to the next ASCII byte.
        while let Some((&c, more)) = rest.split_first().filter(|(c, _)| **c >= 0x80) {
            let Some(place) = out.get_mut(n..n + 2) else {
                return n;
            };
            place.copy_from_slice(&[0xc0 | c >> 6, 0x80 | c & 0x3f]);
            n += 2;
            rest = more;
        }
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
}

//! The source text of a TypeScript unit: the text of the file with white space in the place of
//! everything that has no meaning at run time.
//!
//! ```text
//! let v: number = <T>f(a as T)!;   the file
//! let v         =    f(a     ) ;   the unit: same length, same lines, same positions
//! ```
//!
//! So a position in the unit is a position in the file, and `Function.prototype.toString` gives
//! text that `eval` and `new Function` can read, as in node, which gives V8 such a text too. What
//! has a meaning (enums, namespaces, parameter properties, `import x =`) stays, so the text of the
//! unit compiles to the same unit again.
//!
//! | Bytes of the character | Written | Why |
//! |---|---|---|
//! | 1 | U+0020 | white space |
//! | 2 | U+00A0 | white space of the same length in UTF-8 and in UTF-16 |
//! | 3 | U+2002 | the same |
//! | 4 | a space and U+FEFF, as in node | the same: 2 units of UTF-16 |
//! | a line terminator | itself | the line numbers |

/// The parts of a text that the text of the unit does not have.
#[derive(Default)]
pub(super) struct Cuts {
    /// Byte ranges. They can overlap and stand in any order.
    ranges: Vec<(u32, u32)>,
    /// One ASCII byte at a place inside a cut, or in the place of an ASCII byte outside of one.
    marks: Vec<(u32, u8)>,
}

impl Cuts {
    pub(super) fn cut(&mut self, start: u32, end: u32) {
        if start < end {
            self.ranges.push((start, end));
        }
    }

    pub(super) fn mark(&mut self, at: u32, byte: u8) {
        self.marks.push((at, byte));
    }

    pub(super) fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// `source` without the cuts.
    pub(super) fn text(mut self, source: &str) -> String {
        self.ranges.sort_unstable();
        self.marks.sort_unstable();
        let mut out = String::with_capacity(source.len());
        let mut done = 0;
        for (start, end) in self.ranges {
            let (start, end) = ((start as usize).max(done), end as usize);
            if start >= end {
                continue;
            }
            out.push_str(&source[done..start]);
            blank(&source[start..end], &mut out);
            done = end;
        }
        out.push_str(&source[done..]);
        debug_assert_eq!(out.len(), source.len());
        for (at, byte) in self.marks {
            let at = at as usize;
            if out.as_bytes().get(at).is_some_and(u8::is_ascii) {
                out.replace_range(at..=at, char::from(byte).encode_utf8(&mut [0; 4]));
            }
        }
        out
    }
}

/// White space of the length of `text`, with its line terminators.
fn blank(text: &str, out: &mut String) {
    const SPACES: &str = "                                                                ";
    let mut rest = text;
    loop {
        let mut plain = plain_bytes(rest.as_bytes());
        rest = &rest[plain..];
        while plain > 0 {
            let n = plain.min(SPACES.len());
            out.push_str(&SPACES[..n]);
            plain -= n;
        }
        let mut chars = rest.chars();
        let Some(c) = chars.next() else {
            return;
        };
        rest = chars.as_str();
        match c {
            '\n' | '\r' | '\u{2028}' | '\u{2029}' => out.push(c),
            _ => out.push_str(match c.len_utf8() {
                1 => " ",
                2 => "\u{A0}",
                3 => "\u{2002}",
                _ => " \u{FEFF}",
            }),
        }
    }
}

/// How many bytes at the start of `bytes` are ASCII and no control character below U+000E (the line
/// terminators are there). Eight bytes at a time: a borrow comes only from a byte that counts.
fn plain_bytes(bytes: &[u8]) -> usize {
    const ONES: u64 = 0x0101_0101_0101_0101;
    let (words, tail) = bytes.as_chunks::<8>();
    for (i, word) in words.iter().enumerate() {
        let word = u64::from_le_bytes(*word);
        let found = (word.wrapping_sub(ONES * 0x0E) | word) & (ONES * 0x80);
        if found != 0 {
            return i * 8 + found.trailing_zeros() as usize / 8;
        }
    }
    let plain = tail.iter().take_while(|b| (0x0E..0x80).contains(*b));
    words.len() * 8 + plain.count()
}

/// The place of the first byte at or after `at` that is no white space and not in a comment.
/// The length of the text, if there is none.
pub(super) fn next_token(source: &str, at: u32) -> u32 {
    let bytes = source.as_bytes();
    let mut i = at as usize;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                let rest = &source[i..];
                let end = rest.find(['\n', '\r', '\u{2028}', '\u{2029}']);
                i += end.unwrap_or(rest.len());
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let end = source[i + 2..].find("*/");
                i = end.map_or(bytes.len(), |end| i + 2 + end + 2);
            }
            _ if b.is_ascii() => {
                if !matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C) {
                    return i as u32;
                }
                i += 1;
            }
            _ => match source[i..].chars().next() {
                Some(c) if c.is_whitespace() || c == '\u{FEFF}' => i += c.len_utf8(),
                _ => return i as u32,
            },
        }
    }
    bytes.len() as u32
}

/// The end of the ASCII word at `at`.
pub(super) fn word_end(source: &str, at: u32) -> u32 {
    let rest = &source.as_bytes()[at as usize..];
    let len = rest.iter().take_while(|b| b.is_ascii_alphanumeric());
    at + len.count() as u32
}

/// Does `source[start..end]` hold a line terminator?
pub(super) fn has_line(source: &str, start: u32, end: u32) -> bool {
    source[start as usize..end as usize].contains(['\n', '\r', '\u{2028}', '\u{2029}'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_keeps_bytes_utf16_units_and_lines() {
        let source = "a: \u{E9}\u{20AC}\u{1F600}\n b;";
        let mut cuts = Cuts::default();
        cuts.cut(1, source.len() as u32 - 3);
        cuts.cut(2, 5);
        let text = cuts.text(source);
        assert_eq!(text, "a  \u{A0}\u{2002} \u{FEFF}\n b;");
        assert_eq!(text.len(), source.len());
        assert_eq!(text.encode_utf16().count(), source.encode_utf16().count());
    }

    /// Every byte at every place of a word, against the rule for one character.
    #[test]
    fn every_byte_at_every_place_is_blank() {
        for at in 0..20 {
            for c in (0..0x100).chain([0x2027, 0x2028, 0x2029, 0x1F600]) {
                let c = char::from_u32(c).expect("no surrogate");
                for len in [at, at + 1, 40, 150] {
                    let mut text = "a".repeat(len);
                    text.insert(at.min(len), c);
                    let mut cuts = Cuts::default();
                    cuts.cut(0, text.len() as u32);
                    let is_line = matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
                    let new = match c.len_utf8() {
                        _ if is_line => c.to_string(),
                        1 => " ".to_string(),
                        2 => "\u{A0}".to_string(),
                        3 => "\u{2002}".to_string(),
                        _ => " \u{FEFF}".to_string(),
                    };
                    let want = text.replace('a', " ").replace(c, &new);
                    assert_eq!(cuts.text(&text), want, "{c:?} at {at} of {len}");
                }
            }
        }
    }

    #[test]
    fn marks_replace_one_byte() {
        let source = "x type A = 1 y";
        let mut cuts = Cuts::default();
        cuts.cut(2, 12);
        cuts.mark(2, b';');
        assert_eq!(cuts.text(source), "x ;          y");
    }

    #[test]
    fn the_next_token_is_after_comments_and_white_space() {
        let source = " /* a */ // b\n\u{A0}c";
        assert_eq!(next_token(source, 0), source.len() as u32 - 1);
        assert_eq!(next_token("/* a", 0), 4);
        assert_eq!(next_token("/x/", 0), 0);
        assert_eq!(next_token("// a", 0), 4);
    }
}

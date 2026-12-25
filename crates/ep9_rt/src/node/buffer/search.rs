//! The search of `Buffer.prototype.indexOf`, `lastIndexOf` and `includes`: plain Rust.
//!
//! ```text
//!  Finder::new(needle) ─► feed(part) for each part of the haystack, in order ─► the match ends here
//! ```
//!
//! The parts come from copies of a few KB (a view of a JS buffer is not a Rust slice), so the
//! state between two parts is the length of the needle's head that matches the end of the last
//! part (Knuth, Morris, Pratt). Each item is read once, so no needle makes the time longer than
//! the haystack plus the needle.

/// A search for `needle` (not empty) in a haystack that comes in parts.
pub(super) struct Finder<'n, T> {
    needle: &'n [T],
    /// For each head of the needle: the length of its longest own head that is also its end.
    border: Vec<u32>,
    /// The length of the head that matches now.
    at: usize,
}

impl<'n, T: Copy + PartialEq> Finder<'n, T> {
    pub(super) fn new(needle: &'n [T]) -> Finder<'n, T> {
        let mut border: Vec<u32> = Vec::with_capacity(needle.len());
        let mut at = 0usize;
        for (i, c) in needle.iter().enumerate() {
            if i > 0 {
                at = step(needle, &border, at, *c);
            }
            border.push(at as u32);
        }
        Finder {
            needle,
            border,
            at: 0,
        }
    }

    /// Reads `part`; the count of its items up to the end of the first match.
    pub(super) fn feed(&mut self, part: &[T]) -> Option<usize> {
        let first = *self.needle.first()?;
        let mut i = 0;
        loop {
            if self.at == 0 {
                i += first_at(part.get(i..)?, first)?;
            }
            self.at = step(self.needle, &self.border, self.at, *part.get(i)?);
            i += 1;
            if self.at == self.needle.len() {
                return Some(i);
            }
        }
    }
}

/// The length of the head that matches after one more item `c`.
fn step<T: PartialEq>(needle: &[T], border: &[u32], mut at: usize, c: T) -> usize {
    loop {
        if needle.get(at) == Some(&c) {
            return at + 1;
        }
        if at == 0 {
            return 0;
        }
        at = border.get(at - 1).map_or(0, |&n| n as usize);
    }
}

/// The index of the first `c` in `part` (`contains` has a form with words for bytes).
fn first_at<T: PartialEq>(part: &[T], c: T) -> Option<usize> {
    const RUN: usize = 64;
    let run = part.chunks(RUN).position(|r| r.contains(&c))?;
    let from = run * RUN;
    let i = part.get(from..)?.iter().position(|x| *x == c)?;
    Some(from + i)
}

#[cfg(test)]
mod tests {
    use super::Finder;

    /// The first match of `needle` in `text`, in parts of `size` items.
    fn find(text: &[u8], needle: &[u8], size: usize) -> Option<usize> {
        let mut f = Finder::new(needle);
        let mut before = 0;
        for part in text.chunks(size) {
            if let Some(end) = f.feed(part) {
                return Some(before + end - needle.len());
            }
            before += part.len();
        }
        None
    }

    /// Every text of 8 items and every needle of 1 to 4 items over 2 letters, in parts of each
    /// size, against `windows`.
    #[test]
    fn each_short_text_and_needle() {
        let word = |bits: usize, len: usize| -> Vec<u8> {
            (0..len)
                .map(|i| b'a' + (bits >> i & 1) as u8)
                .collect::<Vec<u8>>()
        };
        for text in 0..256 {
            let text = word(text, 8);
            for len in 1..=4 {
                for needle in 0..1 << len {
                    let needle = word(needle, len);
                    let want = text.windows(len).position(|w| w == needle);
                    for size in 1..=8 {
                        assert_eq!(
                            find(&text, &needle, size),
                            want,
                            "{text:?} {needle:?} {size}"
                        );
                    }
                }
            }
        }
    }

    /// A needle that almost matches at each place takes one step per item, not one per pair.
    #[test]
    fn a_bad_needle_is_not_slow() {
        let text = vec![b'a'; 1 << 20];
        let mut needle = vec![b'a'; 1 << 19];
        needle.push(b'b');
        assert_eq!(find(&text, &needle, 1 << 14), None);
        assert_eq!(find(b"xxab", b"ab", 64), Some(2));
    }
}

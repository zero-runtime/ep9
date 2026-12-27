//! Lists of names and of constants, each one a text that is read when its module is made. (A table of
//! names has 2 words for each name, and the loader of the system writes the address of each at each start of
//! a program, also of one that does not load the module.)

use ep9_vm::{Cx, JsObject, JsResult, Local, PropertyDescriptor};

use super::calls;

/// The parts of a list with one byte `by`, of ASCII, between 2 parts.
#[derive(Clone)]
pub(in crate::node) struct TextParts {
    rest: &'static str,
    by: u8,
}

/// The words of `list`, which has one space between 2 words.
pub(in crate::node) fn words(list: &'static str) -> TextParts {
    parts(list, b' ')
}

pub(in crate::node) fn parts(list: &'static str, by: u8) -> TextParts {
    TextParts { rest: list, by }
}

impl Iterator for TextParts {
    type Item = &'static str;

    #[inline(never)]
    fn next(&mut self) -> Option<&'static str> {
        if self.rest.is_empty() {
            return None;
        }
        let end = place_of_byte(self.rest.as_bytes(), self.by);
        let (part, rest) = self.rest.split_at_checked(end)?;
        self.rest = rest.get(1..).unwrap_or_default();
        Some(part)
    }
}

/// The place of the first byte `by` of `text`, or its length. (8 bytes at a time: the lists have 12 KB, and
/// this was a fifth of the time of the first use of `node:zlib`.)
fn place_of_byte(text: &[u8], by: u8) -> usize {
    const ONES: u64 = 0x0101_0101_0101_0101;
    let (words, rest) = text.as_chunks::<8>();
    for (i, word) in words.iter().enumerate() {
        let x = u64::from_le_bytes(*word) ^ (ONES * u64::from(by));
        // (the high bit of the first byte that is 0, and maybe of later ones)
        let zeros = x.wrapping_sub(ONES) & !x & (ONES << 7);
        if zeros != 0 {
            return 8 * i + zeros.trailing_zeros() as usize / 8;
        }
    }
    let end = rest.iter().position(|b| *b == by).unwrap_or(rest.len());
    8 * words.len() + end
}

/// The names and the numbers of a list `A=1 B=-2 C=Infinity`.
#[derive(Clone)]
pub(in crate::node) struct TextNumbers(TextParts);

pub(in crate::node) fn numbers(list: &'static str) -> TextNumbers {
    TextNumbers(words(list))
}

impl Iterator for TextNumbers {
    type Item = (&'static str, f64);

    #[inline(never)]
    fn next(&mut self) -> Option<(&'static str, f64)> {
        let mut parts = parts(self.0.next()?, b'=');
        let (name, n) = (parts.next()?, parts.next()?);
        // (whole numbers of less than 53 bits)
        Some((name, n.parse::<i64>().map_or(f64::INFINITY, |n| n as f64)))
    }
}

/// Defines each number of `list` on `o`: no program can write it.
pub(in crate::node) fn define_numbers<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    list: &mut dyn Iterator<Item = (&'static str, f64)>,
    is_shown: bool,
) -> JsResult<()> {
    for (name, n) in list {
        let fixed = PropertyDescriptor::data(Local::number(n), false, is_shown, false);
        calls::define(cx, o, name, fixed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_and_numbers() {
        assert_eq!(words("a bc d").collect::<Vec<&str>>(), ["a", "bc", "d"]);
        assert_eq!(words("").count(), 0);
        assert_eq!(
            parts("1 a b;2 c", b';').collect::<Vec<&str>>(),
            ["1 a b", "2 c"]
        );
        // The byte at each place, with one of the next value before it.
        for len in 0..40 {
            for at in 0..=len {
                let mut text = vec![b'!'; len];
                if let Some(to) = text.get_mut(at) {
                    *to = b' ';
                }
                if let Some(to) = text.get_mut(at + 1) {
                    *to = b' ';
                }
                assert_eq!(place_of_byte(&text, b' '), at.min(len), "{len} {at}");
            }
        }
        let list = numbers("A=1 B_2=-20 C=Infinity D=4294967296");
        let want = [
            ("A", 1.0),
            ("B_2", -20.0),
            ("C", f64::INFINITY),
            ("D", 4_294_967_296.0),
        ];
        assert_eq!(list.collect::<Vec<(&str, f64)>>(), want);
    }
}

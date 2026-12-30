//! Steps of the String builtins on the code units of the strings, with no copy in Rust memory. The
//! builtins (`ep9_builtins`, by `Cx::string_trim` and the others in `abi/text.rs`) and their leaf forms
//! (`leaf/more.rs`) share them.
//!
//! ```text
//! trim_range(text, start, end)      where TrimString (§22.1.3.32.1) cuts
//! has_at(s, at, part)               is `part` in `s` at the index `at` (startsWith, endsWith)
//! find(dir, s, part, from)          a search with no poll, for a short text
//! has_surrogate(text)               a code point that is no single unit, or no code point at all
//! is_well_formed(text)              IsStringWellFormedUnicode (§7.2.9)
//! pad(rt, s, to, fill, at_start)    StringPad (§22.1.3.17.2)
//! repeat(rt, s, n)                  `n` copies of `s`
//! ```
//!
//! A result of up to [`FLAT`] units is one new flat string, written in place. A longer one is a rope of
//! parts: its time does not grow with the text, and the first reader that needs one piece makes it.

use super::{
    Dir, FlatUnit, JsStr, MAX_STRING_LENGTH, alloc_string, concat, flat_units, is_seq, is_two_byte,
    search, search_step, str_len, strf, units, write_flat,
};
use crate::atoms::Atom;
use crate::numconv::is_js_whitespace;
use crate::runtime::Runtime;

/// The most units of a result that is written in one piece: with two bytes for each unit still a cell below
/// 8 KiB. A larger cell gets pages of its own, and they cost more than the copy.
const FLAT: usize = 4000;

/// The most units of a padded text that is written in one piece.
const FLAT_PAD: usize = 64;

/// A flat text of at least this many units is a part of a rope as it is.
const LONG: usize = 256;

/// The range of `text` without the white space at its start (`start`) and at its end (`end`).
pub(crate) fn trim_range(text: JsStr<'_>, start: bool, end: bool) -> (usize, usize) {
    fn go<T: Copy>(s: &[T], ws: impl Fn(T) -> bool, start: bool, end: bool) -> (usize, usize) {
        let from = if start {
            s.iter().position(|&u| !ws(u)).unwrap_or(s.len())
        } else {
            0
        };
        let to = if end {
            s[from..]
                .iter()
                .rposition(|&u| !ws(u))
                .map_or(from, |i| from + i + 1)
        } else {
            s.len()
        };
        (from, to)
    }
    match text {
        // The white space below U+0100: TAB to CR, SPACE and U+00A0.
        JsStr::Latin1(b) => go(b, |c| matches!(c, 9..=13 | 0x20 | 0xA0), start, end),
        JsStr::Utf16(u) => go(u, is_js_whitespace, start, end),
    }
}

/// True if the units of the flat string `s` from `at` on start with those of the flat string `part`.
pub(crate) fn has_at(s: u64, at: usize, part: u64) -> bool {
    let n = str_len(part);
    if at > str_len(s) || n > str_len(s) - at {
        return false;
    }
    match (units(s), units(part)) {
        (JsStr::Latin1(s), JsStr::Latin1(p)) => super::eq_latin1(&s[at..at + n], p),
        (JsStr::Utf16(s), JsStr::Utf16(p)) => s[at..at + n] == *p,
        (JsStr::Latin1(s), JsStr::Utf16(p)) => s[at..at + n]
            .iter()
            .zip(p)
            .all(|(&a, &b)| u16::from(a) == b),
        (JsStr::Utf16(s), JsStr::Latin1(p)) => s[at..at + n]
            .iter()
            .zip(p)
            .all(|(&a, &b)| a == u16::from(b)),
    }
}

/// The search of `Cx::string_index_of` (`Dir::Forward`) and `Cx::string_last_index_of` in the flat strings
/// `s` and `part` (not empty), from a valid start: for a text that is short enough ([`is_short_search`]). It
/// takes the same interrupt units from `budget`, at most [`MOST_UNITS`], and polls nowhere. Not a GC point.
pub(crate) fn find(dir: Dir, s: u64, part: u64, start: usize, budget: &mut i64) -> Option<usize> {
    debug_assert!(*budget > MOST_UNITS);
    if matches!(dir, Dir::Forward) {
        crate::call::fast_hit!(7);
    }
    let k = search::Kernel::detect();
    let mut c = search::Cursor::new(start);
    loop {
        match search_step(k, dir, s, part, &mut c) {
            search::Step::Found(i) => return Some(i),
            search::Step::NotFound => return None,
            search::Step::Poll => *budget -= 1,
        }
    }
}

/// The longest text and the longest part of a short search.
const SHORT: (usize, usize) = (2048, 32);
/// The most interrupt units of a short search: one per `POLL_UNITS` code units that it scans or compares.
pub(crate) const MOST_UNITS: i64 = (SHORT.0 * (SHORT.1 + 1) / search::POLL_UNITS + 1) as i64;

/// True if a search in `n` units for `m` units takes at most [`MOST_UNITS`] units.
pub(crate) fn is_short_search(n: usize, m: usize) -> bool {
    n <= SHORT.0 && m <= SHORT.1
}

/// True if a code unit of `text` is a surrogate, alone or in a pair.
pub(crate) fn has_surrogate(text: JsStr<'_>) -> bool {
    let JsStr::Utf16(u) = text else {
        return false;
    };
    // No early exit: a vector loop. Most texts have none.
    u.iter().fold(false, |any, &u| any | (u & 0xF800 == 0xD800))
}

/// IsStringWellFormedUnicode (§7.2.9): no surrogate that is not in a pair.
pub(crate) fn is_well_formed(text: JsStr<'_>) -> bool {
    let JsStr::Utf16(u) = text else {
        return true;
    };
    !has_surrogate(text) || char::decode_utf16(u.iter().copied()).all(|c| c.is_ok())
}

/// Fills `out` with copies of its first `n` units (`n` >= 1).
fn cycle<T: Copy>(out: &mut [T], n: usize) {
    let mut done = n;
    while done < out.len() {
        let more = done.min(out.len() - done);
        out.copy_within(..more, done);
        done += more;
    }
}

/// Writes `text` again and again to `out`; the last copy is cut.
fn fill_with<T: FlatUnit>(out: &mut [T], text: u64) {
    let v = units(text);
    let n = v.len().min(out.len());
    T::copy_from(
        &mut out[..n],
        match v {
            JsStr::Latin1(b) => JsStr::Latin1(&b[..n]),
            JsStr::Utf16(u) => JsStr::Utf16(&u[..n]),
        },
    );
    if n > 0 {
        cycle(out, n);
    }
}

/// A new flat string of `len` units, of two bytes each if `two`, all written by `one` or `both`. GC point
/// before that, none in it.
fn new_flat(
    rt: &Runtime,
    len: usize,
    two: bool,
    one: impl FnOnce(&mut [u8]),
    both: impl FnOnce(&mut [u16]),
) -> u64 {
    let c = alloc_string(rt, len, two);
    // SAFETY: the new cell has room for `len` units of its encoding at +16 (`alloc_string`), they are
    // mapped memory (old units, or 0) that `one` and `both` only write, and no other reference to the cell exists yet.
    unsafe {
        if two {
            both(core::slice::from_raw_parts_mut(
                c.field::<u16>(strf::DATA),
                len,
            ));
        } else {
            one(core::slice::from_raw_parts_mut(
                c.field::<u8>(strf::DATA),
                len,
            ));
        }
    }
    c.to_value().to_bits()
}

/// StringPad ( S, maxLength, fillString, placement ) (§22.1.3.17.2) for `to` above the length of `s`, a flat
/// `fill` that is not empty (`None`: a space), and `to` at most [`MAX_STRING_LENGTH`]. GC point: `s` and
/// `fill` live in the caller's frame.
pub(crate) fn pad(rt: &Runtime, s: u64, to: usize, fill: Option<u64>, at_start: bool) -> u64 {
    let (len, two_fill) = (str_len(s), fill.is_some_and(is_two_byte));
    debug_assert!(len < to && to <= MAX_STRING_LENGTH);
    let more = to - len;
    if to <= FLAT_PAD {
        // The place of the filler and of `s`.
        let (at, own) = if at_start { (0, more) } else { (len, 0) };
        return new_flat(
            rt,
            to,
            two_fill || is_two_byte(s),
            |out| {
                write_flat(s, &mut out[own..own + len]);
                let out = &mut out[at..at + more];
                match fill {
                    Some(f) => fill_with(out, f),
                    None => out.fill(b' '),
                }
            },
            |out| {
                write_flat(s, &mut out[own..own + len]);
                let out = &mut out[at..at + more];
                match fill {
                    Some(f) => fill_with(out, f),
                    None => out.fill(u16::from(b' ')),
                }
            },
        );
    }
    let filler = match fill {
        None => new_flat(rt, more, false, |out| out.fill(b' '), |_| {}),
        Some(f) => new_flat(
            rt,
            more,
            two_fill,
            |out| fill_with(out, f),
            |out| fill_with(out, f),
        ),
    };
    let (a, b) = if at_start { (filler, s) } else { (s, filler) };
    concat(rt, a, b).expect("the caller checked the length")
}

/// `n` copies of `s` (both at least 1; the caller checked the length). GC point.
///
/// A long text is joined from parts, so its time grows with log n and not with its length. The first part is
/// a new flat text, or `s` itself if that is a long flat string: a slice would keep its whole parent alive,
/// and a rope of many small parts would be walked again for each copy.
pub(crate) fn repeat(rt: &Runtime, s: u64, n: usize) -> u64 {
    if n == 1 {
        return s;
    }
    let len = str_len(s);
    let whole = len >= LONG && is_seq(s);
    if !whole && n <= FLAT / len {
        return repeat_flat(rt, s, n);
    }
    let copies = if whole { 1 } else { (FLAT / len).max(1) };
    let mut part = if whole { s } else { repeat_flat(rt, s, copies) };
    let mut out = match n % copies {
        0 => None,
        rest => Some(repeat_flat(rt, s, rest)),
    };
    let join = |a, b| concat(rt, a, b).expect("the caller checked the length");
    let mut parts = n / copies;
    loop {
        if parts & 1 == 1 {
            out = Some(out.map_or(part, |o| join(part, o)));
        }
        parts >>= 1;
        if parts == 0 {
            break;
        }
        part = join(part, part);
    }
    out.unwrap_or(part)
}

/// `n` copies of `s` in one new string. GC point.
fn repeat_flat(rt: &Runtime, s: u64, n: usize) -> u64 {
    fn copies<T: FlatUnit>(out: &mut [T], s: u64) {
        let len = str_len(s);
        write_flat(s, &mut out[..len]);
        cycle(out, len);
    }
    new_flat(
        rt,
        str_len(s) * n,
        is_two_byte(s),
        |o| copies(o, s),
        |o| copies(o, s),
    )
}

/// `s` without the white space of its ends, for a flat `s`. GC point.
pub(crate) fn trim(rt: &Runtime, s: u64, start: bool, end: bool) -> u64 {
    let Some(text) = flat_units(s) else {
        unreachable!("the caller flattened it");
    };
    let (from, to) = trim_range(text, start, end);
    if from == to {
        return rt.atom(Atom::Empty);
    }
    super::substring(rt, s, from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_ranges() {
        let of = |t: &str, start, end| {
            let wide: Vec<u16> = t.encode_utf16().collect();
            let two = trim_range(JsStr::Utf16(&wide), start, end);
            if let Some(b) = wide
                .iter()
                .map(|&u| u8::try_from(u).ok())
                .collect::<Option<Vec<u8>>>()
            {
                assert_eq!(trim_range(JsStr::Latin1(&b), start, end), two, "{t:?}");
            }
            two
        };
        assert_eq!(of(" \t ab \n", true, true), (3, 5));
        assert_eq!(of(" ab ", true, false), (1, 4));
        assert_eq!(of(" ab ", false, true), (0, 3));
        assert_eq!(of("   ", true, true), (3, 3));
        assert_eq!(of("   ", false, true), (0, 0));
        assert_eq!(of("", true, true), (0, 0));
        assert_eq!(of("\u{a0}\u{85}x\u{a0}", true, true), (1, 3));
        assert_eq!(of("\u{feff}\u{3000}x\u{2028}", true, true), (2, 3));
    }

    /// The table of one-byte white space is the one of the whole table.
    #[test]
    fn one_byte_white_space() {
        for c in 0..=0xFF_u8 {
            let one = trim_range(JsStr::Latin1(&[c]), true, true) == (1, 1);
            assert_eq!(one, is_js_whitespace(u16::from(c)), "{c:#x}");
        }
    }

    #[test]
    fn cycles() {
        for n in 1..6 {
            for len in n..40 {
                let mut out: Vec<usize> = (0..len).map(|i| if i < n { i } else { 99 }).collect();
                cycle(&mut out, n);
                assert!(
                    out.iter().enumerate().all(|(i, &x)| x == i % n),
                    "{n} {len} {out:?}"
                );
            }
        }
    }
}

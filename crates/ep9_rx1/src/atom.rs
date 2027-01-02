//! The atom path: a pattern that is only plain text runs as a text search, with no bytecode
//! (the idea of V8's `RegExpImpl::AtomCompile` and `AtomExec`; the code is of ep9).
//!
//! ```text
//!  /=>/g   /NQ_VQ/   /\.js/   one Tree::Atom, no i, no y  -> Atom (no compile step at all)
//!  /a|b/   /(ab)/   /ab/i   /ab/y   /^ab/                 -> None: the interpreter
//!
//!  text   a . . . . b          subject  ....a....b....
//!         |---gap---|                       |---gap---|   SIMD: both ends of the text at once,
//!                                                         then compare the units between them
//! ```
//!
//! The rules of an exec stay: the caller polls at the entry, and here is one poll per
//! [`SCAN_POLL_UNITS`] units read (the units of a failed compare count, so a subject of near
//! misses polls too). A text with a unit above U+00FF has no Latin-1 match. In Unicode mode a text with a surrogate is not taken: a
//! lone one must not match half of a pair.

use std::cell::OnceCell;

use crate::ast::{AssertionType, Tree};
use crate::flags::Flags;
use crate::interpreter::{Char, Outcome, SCAN_POLL_UNITS};
use crate::parser::Pattern;
use crate::regex::Subject;

/// A text of this many units fits in the bytecode of a form (offsets below 32,768), so an exec
/// with code and a text search give the same result. A longer one gives `TooLarge` with code.
const CODE_FITS: usize = 16_384;

/// V8 `HasFewDifferentCharacters` (regexp.cc): of the first 8 units at most one in 3 is
/// different. V8 gives such a text to irregexp, where a very long one throws "Regular expression
/// too large"; any other text of that length runs as an atom. Only the long ones show it.
fn has_few_different_characters(text: &[u16]) -> bool {
    let head = &text[..text.len().min(8)];
    let mut seen = 0u128;
    for &u in head {
        seen |= 1 << (u % 128);
    }
    head.len() > 4 && seen.count_ones() as usize * 3 <= head.len()
}

/// Anchoring of a plain-text [`Atom`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    /// Unanchored `text`.
    None,
    /// `^text` (non-multiline `StartOfInput`).
    Start,
    /// `^text$` (non-multiline `StartOfInput` + `EndOfInput`).
    Exact,
}

/// Rough rarity rank for selecting two probe positions in a literal (lower = rarer).
#[inline]
fn char_rank(u: u16) -> u8 {
    match u {
        0x20 => 20,                                    // space
        0x65 | 0x74 | 0x61 | 0x6f => 18,               // e, t, a, o
        0x69 | 0x6e | 0x73 | 0x72 => 16,               // i, n, s, r
        0x68 | 0x6c | 0x64 | 0x63 => 14,               // h, l, d, c
        0x75 | 0x6d | 0x66 | 0x70 | 0x67 | 0x77 => 12, // u, m, f, p, g, w
        0x61..=0x7a => 10,                             // other lowercase a..=z
        0x0a | 0x0d | 0x09 | 0x2e | 0x2c => 11,        // \n \r \t . ,
        0x30..=0x39 => 8,                              // 0..=9
        0x41..=0x5a => 6,                              // A..=Z
        0x00..=0x7F => 4,
        _ => 1,
    }
}

/// Picks two probe positions `pick1 < pick2` (preferring rare and distinct units).
fn pick_pair(text: &[u16]) -> (u32, u32) {
    if text.len() < 2 {
        return (0, 0);
    }
    let mut p1 = 0usize;
    let mut r1 = char_rank(text[0]);
    for (i, &u) in text.iter().enumerate().skip(1) {
        let r = char_rank(u);
        if r < r1 {
            r1 = r;
            p1 = i;
        }
    }
    let mut p2 = if p1 == 0 { text.len() - 1 } else { 0 };
    let mut best_key = (
        u8::from(text[p2] == text[p1]),
        char_rank(text[p2]),
        usize::MAX - p2.abs_diff(p1),
    );
    for (i, &u) in text.iter().enumerate() {
        if i == p1 {
            continue;
        }
        let key = (
            u8::from(u == text[p1]),
            char_rank(u),
            usize::MAX - i.abs_diff(p1),
        );
        if key < best_key {
            best_key = key;
            p2 = i;
        }
    }
    if p1 < p2 {
        (p1 as u32, p2 as u32)
    } else {
        (p2 as u32, p1 as u32)
    }
}

/// A plain text (optionally anchored with `^` / `$`).
#[derive(Debug)]
pub(crate) struct Atom {
    /// `None` if a unit is above U+00FF.
    one: Option<Box<[u8]>>,
    /// The other form of the subjects; if there is `one`, made for the first of them.
    two: OnceCell<Box<[u16]>>,
    anchor: Anchor,
    pick1: u32,
    pick2: u32,
}

impl Atom {
    /// The text of `pattern`, if an exec of it is a search for that text and no more.
    pub(crate) fn of(pattern: &Pattern<'_>, flags: Flags) -> Option<Atom> {
        if flags.contains(Flags::IGNORE_CASE) || flags.contains(Flags::STICKY) {
            return None;
        }
        // An optional group that cannot match leaves only its number: /(?=(a))?b/ is /b/ with an
        // unset group 1.
        if pattern.capture_count != 0 {
            return None;
        }
        let (text, anchor) = match pattern.tree {
            Tree::Atom(text) => (text, Anchor::None),
            Tree::Alternative(
                &[
                    Tree::Assertion(AssertionType::StartOfInput),
                    Tree::Atom(text),
                    Tree::Assertion(AssertionType::EndOfInput),
                ],
            ) => (text, Anchor::Exact),
            Tree::Alternative(
                &[
                    Tree::Assertion(AssertionType::StartOfInput),
                    Tree::Atom(text),
                ],
            ) => (text, Anchor::Start),
            _ => return None,
        };
        let surrogate = |u: &u16| (0xd800..=0xdfff).contains(u);
        if text.is_empty() || (flags.either_unicode() && text.iter().any(surrogate)) {
            return None;
        }
        if text.len() > CODE_FITS && (anchor != Anchor::None || has_few_different_characters(text))
        {
            return None;
        }
        let (pick1, pick2) = if anchor == Anchor::None {
            pick_pair(text)
        } else {
            (0, 0)
        };
        let one = latin1(text);
        let two = match one {
            Some(_) => OnceCell::new(),
            None => OnceCell::from(Box::from(text)),
        };
        Some(Atom {
            one,
            two,
            anchor,
            pick1,
            pick2,
        })
    }

    /// Runs matches from `start` on, resolving the wide slice once across all matches.
    #[inline(always)]
    pub(crate) fn exec_each<P: FnMut() -> bool>(
        &self,
        subject: Subject<'_>,
        mut start: usize,
        registers: &mut Vec<i32>,
        poll: &mut P,
        mut each: impl FnMut(&mut Vec<i32>) -> Option<usize>,
    ) -> Outcome {
        match (subject, &self.one) {
            (Subject::Latin1(units), Some(text)) => loop {
                let end = match self.anchor {
                    Anchor::None => {
                        search_bytes(text, units, start, self.pick1, self.pick2, registers, poll)
                    }
                    Anchor::Start => match_prefix_bytes(text, units, start, registers),
                    Anchor::Exact => match_exact_bytes(text, units, start, registers),
                };
                if end != Outcome::Match {
                    return end;
                }
                match each(registers) {
                    Some(next) => start = next,
                    None => return end,
                }
            },
            (Subject::Latin1(_), None) => Outcome::NoMatch,
            (Subject::Utf16(units), one) => {
                let wide = || one.iter().flatten().map(|&u| u16::from(u)).collect();
                let text = self.two.get_or_init(wide);
                loop {
                    let end = match self.anchor {
                        Anchor::None => {
                            search(text, units, start, self.pick1, self.pick2, registers, poll)
                        }
                        Anchor::Start => match_prefix(text, units, start, registers),
                        Anchor::Exact => match_exact(text, units, start, registers),
                    };
                    if end != Outcome::Match {
                        return end;
                    }
                    match each(registers) {
                        Some(next) => start = next,
                        None => return end,
                    }
                }
            }
        }
    }
}

/// `text` with one byte per unit, in a block of its exact size, if each unit fits.
pub(crate) fn latin1(text: &[u16]) -> Option<Box<[u8]>> {
    let fits = text.iter().fold(0, |all, &u| all | u) <= 0xff;
    fits.then(|| text.iter().map(|&u| u as u8).collect())
}

/// Writes `[start, end]` into `registers` without reallocation when space is already present.
#[inline(always)]
fn write_span(registers: &mut Vec<i32>, start: usize, end: usize) {
    if registers.len() >= 2 {
        registers[0] = start as i32;
        registers[1] = end as i32;
        registers.truncate(2);
    } else {
        registers.clear();
        registers.extend([start as i32, end as i32]);
    }
}

/// Inline byte-slice equality avoiding `bcmp` calls for short needles (`len <= 16`).
#[inline(always)]
fn eq_bytes(a: &[u8], b: &[u8]) -> bool {
    let n = a.len();
    debug_assert_eq!(n, b.len());
    if n <= 16 {
        if n >= 8 {
            let (Some(a0), Some(b0), Some(a1), Some(b1)) = (
                a.first_chunk::<8>(),
                b.first_chunk::<8>(),
                a.last_chunk::<8>(),
                b.last_chunk::<8>(),
            ) else {
                unreachable!()
            };
            return u64::from_ne_bytes(*a0) == u64::from_ne_bytes(*b0)
                && u64::from_ne_bytes(*a1) == u64::from_ne_bytes(*b1);
        }
        if n >= 4 {
            let (Some(a0), Some(b0), Some(a1), Some(b1)) = (
                a.first_chunk::<4>(),
                b.first_chunk::<4>(),
                a.last_chunk::<4>(),
                b.last_chunk::<4>(),
            ) else {
                unreachable!()
            };
            return u32::from_ne_bytes(*a0) == u32::from_ne_bytes(*b0)
                && u32::from_ne_bytes(*a1) == u32::from_ne_bytes(*b1);
        }
        if n >= 2 {
            let (Some(a0), Some(b0), Some(a1), Some(b1)) = (
                a.first_chunk::<2>(),
                b.first_chunk::<2>(),
                a.last_chunk::<2>(),
                b.last_chunk::<2>(),
            ) else {
                unreachable!()
            };
            return u16::from_ne_bytes(*a0) == u16::from_ne_bytes(*b0)
                && u16::from_ne_bytes(*a1) == u16::from_ne_bytes(*b1);
        }
        return n == 0 || a[0] == b[0];
    }
    a == b
}

#[inline(always)]
fn match_exact_bytes(
    text: &[u8],
    subject: &[u8],
    start: usize,
    registers: &mut Vec<i32>,
) -> Outcome {
    if start == 0 && subject.len() == text.len() && eq_bytes(subject, text) {
        write_span(registers, 0, text.len());
        Outcome::Match
    } else {
        Outcome::NoMatch
    }
}

#[inline(always)]
fn match_prefix_bytes(
    text: &[u8],
    subject: &[u8],
    start: usize,
    registers: &mut Vec<i32>,
) -> Outcome {
    if start == 0 && subject.len() >= text.len() && eq_bytes(&subject[..text.len()], text) {
        write_span(registers, 0, text.len());
        Outcome::Match
    } else {
        Outcome::NoMatch
    }
}

#[inline(always)]
fn match_exact(text: &[u16], subject: &[u16], start: usize, registers: &mut Vec<i32>) -> Outcome {
    if start == 0 && subject.len() == text.len() && subject == text {
        write_span(registers, 0, text.len());
        Outcome::Match
    } else {
        Outcome::NoMatch
    }
}

#[inline(always)]
fn match_prefix(text: &[u16], subject: &[u16], start: usize, registers: &mut Vec<i32>) -> Outcome {
    if start == 0 && subject.len() >= text.len() && &subject[..text.len()] == text {
        write_span(registers, 0, text.len());
        Outcome::Match
    } else {
        Outcome::NoMatch
    }
}

/// Latin-1 specialization of [`search`] using inline short-needle comparison.
fn search_bytes(
    text: &[u8],
    subject: &[u8],
    start: usize,
    pick1: u32,
    pick2: u32,
    registers: &mut Vec<i32>,
    poll: &mut dyn FnMut() -> bool,
) -> Outcome {
    let len = text.len();
    let Some(ends) = subject.len().checked_sub(len - 1) else {
        return Outcome::NoMatch;
    };
    let (p1, p2) = (pick1 as usize, pick2 as usize);
    let gap = p2 - p1;
    let (c1, c2) = (text[p1], text[p2]);
    let mut at = start;
    let mut left = SCAN_POLL_UNITS as usize;
    while at < ends {
        let to = ends.min(at + left);
        let hit = if len == 1 {
            crate::simd::scan::find_char_u8(&subject[at..to], u32::from(c1))
        } else {
            crate::simd::scan::find_pair_u8(&subject[at + p1..to + p2], gap, c1, c2)
        };
        let used = match hit {
            Some(i) => {
                let pos = at + i;
                let end = pos + len;
                if len <= 2 || eq_bytes(&subject[pos..end], text) {
                    write_span(registers, pos, end);
                    return Outcome::Match;
                }
                at = pos + 1;
                i + len
            }
            None => {
                let used = to - at;
                at = to;
                used
            }
        };
        if used < left {
            left -= used;
        } else {
            if poll() {
                return Outcome::Interrupted;
            }
            left = SCAN_POLL_UNITS as usize;
        }
    }
    Outcome::NoMatch
}

/// The first `text` (not empty) in `subject` at or after `start`: on [`Outcome::Match`],
/// `registers` holds its start and its end.
fn search<C: Char>(
    text: &[C],
    subject: &[C],
    start: usize,
    pick1: u32,
    pick2: u32,
    registers: &mut Vec<i32>,
    poll: &mut dyn FnMut() -> bool,
) -> Outcome {
    let len = text.len();
    let Some(ends) = subject.len().checked_sub(len - 1) else {
        return Outcome::NoMatch;
    };
    let (p1, p2) = (pick1 as usize, pick2 as usize);
    let gap = p2 - p1;
    let (c1, c2) = (text[p1], text[p2]);
    let mut at = start;
    let mut left = SCAN_POLL_UNITS as usize;
    while at < ends {
        let to = ends.min(at + left);
        let hit = if len == 1 {
            C::find_char(&subject[at..to], c1.value())
        } else {
            C::find_pair(&subject[at + p1..to + p2], gap, c1, c2)
        };
        let used = match hit {
            Some(i) => {
                let pos = at + i;
                let end = pos + len;
                if len <= 2 || &subject[pos..end] == text {
                    write_span(registers, pos, end);
                    return Outcome::Match;
                }
                at = pos + 1;
                i + len
            }
            None => {
                let used = to - at;
                at = to;
                used
            }
        };
        if used < left {
            left -= used;
        } else {
            if poll() {
                return Outcome::Interrupted;
            }
            left = SCAN_POLL_UNITS as usize;
        }
    }
    Outcome::NoMatch
}

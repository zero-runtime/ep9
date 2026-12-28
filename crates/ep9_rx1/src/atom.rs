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

use crate::ast::Tree;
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

/// A plain text.
#[derive(Debug)]
pub(crate) struct Atom {
    /// `None` if a unit is above U+00FF.
    one: Option<Box<[u8]>>,
    /// The other form of the subjects; if there is `one`, made for the first of them.
    two: OnceCell<Box<[u16]>>,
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
        let Tree::Atom(text) = pattern.tree else {
            return None;
        };
        let surrogate = |u: &u16| (0xd800..=0xdfff).contains(u);
        if text.is_empty() || (flags.either_unicode() && text.iter().any(surrogate)) {
            return None;
        }
        if text.len() > CODE_FITS && has_few_different_characters(text) {
            return None;
        }
        let one = latin1(text);
        let two = match one {
            Some(_) => OnceCell::new(),
            None => OnceCell::from(Box::from(text)),
        };
        Some(Atom { one, two })
    }

    /// The first match ([`search`]).
    #[inline(always)]
    pub(crate) fn exec(
        &self,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        poll: &mut dyn FnMut() -> bool,
    ) -> Outcome {
        match (subject, &self.one) {
            (Subject::Latin1(units), Some(text)) => search(text, units, start, registers, poll),
            (Subject::Latin1(_), None) => Outcome::NoMatch,
            (Subject::Utf16(units), one) => {
                let wide = || one.iter().flatten().map(|&u| u16::from(u)).collect();
                search(self.two.get_or_init(wide), units, start, registers, poll)
            }
        }
    }
}

/// `text` with one byte per unit, in a block of its exact size, if each unit fits.
pub(crate) fn latin1(text: &[u16]) -> Option<Box<[u8]>> {
    let fits = text.iter().fold(0, |all, &u| all | u) <= 0xff;
    fits.then(|| text.iter().map(|&u| u as u8).collect())
}

/// The first `text` (not empty) in `subject` at or after `start`: on [`Outcome::Match`],
/// `registers` holds its start and its end.
fn search<C: Char>(
    text: &[C],
    subject: &[C],
    start: usize,
    registers: &mut Vec<i32>,
    poll: &mut dyn FnMut() -> bool,
) -> Outcome {
    let (first, last, gap) = (text[0], text[text.len() - 1], text.len() - 1);
    // Each turn searches for a candidate in the starts [at, to): at most one poll of units.
    let Some(ends) = subject.len().checked_sub(gap) else {
        return Outcome::NoMatch;
    };
    let mut at = start;
    let mut left = SCAN_POLL_UNITS as usize;
    while at < ends {
        let to = ends.min(at + left);
        let window = &subject[at..to + gap];
        let hit = if gap == 0 {
            C::find_char(window, first.value())
        } else {
            C::find_pair(window, gap, first, last)
        };
        let used = match hit {
            Some(i) => {
                let end = at + i + text.len();
                if gap < 2 || subject[at + i + 1..end - 1] == text[1..gap] {
                    registers.clear();
                    registers.extend([(at + i) as i32, end as i32]);
                    return Outcome::Match;
                }
                at += i + 1;
                i + text.len()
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

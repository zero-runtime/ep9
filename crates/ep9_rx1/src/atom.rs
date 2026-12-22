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
//! The rules of an exec stay: one poll at the entry, one per [`SCAN_POLL_UNITS`] units read (the
//! units of a failed compare count, so a subject of near misses polls too). A text with a unit
//! above U+00FF has no Latin-1 match. In Unicode mode a text with a surrogate is not taken: a
//! lone one must not match half of a pair.

use crate::ast::Tree;
use crate::flags::Flags;
use crate::interpreter::{Char, Outcome, SCAN_POLL_UNITS};
use crate::parser::Pattern;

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

/// A plain text in both subject forms.
#[derive(Debug)]
pub(crate) struct Atom {
    /// `None` if a unit is above U+00FF.
    one: Option<Box<[u8]>>,
    two: Box<[u16]>,
}

impl Atom {
    /// The text of `pattern`, if an exec of it is a search for that text and no more.
    pub(crate) fn of(pattern: &Pattern, flags: Flags) -> Option<Atom> {
        if flags.contains(Flags::IGNORE_CASE) || flags.contains(Flags::STICKY) {
            return None;
        }
        // An optional group that cannot match leaves only its number: /(?=(a))?b/ is /b/ with an
        // unset group 1.
        if pattern.capture_count != 0 {
            return None;
        }
        let Tree::Atom(text) = &pattern.tree else {
            return None;
        };
        let surrogate = |u: &u16| (0xd800..=0xdfff).contains(u);
        if text.is_empty() || (flags.either_unicode() && text.iter().any(surrogate)) {
            return None;
        }
        if text.len() > CODE_FITS && has_few_different_characters(text) {
            return None;
        }
        Some(Atom {
            one: text.iter().map(|&u| u8::try_from(u).ok()).collect(),
            two: text.as_slice().into(),
        })
    }

    /// The first match in Latin-1 units ([`search`]).
    #[inline]
    pub(crate) fn exec_u8(
        &self,
        subject: &[u8],
        start: usize,
        registers: &mut Vec<i32>,
        poll: &mut dyn FnMut() -> bool,
    ) -> Outcome {
        match &self.one {
            Some(text) => search(text, subject, start, registers, poll),
            None if poll() => Outcome::Interrupted,
            None => Outcome::NoMatch,
        }
    }

    /// The first match in UTF-16 units ([`search`]).
    #[inline]
    pub(crate) fn exec_u16(
        &self,
        subject: &[u16],
        start: usize,
        registers: &mut Vec<i32>,
        poll: &mut dyn FnMut() -> bool,
    ) -> Outcome {
        search(&self.two, subject, start, registers, poll)
    }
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
    if poll() {
        return Outcome::Interrupted;
    }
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

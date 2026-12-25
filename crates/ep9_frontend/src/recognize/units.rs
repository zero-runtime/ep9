//! An upper bound of the estimate of layer 0 (`prescan.rs`) for a text that the recognizer takes, so
//! that a file needs that scan only when the bound is over the cap (H01 B3).
//!
//! The estimate counts 1 for each open bracket and for each token that nests without one, until the
//! token stops to count: at a `,`, at the end of a statement, or with the bracket that it stands in.
//! The bound counts the same tokens and takes them back at fewer places.
//!
//! | # | The count goes back | Why the estimate is not above it there |
//! |---|---|---|
//! | U1 | After `( .. )`, `[ .. ]`, `{ .. }` of an expression, the body of a class and a function (parameters and body): to the value before them | The scan drops the frame of a bracket at its end, with all that it counts |
//! | U2 | Where a statement of a list starts, after a `;` or a `}`: to the value at the start of the list | The scan drops what the last statement left. Not before a `while` (it could end a `do`), and after a `}` not before a token that can go on with an expression |
//! | U3 | After a `,` of arguments, an array or an object: to the value at the first element | The scan ends every expression of the bracket there, and nothing else counts in it |
//! | U4 | Nowhere else: a statement that ends with its line leaves its units | The scan takes some of these for one statement (`if (a) break` and a new line) |
//!
//! Two places have a constant: the frame of the program, and one regex literal, whose groups count
//! only while it is read (`regex_check::check_one` has their bound).

use super::MAX_NEST;
use super::lex::{Lexer, T};
use crate::prescan::REGEX_WEIGHT;

impl T {
    /// The tokens that the scan counts, also as a name, as a binary `+` or as a postfix `++`. The parser
    /// adds the `:` of a label and the `${` of a template.
    #[inline(always)]
    pub(super) const fn units(self) -> u32 {
        const FIRST: u8 = T::LBrace as u8;
        ((self as u8).wrapping_sub(FIRST) <= T::Yield as u8 - FIRST) as u32
    }
}

impl<const FILE: bool> Lexer<'_, FILE> {
    /// The units before the current token.
    #[inline]
    pub(super) fn units_before(&self) -> u32 {
        if !FILE {
            return 0;
        }
        self.units.saturating_sub(self.kind.units())
    }

    #[inline(always)]
    fn units_back(&mut self, to: u32) {
        if !FILE {
            return;
        }
        self.most_units = self.most_units.max(self.units);
        self.units = to + self.kind.units();
    }

    /// The `:` of a label, or the `${` of a template.
    #[inline(always)]
    pub(super) fn one_unit(&mut self) {
        if FILE {
            self.units += 1;
        }
    }

    /// U1. The last token ended brackets; before them the count was `units`.
    #[inline]
    pub(super) fn brackets_closed(&mut self, units: u32) {
        self.units_back(units);
    }

    /// U3. A `,` stands before the current token, in a bracket with `units` before it.
    #[inline]
    pub(super) fn element_starts(&mut self, units: u32) {
        self.units_back(units + 1);
    }

    /// U2. The current token starts a statement (or a `case`) of a list with `units` before its first
    /// one.
    #[inline]
    pub(super) fn statement_starts(&mut self, units: u32) {
        if !FILE {
            return;
        }
        let ended = match self.last_byte() {
            b';' => self.kind != T::While,
            b'}' => match self.kind {
                T::Ident => !matches!(self.text(), b"of" | b"as" | b"satisfies"),
                T::LParen | T::LBracket | T::Template | T::Slash | T::SlashAssign => false,
                T::Plus | T::Minus | T::While => false,
                _ => true,
            },
            _ => false,
        };
        if ended {
            self.units_back(units);
        }
    }

    /// The bound, at the end of the text.
    pub(super) fn units_bound(&self) -> u32 {
        let most = self.most_units.max(self.units);
        if FILE {
            most + 1 + REGEX_WEIGHT * MAX_NEST
        } else {
            0
        }
    }
}

//! The entry guesses of objects in dictionary mode (DICT-GUESS): for a named load or store in the
//! bytecode, the number of the table entry where it found its property last time.
//!
//! ```text
//!  o.name at pc ─► i = guess(pc) ─► entry i of the table of `o` has the key `name`?
//!                                     yes ─► that entry                    (one compare)
//!                                     no  ─► the search ─► note(pc, i) ─► the entry it found
//!                                                     └► not in the table: note_absent(pc)
//! ```
//!
//! A guess is never trusted: `props::dict_guess` looks at the key of that entry, and at the size of
//! the table, on each use. So no guess can be wrong, only useless, and nothing has to empty the
//! guesses: not a GC, not a delete, not a move of an object to another table. Two instructions with
//! the same place only take turns. The guesses hold no Value and no address, they are in no export,
//! and they decide nothing but which entry is looked at first.

use core::cell::Cell;

/// The number of guesses: one byte each.
const GUESSES: usize = 1024;

/// The guess "the table did not have the name last time" (a method of the prototype, for example).
pub(crate) const ABSENT: usize = u8::MAX as usize;

/// The guesses of an isolate (`ShapeCache`).
pub(crate) struct Guesses([Cell<u8>; GUESSES]);

impl Default for Guesses {
    fn default() -> Guesses {
        Guesses([const { Cell::new(0) }; GUESSES])
    }
}

impl Guesses {
    /// The place of the instruction at `pc`: code of up to [`GUESSES`] bytes shares none.
    #[inline(always)]
    fn at(&self, pc: *const u8) -> &Cell<u8> {
        let a = pc.addr();
        &self.0[(a ^ (a >> 10)) & (GUESSES - 1)]
    }

    /// The entry number to look at first for the instruction at `pc`. It can be any number.
    #[inline(always)]
    pub(crate) fn guess(&self, pc: *const u8) -> usize {
        usize::from(self.at(pc).get())
    }

    /// The instruction at `pc` found its property at entry `i`. A number from [`ABSENT`] on is not
    /// kept.
    #[inline(always)]
    pub(crate) fn note(&self, pc: *const u8, i: usize) {
        if i < ABSENT {
            self.at(pc).set(i as u8);
        }
    }

    /// The instruction at `pc` did not find its property in the table.
    #[inline(always)]
    pub(crate) fn note_absent(&self, pc: *const u8) {
        self.at(pc).set(ABSENT as u8);
    }
}

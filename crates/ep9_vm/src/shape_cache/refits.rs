//! The refits that ran since the last collection (OBJECTS-FAST, `shape/refit.rs`): (shape, change)
//! gives the shape that it led to, so the next object of that shape takes no walk through the
//! transition tree. And the credit: how many new shapes refits may still make in this isolate, for
//! functions and for all other objects ([`Purse`]).
//!
//! ```text
//!  (ShapeId, change code) ─► entry ─► the new ShapeId      the shapes live until a collection,
//!                                 └► 0: a limit stops it   which empties the table
//!  credit   a refit of a known way +1, a collection +1/32 of the full credit; a new shape -PRICE,
//!           an object that goes to dictionary mode after refits -PRICE (a function: nothing)
//!           none left: a refit that needs a new shape is not done, nor a delete that is not in the
//!           table
//! ```
//!
//! So a program that changes objects always in new ways pays for a small number of shapes and then
//! gets dictionary objects, as before; one that changes them in the same ways keeps its credit. A
//! collection frees the shapes that no object has, so the ways of a long-running program become new
//! again: the refill pays for them, and it is little work beside a collection.

use core::cell::Cell;

use crate::shape;

const BITS: u32 = 7;
const ENTRIES: usize = 1 << BITS;

/// The credit that a new shape costs.
pub(crate) const PRICE: u32 = 16;

/// Whose credit pays for a new shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purse {
    /// All objects that are no function: 1,024 shapes.
    Objects,
    /// Functions: 4,096 shapes. A program has fewer of them, and the code of a class reads them
    /// often, so what the other objects do does not take their credit. A limit is there because each
    /// function can have a prototype of its own, and so a tree of its own.
    Functions,
}

impl Purse {
    /// The most credit, and that of a new isolate.
    pub(crate) const fn full(self) -> u32 {
        match self {
            Purse::Objects => 1024 * PRICE,
            Purse::Functions => 4 * 1024 * PRICE,
        }
    }
}

/// An entry. An empty one has the key 0, which is no ShapeId with a code.
struct Entry {
    /// The ShapeId in the high half, the code of the change in the low half.
    key: Cell<u64>,
    to: Cell<u32>,
    /// [`Refits::changes`] when the field bits of the two shapes were compared.
    seen: Cell<u32>,
}

/// What the table says about a change.
pub(crate) struct Known {
    /// The shape that it leads to, or `None` if a limit stops it.
    pub to: Option<u64>,
    /// No field bits changed since the two shapes were compared.
    pub settled: bool,
}

/// The table and the credit of an isolate (`ShapeCache`).
pub(crate) struct Refits {
    entries: [Entry; ENTRIES],
    used: Cell<bool>,
    /// The credit of each [`Purse`].
    credit: [Cell<u32>; 2],
    /// Counts the in-place changes of field bits in the isolate (it may wrap: an entry lives only
    /// until the next collection).
    changes: Cell<u32>,
}

impl Default for Refits {
    fn default() -> Refits {
        Refits {
            entries: [const {
                Entry {
                    key: Cell::new(0),
                    to: Cell::new(0),
                    seen: Cell::new(0),
                }
            }; ENTRIES],
            used: Cell::new(false),
            credit: [Purse::Objects, Purse::Functions].map(|p| Cell::new(p.full())),
            changes: Cell::new(0),
        }
    }
}

impl Refits {
    /// The key and the entry of (`s`, `code`).
    #[inline(always)]
    fn at(&self, s: u64, code: u32) -> (u64, &Entry) {
        let key = (s << 32) | u64::from(code);
        let h = (key ^ (key >> 29)).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - BITS);
        (key, &self.entries[h as usize])
    }

    /// What the change `code` of the tree shape `s` led to, if it ran since the last collection. Not a
    /// GC point.
    #[inline(always)]
    pub(crate) fn find(&self, s: u64, code: u32) -> Option<Known> {
        let (key, e) = self.at(s, code);
        // The shape region starts at the cage base: the high half of all shape values is one.
        let to = (s & !u64::from(u32::MAX)) | u64::from(e.to.get());
        (e.key.get() == key).then(|| Known {
            to: (e.to.get() != 0).then_some(to),
            settled: e.seen.get() == self.changes.get(),
        })
    }

    /// Field bits of a shape changed in place.
    pub(super) fn bits_changed(&self) {
        self.changes.set(self.changes.get().wrapping_add(1));
    }

    /// The change `code` of `s` led to `to`, whose field bits allow now what those of `s` do; or a
    /// limit that holds until the next collection stopped it. Not a GC point.
    pub(crate) fn note(&self, s: u64, code: u32, to: Option<u64>) {
        debug_assert!(to.is_none_or(|to| shape::is_shape(to) && s >> 32 == to >> 32));
        let (key, e) = self.at(s, code);
        e.key.set(key);
        e.to.set(to.map_or(0, |to| to as u32));
        e.seen.set(self.changes.get());
        self.used.set(true);
    }

    /// A collection runs: empties the table (it may free the shapes) and refills the credit.
    pub(super) fn flush(&self) {
        for p in [Purse::Objects, Purse::Functions] {
            let c = &self.credit[p as usize];
            c.set((c.get() + p.full() / 32).min(p.full()));
        }
        if self.used.replace(false) {
            self.entries.iter().for_each(|e| e.key.set(0));
        }
    }

    /// True if nothing used the credit (or all of it came back). The table is a cache, and `changes` only says
    /// which of its entries still hold.
    pub(super) fn has_full_credit(&self) -> bool {
        let Refits {
            entries: _,
            used: _,
            credit,
            changes: _,
        } = self;
        [Purse::Objects, Purse::Functions].map(Purse::full) == credit.each_ref().map(Cell::get)
    }

    /// The new shapes that the credit of `p` still pays.
    pub(crate) fn room(&self, p: Purse) -> u32 {
        self.credit[p as usize].get() / PRICE
    }

    /// A refit was done and made `made` new shapes, an add made one, or an object gave up (1): `p` pays.
    pub(crate) fn pay(&self, p: Purse, made: u32) {
        let c = &self.credit[p as usize];
        c.set(if made == 0 {
            (c.get() + 1).min(p.full())
        } else {
            c.get().saturating_sub(made * PRICE)
        });
    }
}

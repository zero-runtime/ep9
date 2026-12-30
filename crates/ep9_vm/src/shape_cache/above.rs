//! What the prototypes of an object have under a name (NAMES-ABOVE): for a load that no inline cache can
//! answer, because the receiver is in dictionary mode or the name is a symbol in a variable.
//!
//! ```text
//!  o.name, o[symbol]; `o` does not have the name itself
//!    (ShapeId of o, name) ─► an entry of this epoch ─► nobody above has it: undefined
//!                                                  └► the holder and the place: the value there now, or
//!                                                     the ACCESSOR_PAIR, whose getter the caller runs
//!                         └► none ─► the walk over the chain, and an entry for the next load if
//!                                    the pair wants one ([`Above::wants`])
//! ```
//!
//! | Question | Answer |
//! |---|---|
//! | Which prototypes does the entry speak of? | the shape names the first one, also a shared shape of dictionary mode |
//! | Did one of them get, lose or redefine a property, or another prototype? | `ShapeState::proto_epoch` counts each such change (`shape::note_change`) |
//! | Did a value change? | the entry holds no value but its place, as an inline cache does |
//! | Does `o` have the name itself? | a fast shape says so, and an entry is made only after a lookup in it; for a shape of dictionary mode the caller asks the table of `o` first |
//! | Can the cells of an entry die? | every collection empties the cache |
//!
//! No entry for a chain with an object whose hooks answer names (a proxy), a holder in dictionary mode, a
//! lazy property that is not made yet, a name that an exotic own property may have, and an array index:
//! whether an object has elements is not in its shape.
//!
//! `o[k]` with a string takes the walk: a site can ask one table for any number of names, and each of them
//! would need an entry (a list of words, a table of keywords).
//!
//! A megamorphic site has no case for a getter (`ic::record`), so its getters are found here
//! (`slow::property::mega_front`).
//!
//! A program that asks for more pairs in turn than there are places finds few of them here and still pays for
//! each search. So each kind of request ([`Use`]) has a credit: an answer adds 1, a request with no answer
//! takes 1 (not the one that fills a free place), and at 0 the kind rests: its next requests go straight to
//! the walk, [`REST_MIN`] of them, and 4 times as many each time that the credit was not full in between, up
//! to [`REST_MAX`].

use core::cell::Cell;

use crate::exotic;
use crate::frame::{HOLE, NULL, UNDEFINED};
use crate::key::{self, Probe};
use crate::kinds as kind;
use crate::object::{self, attr, obj};
use crate::property::may_be_exotic;
use crate::props;
use crate::runtime::Runtime;
use crate::shape;

/// log2 of the number of entries: 16 KiB. On 4 large programs (a compiler, a bundler, a linter, a CSS tool)
/// 128, 512 and 2,048 entries take the same number of instructions. With 128 classes in turn at one site, 128
/// entries have many places with two pairs, 512 have few.
const BITS: u32 = 9;
/// The number of entries (32 bytes each).
const ENTRIES: usize = 1 << BITS;

/// The largest credit of a [`Use`].
pub(crate) const FULL: i32 = 256;
/// The credit of a [`Use`] at the start and after a rest.
pub(crate) const START: i32 = FULL / 2;
/// How many requests go straight to the walk when a credit is used up: the first time, and at most.
pub(crate) const REST_MIN: i32 = 16 * FULL;
pub(crate) const REST_MAX: i32 = 256 * FULL;

/// The attributes for "the stored properties do not tell" ([`Above::walk`]): no property has them.
const NOT_TOLD: i32 = -1;
/// The place of "no object above has the name".
const NOWHERE: u32 = u32::MAX;
/// The bit of a place in the SLOTS cell of the holder.
const IN_SLOTS: u32 = 1;
/// The bit of a place that holds an ACCESSOR_PAIR.
const PAIR: u32 = 2;

struct Entry {
    /// The atom or the symbol; 0: an empty entry.
    key: Cell<u64>,
    /// The object that has it, if the place is not [`NOWHERE`].
    holder: Cell<u64>,
    /// The ShapeId of the receiver.
    shape: Cell<u32>,
    /// `ShapeState::proto_epoch` at the walk.
    epoch: Cell<u32>,
    /// The byte offset of the field (a multiple of 8), plus [`IN_SLOTS`] and [`PAIR`].
    place: Cell<u32>,
    /// The last pair that asked for this place while another one had it ([`Above::wants`]).
    asked: Cell<u32>,
}
const _: () = assert!(core::mem::size_of::<Entry>() == 32);

/// Who asks: each kind of request has its own credit ([`Above::get`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Use {
    /// A name that the table of an object in dictionary mode does not have.
    Name,
    /// A load of a megamorphic site that the stub cache does not answer: a getter of a prototype.
    Getter,
    /// A symbol in a variable.
    Symbol,
}

/// The cache of an isolate (`ShapeCache`).
pub(crate) struct Above {
    entries: Box<[Entry; ENTRIES]>,
    /// The credit of each [`Use`], at most [`FULL`]; below 0: the number of requests that still rest.
    credit: [Cell<i32>; 3],
    /// The length of the next rest of each [`Use`].
    rest: [Cell<i32>; 3],
    /// An entry was made since the last collection.
    used: Cell<bool>,
}

impl Default for Above {
    fn default() -> Above {
        // SAFETY: an `Entry` is integers in `Cell`s, and all bits 0 are a valid value of each: the empty entry.
        // Nothing is written here: a program that makes no entry does not pay for the table.
        let entries = unsafe { Box::<[Entry; ENTRIES]>::new_zeroed().assume_init() };
        Above {
            entries,
            credit: [const { Cell::new(START) }; 3],
            rest: [const { Cell::new(REST_MIN) }; 3],
            used: Cell::new(false),
        }
    }
}

impl Above {
    #[inline(always)]
    fn entry(&self, id: u32, key: u64) -> &Entry {
        // A SHAPE cell has 64 bytes, and a key is a cell address. The shapes of classes that are made one
        // after the other have the same distance: the product spreads them over all entries.
        let h = (u64::from(id >> 6) ^ (key >> 3)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        &self.entries[(h >> (64 - BITS)) as usize]
    }

    /// What the chain above the object `o` has for `key`, an atom or a symbol: the value of a data property
    /// or an ACCESSOR_PAIR, and which of them (`attr::ACCESSOR`, no other attribute); undefined for a name
    /// that nobody there has. `None`: not known. If `o` is in dictionary mode, the caller knows that its
    /// table does not have the name. Not a GC point.
    #[inline(always)]
    pub(crate) fn get(&self, rt: &Runtime, o: u64, key: u64, by: Use) -> Option<(u64, i32)> {
        if self.skips(by) {
            return None;
        }
        self.search(rt, o, key, by)
    }

    /// True if the requests of `by` rest: this one goes straight to the walk, and is counted.
    #[inline(always)]
    pub(crate) fn skips(&self, by: Use) -> bool {
        let credit = &self.credit[by as usize];
        let c = credit.get();
        if c < 0 {
            credit.set(if c == -1 { START } else { c + 1 });
        }
        c < 0
    }

    /// [`Self::get`] of a kind of request that does not rest ([`Self::skips`]).
    #[inline(always)]
    pub(crate) fn search(&self, rt: &Runtime, o: u64, key: u64, by: Use) -> Option<(u64, i32)> {
        let credit = &self.credit[by as usize];
        let c = credit.get();
        let id = shape::shape_of(o) as u32;
        let e = self.entry(id, key);
        if e.key.get() != key || e.shape.get() != id || e.epoch.get() != rt.shapes.proto_epoch.get()
        {
            if c == 0 {
                self.used_up(by);
            } else {
                credit.set(c - 1);
            }
            return None;
        }
        if c == FULL {
            self.rest[by as usize].set(REST_MIN);
        } else {
            credit.set(c + 1);
        }
        let place = e.place.get();
        let hit = if place == NOWHERE {
            (UNDEFINED, 0)
        } else {
            let c = object::cell(e.holder.get());
            let c = if place & IN_SLOTS == 0 {
                c
            } else {
                object::cell(object::rd(c, obj::SLOTS))
            };
            let kind = if place & PAIR == 0 { 0 } else { attr::ACCESSOR };
            (object::rd(c, (place & !(IN_SLOTS | PAIR)) as usize), kind)
        };
        debug_assert_eq!(
            crate::property::stored_get_above(rt, o, key).map(|(v, a)| (v, a & attr::ACCESSOR)),
            Some(hit),
            "a stale entry"
        );
        #[cfg(test)]
        HITS.with(|n| n.set(n.get() + 1));
        Some(hit)
    }

    /// The credit of `by` is 0 and a request had no answer: the rest starts.
    #[cold]
    #[inline(never)]
    fn used_up(&self, by: Use) {
        let next = &self.rest[by as usize];
        let n = next.get();
        self.credit[by as usize].set(-n);
        next.set((4 * n).min(REST_MAX));
    }

    /// [`Self::get`], and the walk for a load that has no entry: what `property::stored_get_above` gives
    /// (`None`: the stored properties do not tell). `o` is of a kind with no hooks, and its own storage does
    /// not have `key`. Not a GC point.
    #[inline(always)]
    pub(crate) fn find(&self, rt: &Runtime, o: u64, key: u64, by: Use) -> Option<(u64, i32)> {
        match self.get(rt, o, key, by) {
            None if self.rests(by) => crate::property::stored_get_above(rt, o, key),
            None => self.miss(rt, o, key, by),
            hit => hit,
        }
    }

    /// True if the requests of `by` rest: no entry is read or made for them.
    #[inline(always)]
    pub(crate) fn rests(&self, by: Use) -> bool {
        self.credit[by as usize].get() < 0
    }

    /// [`Self::find`] after [`Self::get`] had no answer. Not a GC point.
    #[inline(always)]
    pub(crate) fn miss(&self, rt: &Runtime, o: u64, key: u64, by: Use) -> Option<(u64, i32)> {
        let (v, a) = self.walk(rt, o, key, by);
        (a != NOT_TOLD).then_some((v, a))
    }

    /// True if the pair (shape of `o`, `key`), which has no entry, is to get one: at once in a free place,
    /// and the second time in a row in a place that another pair has, or that the pair itself had before a
    /// prototype changed. So a program that has more pairs than there are places, or that changes a prototype
    /// before each load, pays for the walks and not for entries that it never reads. No request of a kind that
    /// rests gets one. Not a GC point.
    #[inline(always)]
    pub(crate) fn wants(&self, rt: &Runtime, o: u64, key: u64, by: Use) -> bool {
        if self.rests(by) {
            return false;
        }
        let e = self.entry(shape::shape_of(o) as u32, key);
        // Two pairs with one number: the entry changes hands one time earlier.
        let epoch = rt.shapes.proto_epoch.get().rotate_left(20);
        let pair = shape::shape_of(o) as u32 ^ key as u32 ^ epoch;
        e.key.get() == 0 || e.asked.replace(pair) == pair
    }

    /// [`Self::find`] with no entry. The attributes [`NOT_TOLD`]: `None`, in a form that comes back in two
    /// registers. Not a GC point.
    #[inline(never)]
    fn walk(&self, rt: &Runtime, o: u64, key: u64, by: Use) -> (u64, i32) {
        let hit = if self.wants(rt, o, key, by) {
            self.fill(rt, o, key, by)
        } else {
            crate::property::stored_get_above(rt, o, key)
        };
        hit.unwrap_or((UNDEFINED, NOT_TOLD))
    }

    /// The walk, and the entry for the next load. Not a GC point.
    #[inline(never)]
    pub(crate) fn fill(&self, rt: &Runtime, o: u64, key: u64, by: Use) -> Option<(u64, i32)> {
        debug_assert!(!exotic::is_hooked(kind::cell_kind(o)));
        debug_assert!(props::own_get_with(rt, o, key, Probe::Bits).is_none());
        if may_be_exotic(rt, kind::cell_kind(o), o, key) {
            return None;
        }
        let from = shape::shape_of(o);
        let mut p = shape::proto(from);
        let (hit, place) = loop {
            if p == NULL {
                break ((UNDEFINED, 0), NOWHERE);
            }
            let k = kind::cell_kind(p);
            if exotic::is_hooked(k) {
                return None;
            }
            let s = shape::shape_of(p);
            if shape::is_dictionary(s) {
                match props::own_get_with(rt, p, key, Probe::Bits) {
                    Some((HOLE, a)) if a & attr::ACCESSOR == 0 => return None,
                    Some(hit) => return Some(hit),
                    None => {}
                }
            } else if let Some(f) = super::lookup(rt, s, key, Probe::Bits) {
                let hit = (props::field_get(p, s, f.index), f.details.attrs());
                let pair = hit.1 & attr::ACCESSOR != 0;
                if !pair && hit.0 == HOLE {
                    return None;
                }
                let (slots, off) = props::field_place(s, f.index);
                let place = if slots { IN_SLOTS } else { 0 } | if pair { PAIR } else { 0 };
                break (hit, off as u32 | place);
            }
            if may_be_exotic(rt, k, p, key) {
                return None;
            }
            p = shape::proto(s);
        };
        let now = rt.shapes.proto_epoch.get();
        if now != shape::EPOCH_SATURATED && !key::is_index_key(key) {
            let e = self.entry(from as u32, key);
            if e.key.replace(key) == 0 {
                let credit = &self.credit[by as usize];
                credit.set((credit.get() + 1).min(FULL));
            }
            e.holder.set(p);
            e.shape.set(from as u32);
            e.epoch.set(now);
            e.place.set(place);
            self.used.set(true);
        }
        Some(hit)
    }

    /// The place of the pair (shape of `o`, `key`) (tests).
    #[cfg(test)]
    pub(crate) fn place_of(&self, o: u64, key: u64) -> usize {
        let e: *const Entry = self.entry(shape::shape_of(o) as u32, key);
        self.entries
            .iter()
            .position(|x| core::ptr::eq(x, e))
            .unwrap()
    }

    /// The credit of `by` (tests).
    #[cfg(test)]
    pub(crate) fn credit(&self, by: Use) -> i32 {
        self.credit[by as usize].get()
    }

    /// Empties the cache (every collection). A kind that rests goes on to rest: its pairs are still too many.
    pub(super) fn flush(&self) {
        if self.used.replace(false) {
            for e in &self.entries[..] {
                e.key.set(0);
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: how many loads of this thread an entry answered.
    pub(crate) static HITS: Cell<u32> = const { Cell::new(0) };
}

//! Refits: the fast shape of an object after a step that is no add and no delete of its last
//! property (OBJECTS-FAST; H17 "Dictionary mode"). `props/refit.rs` has the object side: the
//! values, and when an object has had enough and goes to dictionary mode.
//!
//! ```text
//!  shape {a, b, c}                 the new shape is the one that the same adds give:
//!   delete b                        root ─> a ─> c
//!   b not writable                  root ─> a ─> b' ─> c
//!   [[Prototype]] = p               root of p ─> a ─> b ─> c
//!   frozen                          locked root ─> a' ─> b' ─> c'
//!
//!  a prototype (a unique shape)    a new unique shape with a changed copy of the descriptors
//! ```
//!
//! Rules:
//! - A refit makes no new sort of shape. In the transition tree it walks from the last shape that
//!   the change does not touch (or from a root) and takes the transitions of the other properties
//!   in their order. So two objects that come to the same keys, attributes, prototype and level
//!   share one shape, whatever the way was, and descriptor `i` still has field `i`.
//! - The **locked** tree has the shapes of objects that are not extensible: its root has no
//!   [`flag::EXTENSIBLE`], and each shape has the flags of its parent. (A prototype that is not
//!   extensible keeps a unique shape, without the flag: it is in no tree.) No add of a program may take
//!   one of its transitions, so each add asks [`is_extensible`] first (§10.1.6.3 step 2.b): in fast mode
//!   alone [`takes_adds`] says it. Four things take them: refits; the `prototype` that the first read
//!   makes on a function, which was there for the spec before the lock (`exotic.rs`); the identity
//!   hash of a key of a Map, which is no property (`ordered_table.rs`); and the private field of a host
//!   (`Cx::private_define`: a wrap of Node-API), which is none either.
//! - A transition that is there costs a search. Behind the first one that is not, none is: so a
//!   refit knows there how many shapes it has to make, and it makes all of them or none ([`Room`]).
//! - Field bits: the new field allows what the old one allowed (`field_rep.rs`), as in
//!   [`with_elements_kind`]. A field with a new value ([`Change::Attrs`]) starts with its bits.
//! - An object can come back to a shape that it had before, with other values. So one that leaves the
//!   family of a field clears the const bit of that field ([`leave`]): the bit stays only while each
//!   object of the family still has the value that it got there first. One that goes to dictionary mode,
//!   becomes a prototype or gets another elements kind never comes back, so it clears nothing.

use super::*;

/// True if an object with the shape `s` can get a new property with no look at anything else than its own
/// keys: it is in fast mode and extensible. (A shape of the locked tree is fast too.) Not a GC point.
#[inline(always)]
pub(crate) fn takes_adds(s: u64) -> bool {
    flags(s) & (flag::DICTIONARY | flag::EXTENSIBLE) == flag::EXTENSIBLE
}

/// What a refit changes.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Change {
    /// Property `i` goes away.
    Without(usize),
    /// Property `i` has the attributes `attrs`, and its new value the field bits `bits`
    /// (`field_rep::initial`).
    Attrs { i: usize, attrs: i32, bits: i32 },
    /// The `[[Prototype]]` is this object or null. Not for a unique shape ([`with_proto`]).
    Proto(u64),
    /// Not extensible, and each property loses the attributes `less` (an accessor has no
    /// `WRITABLE` to lose, and a private name is no property: it keeps its attributes).
    Lock { less: i32 },
}

/// How many shapes a refit may make: it counts down. A unique shape counts as one, a root as none.
pub(crate) type Room = u32;

/// The most properties from the changed one on: past it the search costs more than the inline caches
/// give back, and an object with so many properties is more likely a map.
pub(crate) const MAX_STEPS: usize = 64;
/// The most properties of a prototype whose descriptors a refit copies.
pub(crate) const MAX_COPY: usize = 128;

/// True if a refit makes no new child of the tree shape `to`: half of the transitions of a shape
/// ([`MAX_TRANSITIONS`]) are for the objects that get there by adds alone. (No add takes one of the
/// locked tree.) Else the keys behind a deleted one, which had places under that one before, could take
/// all places of a root, and each object with another first key would be a dictionary.
pub(crate) fn is_crowded(to: u64) -> bool {
    is_extensible(to) && transition_count(to) >= MAX_TRANSITIONS / 2
}

/// The shape for an object with the fast shape `s` after `change`, and `room` is less the shapes that
/// it made. `None`, and it made no shape: they would be more than `room`, or `s` has more than
/// [`MAX_STEPS`] properties there, or a limit of [`add`] stops it. The fields of the new shape hold
/// what those of `s` allow. GC point.
pub(crate) fn refit(rt: &Runtime, s: u64, change: Change, room: &mut Room) -> Option<u64> {
    debug_assert!(!is_dictionary(s));
    if flags(s) & flag::UNIQUE != 0 {
        return refit_unique(rt, s, change, room);
    }
    let (first, skip) = change.moves();
    let n = count(s);
    let code = change.code();
    let known = &rt.shape_cache.refits();
    if let Some(k) = known.find(s, code)
        && k.to.is_none_or(|to| change.fits(to))
    {
        let to = k.to?;
        if !k.settled {
            leave(rt, s, first);
            for i in first + skip..n {
                hold(
                    rt,
                    changed(change, i, 0, details_at(s, i)).field_bits(),
                    to,
                    i - skip,
                );
            }
            known.note(s, code, Some(to));
        } else if let Change::Attrs { i, bits, .. } = change {
            hold(rt, bits, to, i);
        }
        return Some(to);
    }
    // A delete is what a map does all the time: with no credit it takes only a way of the table.
    if *room == 0 && matches!(change, Change::Without(_)) {
        return None;
    }
    if n - first > MAX_STEPS {
        return None;
    }
    // GC points below: every shape lives in a Rust local (CSS), and a child holds its parents.
    let base = match change {
        Change::Without(i) | Change::Attrs { i, .. } => ancestor(s, i),
        Change::Proto(p) => {
            let info = proto_info_for(rt, p);
            root_with(rt, s, info, flags(s), *room)?
        }
        Change::Lock { .. } => {
            // (the prototype of a shape is in prototype mode: this makes nothing)
            let info = proto_info_for(rt, proto(s));
            root_with(rt, s, info, flags(s) & !flag::EXTENSIBLE, *room)?
        }
    };
    leave(rt, s, first);
    let mut to = base;
    for i in first + skip..n {
        let (key, old) = entry_at(s, i);
        let d = changed(change, i, key, old);
        // Stored keys are atoms and symbols: they compare by bits.
        to = match find_transition(to, key, d.attrs(), Probe::Bits) {
            Some(child) => {
                hold(rt, d.field_bits(), child, i - skip);
                child
            }
            None => {
                // A new shape has no transition: each one from here on has to be made.
                if (*room as usize) < n - i {
                    return None;
                }
                let added = if is_crowded(to) {
                    Added::Dictionary
                } else {
                    add_with(rt, to, key, d.attrs(), d.field_bits())
                };
                match added {
                    Added::Shape(child) => {
                        *room -= 1;
                        child
                    }
                    Added::Dictionary => {
                        // (the code of a prototype is a part of its address: no answer for it)
                        if !matches!(change, Change::Proto(_)) {
                            known.note(s, code, None);
                        }
                        return None;
                    }
                }
            }
        };
    }
    debug_assert!(count(to) == n - skip && capacity(to) == capacity(s));
    known.note(s, code, Some(to));
    Some(to)
}

impl Change {
    /// The change as a number, for the table of the refits that ran. The value of a new prototype is
    /// not in it ([`Change::fits`]).
    #[inline(always)]
    fn code(self) -> u32 {
        // (an index is below MAX_FAST_PROPERTIES, 10 bits; attributes have 4 bits)
        match self {
            Change::Without(i) => 1 << 28 | i as u32,
            Change::Attrs { i, attrs, .. } => 2 << 28 | (attrs as u32) << 16 | i as u32,
            Change::Proto(p) => 3 << 28 | (p >> 4) as u32 & 0x0FFF_FFFF,
            Change::Lock { less } => 4 << 28 | less as u32,
        }
    }

    /// True if a shape that the table has for the code of this change is the one of this change.
    #[inline(always)]
    fn fits(self, to: u64) -> bool {
        !matches!(self, Change::Proto(p) if proto(to) != p)
    }

    /// (the first property that the change touches, how many go away there).
    #[inline(always)]
    fn moves(self) -> (usize, usize) {
        match self {
            Change::Without(i) => (i, 1),
            Change::Attrs { i, .. } => (i, 0),
            Change::Proto(_) | Change::Lock { .. } => (0, 0),
        }
    }
}

/// The details of property `i` (`key`, `old` before) after `change`: its attributes and field bits,
/// not its field index. (Without a `key` only the field bits.)
#[inline(always)]
fn changed(change: Change, i: usize, key: u64, old: Details) -> Details {
    match change {
        Change::Attrs { i: at, attrs, bits } if at == i => {
            Details::new(attrs, 0).with_field_bits(bits)
        }
        Change::Lock { less } if key != 0 && !crate::symbol::is_private_key(key) => {
            Details(old.0 & !(less & ATTR_MASK))
        }
        _ => old,
    }
}

/// An object with the tree shape `s` leaves the families of the fields from `first` on: they are const
/// no more. Not a GC point.
#[inline]
pub(crate) fn leave(rt: &Runtime, s: u64, first: usize) {
    for i in first..count(s) {
        let d = details_at(s, i);
        if d.is_const() {
            crate::field_rep::generalize(rt, s, i, d.rep(), true);
        }
    }
}

/// Widens field `i` of the fast shape `to` to hold what the field bits `a` allow: the step of
/// `field_rep::join_fields` for one field. Not a GC point.
#[inline(always)]
fn hold(rt: &Runtime, a: i32, to: u64, i: usize) {
    use crate::field_rep::{generalize, join, join_bits};
    let b = field_bits_at(to, i);
    if a != b && join_bits(a, b) != b {
        let r = join((a & rep::MASK) >> rep::SHIFT, (b & rep::MASK) >> rep::SHIFT);
        generalize(rt, to, i, r, a & DETAILS_CONST == 0);
    }
}

/// The shape of the first `n` properties of the tree shape `s`. Not a GC point.
fn ancestor(s: u64, n: usize) -> u64 {
    let mut p = s;
    while count(p) > n {
        p = parent(p);
    }
    p
}

/// The root for objects like those of `s` (kind, in-object slots, elements kind) with the prototype
/// of `info` and the flags `fl`: [`flag::EXTENSIBLE`], or 0 for the locked tree. A root that is not
/// there is made only if `room` has a shape for each property of `s`: a new root has no transition.
/// It is not counted: the prototype has one for good. GC point.
fn root_with(rt: &Runtime, s: u64, info: u64, fl: i32, room: Room) -> Option<u64> {
    debug_assert!(fl & !flag::EXTENSIBLE == 0);
    let want = pack_counts_ek(0, capacity(s), object_kind(s), ek_bits_of(s));
    if let Some(r) = find_in_info(info, |r| flags(r) == fl && rd(cell(r), shf::COUNTS) == want) {
        return Some(r);
    }
    if (room as usize) < count(s) {
        return None;
    }
    let p = rd(cell(info), pif::PROTO);
    let r = new_shape(rt, p, UNDEFINED, UNDEFINED, want, fl);
    info_push(rt, info, r);
    Some(r)
}

/// [`refit()`] of a unique shape (prototype mode): a new unique shape of the same object, with its own
/// copy of the descriptors. An older shape of the object can still be read (a walk that runs), so
/// the array of `s` does not change. GC point.
fn refit_unique(rt: &Runtime, s: u64, change: Change, room: &mut Room) -> Option<u64> {
    let n = count(s);
    if n > MAX_COPY || *room == 0 {
        return None;
    }
    *room -= 1;
    let gone = match change {
        Change::Without(i) => i,
        _ => n,
    };
    debug_assert!(
        !matches!(change, Change::Proto(_)),
        "`with_proto` does this"
    );
    let left = n - usize::from(gone < n);
    // GC points: `s`, `d` and the keys live in Rust locals or are held by `s` (CSS).
    let d = if left == 0 {
        UNDEFINED
    } else {
        let d = new_descriptors(rt, (left + 1).next_power_of_two().max(MIN_DESCRIPTORS));
        let dc = cell(d);
        for (to, i) in (0..n).filter(|&i| i != gone).enumerate() {
            let (key, old) = entry_at(s, i);
            let c = changed(change, i, key, old);
            let c = Details::new(c.attrs(), to as u16).with_field_bits(c.field_bits());
            // E2: the cell is new and nothing ran since its allocation.
            object::init(dc, key_off(to), key);
            object::init(dc, key_off(to) + 8, c.bits());
        }
        object::init(dc, dsc::LENGTH, int32_bits(left as i32));
        if left > LINEAR_MAX {
            build_index(rt, d);
        }
        d
    };
    let fl = match change {
        Change::Lock { .. } => flags(s) & !flag::EXTENSIBLE,
        _ => flags(s),
    };
    let counts = pack_counts_ek(left, capacity(s), object_kind(s), ek_bits_of(s));
    Some(new_unique(rt, proto(s), d, counts, fl, unique_info(s)))
}

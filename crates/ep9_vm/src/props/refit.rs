//! The object side of refits (`shape/refit.rs`, OBJECTS-FAST): an object keeps its fast shape after
//! a delete that is not of its last property, after a change of attributes, after
//! `[[SetPrototypeOf]]` with own properties and after `[[PreventExtensions]]`, until it had
//! enough of them.
//!
//! ```text
//!  word0 flags of an object
//!    bits 10-14   the units it has used, at most MAX_UNITS
//!    bit 15       a delete changed its shape: from now on it pays for its adds too
//!  a step costs: a delete DELETE, a new prototype WHOLE, a change of attributes 1 on a function or
//!    a prototype, a lock nothing (an object has at most three), and 1 for each shape that it makes
//! ```
//!
//! A step whose cost the object has no units for is not done, nor one whose new shapes the credit of
//! the isolate does not pay (`shape_cache/refits.rs`; functions have a credit of their own, and a
//! prototype needs none), nor one that meets a limit of `shape::refit`: the caller goes to dictionary
//! mode, for good (H17). The new shapes of a step may use up more units than the object has left: then
//! it was its last step. So an object that is used as a map has a table after a few deletes, whatever
//! its keys are, and a program that changes many objects in the same way makes the shapes of that way
//! once.

use super::*;
use crate::shape::refit::{Change, MAX_STEPS, Room, is_crowded, refit};
use crate::shape_cache::refits::Purse;

/// The word0 flags of an object that hold its units.
const SHIFT: u32 = 10;
/// The units an object may use.
pub(crate) const MAX_UNITS: u32 = 31;
/// The word0 flag of an object that lost a property which was not its last one.
const LOST: u16 = 1 << 15;
/// The units of a delete.
const DELETE: u32 = 4;
/// The units of a new prototype.
const WHOLE: u32 = 2;

/// The units that the object `o` has used.
#[inline]
pub(crate) fn units(o: u64) -> u32 {
    // SAFETY: `o` is live (crate invariant).
    u32::from(unsafe { cell(o).header() }.flags() >> SHIFT) & MAX_UNITS
}

/// Takes `n` units more, or all that `o` has left.
fn spend(o: u64, n: u32) {
    let n = n.min(MAX_UNITS - units(o));
    // SAFETY: `o` is live (crate invariant).
    let h = unsafe { cell(o).header() };
    h.set_flags(h.flags() + ((n as u16) << SHIFT));
}

/// The object `o` with the fast shape `s` goes to dictionary mode: if refits kept it fast until now,
/// they were in vain. That costs the isolate the credit of a shape, so a program with many
/// short-lived maps soon makes tables at the first delete.
#[inline]
pub(super) fn gives_up(rt: &Runtime, o: u64, s: u64) {
    if units(o) != 0 && purse(o, s) == Some(Purse::Objects) {
        rt.shape_cache.refits().pay(Purse::Objects, 1);
    }
}

/// Whose credit pays for the new shapes of the object `o` with the fast shape `s`. `None` for a
/// prototype: its new shape takes the place of its old one, so only its units bound it.
#[inline]
fn purse(o: u64, s: u64) -> Option<Purse> {
    if shape::flags(s) & shape::flag::UNIQUE != 0 {
        None
    } else if kind::is_function(o) {
        Some(Purse::Functions)
    } else {
        Some(Purse::Objects)
    }
}

/// True if a delete changed the shape of `o`: an add that `o` could not pay for ([`may_add`]) says
/// nothing about the other objects of its shape.
#[inline]
pub(crate) fn lost(o: u64) -> bool {
    // SAFETY: `o` is live (crate invariant).
    unsafe { cell(o).header() }.flags() & LOST != 0
}

/// [`shape::refit::refit`] for the object `o` with the fast shape `s`, if `o` and the isolate can
/// pay. GC point: `o` lives in a Rust local of the caller.
fn plan(rt: &Runtime, o: u64, s: u64, change: Change) -> Option<u64> {
    let purse = purse(o, s);
    let cost = match change {
        Change::Without(_) => DELETE,
        Change::Attrs { .. } => u32::from(purse != Some(Purse::Objects)),
        Change::Proto(_) => WHOLE,
        Change::Lock { .. } => 0,
    };
    if units(o) + cost > MAX_UNITS {
        return None;
    }
    let refits = rt.shape_cache.refits();
    let start = purse.map_or(Room::MAX, |p| refits.room(p));
    let mut room = start;
    let to = refit(rt, s, change, &mut room)?;
    let made = start - room;
    if let Some(p) = purse {
        refits.pay(p, made);
    }
    spend(o, cost + made);
    Some(to)
}

/// True if the object `o` with the fast shape `s` may get the new property `key` in fast mode. An
/// object that lost a property ([`remove`]) and gets one pays for a shape that the add has to make:
/// else the keys that come and go in a map would each make one.
#[inline(always)]
pub(super) fn may_add(rt: &Runtime, o: u64, s: u64, key: u64, attrs: i32) -> bool {
    !lost(o) || may_add_again(rt, o, s, key, attrs)
}

#[cold]
#[inline(never)]
fn may_add_again(rt: &Runtime, o: u64, s: u64, key: u64, attrs: i32) -> bool {
    let Some(p) = purse(o, s) else {
        return true;
    };
    if shape::find_transition(s, key, attrs, Probe::Bits).is_some() {
        return true;
    }
    let refits = rt.shape_cache.refits();
    let used_up = p == Purse::Objects && units(o) == MAX_UNITS;
    if used_up || refits.room(p) == 0 || is_crowded(s) {
        return false;
    }
    refits.pay(p, 1);
    if p == Purse::Objects {
        spend(o, 1);
    }
    true
}

/// Gives field `f` of `o` (the fast shape `s`) the value `v` with other attributes `attrs`. False:
/// nothing changed, and the caller goes to dictionary mode. GC point.
pub(super) fn attributes(rt: &Runtime, o: u64, s: u64, f: usize, v: u64, attrs: i32) -> bool {
    let bits = crate::field_rep::initial(v);
    let Some(to) = plan(rt, o, s, Change::Attrs { i: f, attrs, bits }) else {
        return false;
    };
    // The other fields keep their places.
    let (c, off) = field_ref(o, to, f);
    wr(&rt.heap, c, off, v);
    shape::install(rt, o, to);
    shape::note_change(rt, o);
    true
}

/// Removes property `f` of `o` (the fast shape `s`); the caller notes the change. False: nothing
/// changed, and the caller goes to dictionary mode. GC point.
pub(super) fn remove(rt: &Runtime, o: u64, s: u64, f: usize) -> bool {
    // The `prototype` of a function in fast mode keeps its field index: the construct cache keeps
    // the index and no shape (`construct_ic.rs`). One that the first read makes comes after `length`
    // and `name`, out of line, where the table of the first shapes reads it. (A delete of the last
    // property is no refit: without `name`, that `prototype` gets field 1, in the object. Then the table
    // of the first shapes has no entry for the function.)
    if kind::is_function(o)
        && (exotic::lazy_prototype_key(rt, o).is_some()
            || shape::lookup(rt, s, rt.atom(Atom::Prototype)).is_some_and(|p| p.index > f))
    {
        return false;
    }
    let Some(to) = plan(rt, o, s, Change::Without(f)) else {
        return false;
    };
    // Not a GC point from here on: the two shapes have the same layout, and each later value moves
    // one field down.
    let n = shape::count(s);
    for i in f + 1..n {
        let v = field_get(o, s, i);
        let (c, off) = field_ref(o, s, i - 1);
        wr(&rt.heap, c, off, v);
    }
    field_clear(o, s, n - 1);
    shape::install(rt, o, to);
    // SAFETY: `o` is live (crate invariant).
    let h = unsafe { cell(o).header() };
    h.set_flags(h.flags() | LOST);
    true
}

/// The `[[Prototype]]` of `o` (a fast tree shape `s` with properties) becomes `p`. False: nothing
/// changed, and the caller goes to dictionary mode. GC point.
pub(crate) fn prototype(rt: &Runtime, o: u64, s: u64, p: u64) -> bool {
    // An object that is no prototype yet has no shapes under it, so with no credit for them `plan`
    // would refuse. This says so first: only speed, for a program that gives each object a prototype
    // of its own.
    if p != crate::frame::NULL
        && !shape::is_prototype_object(p)
        && purse(o, s).is_some_and(|w| (rt.shape_cache.refits().room(w) as usize) < shape::count(s))
    {
        return false;
    }
    let Some(to) = plan(rt, o, s, Change::Proto(p)) else {
        return false;
    };
    crate::fuse::note_initial_set_proto(rt, o);
    shape::install(rt, o, to);
    shape::note_change(rt, o);
    true
}

/// Makes `o` non-extensible and takes the attributes `less` from each of its properties, in fast
/// mode. False: nothing changed, and the caller goes to dictionary mode (an object of another kind,
/// with an elements cell or in dictionary mode; or it had enough). GC point.
pub(crate) fn lock(rt: &Runtime, o: u64, less: i32) -> bool {
    let k = kind::cell_kind(o);
    let s = shape::shape_of(o);
    if (k != kind::OBJECT.get() && k != kind::FUNCTION.get())
        || shape::is_dictionary(s)
        || object::has_elements_cell(o)
        || shape::count(s) > MAX_STEPS
    {
        return false;
    }
    let Some(to) = plan(rt, o, s, Change::Lock { less }) else {
        return false;
    };
    shape::install(rt, o, to);
    shape::note_change(rt, o);
    true
}

/// The change code tag for `Change::Lock` (`shape/refit.rs::Change::code`).
const LOCK_CODE_TAG: u32 = 4 << 28;

/// Fast path of [`set_integrity`] for an extensible, non-dictionary, non-unique plain `OBJECT`
/// with no elements cell whose locked shape is already settled in the refit cache.
/// Returns `Some(true)` if locked, `Some(false)` if a field holds `HOLE` (lazy property: caller
/// must fall back to spec steps), or `None` on cache miss / unsettled entry. Not a GC point.
#[inline(always)]
pub(crate) fn fast_lock_object(
    rt: &Runtime,
    o: u64,
    s: u64,
    n: usize,
    frozen: bool,
) -> Option<bool> {
    debug_assert_eq!(kind::cell_kind(o), kind::OBJECT.get());
    debug_assert!(!object::has_elements_cell(o));
    debug_assert_eq!(
        shape::flags(s) & (shape::flag::DICTIONARY | shape::flag::UNIQUE | shape::flag::EXTENSIBLE),
        shape::flag::EXTENSIBLE
    );
    use object::attr::{CONFIGURABLE, WRITABLE};
    let less = CONFIGURABLE | if frozen { WRITABLE } else { 0 };
    let refits = rt.shape_cache.refits();
    let known = refits.find(s, LOCK_CODE_TAG | less as u32)?;
    if !known.settled {
        return None;
    }
    let to = known.to?;
    let c = cell(o);
    let cap = usize::from(shape::capacity(s));
    let inside = cap.min(n);
    for i in 0..inside {
        if rd(c, object::obj::FIXED + 8 * i) == crate::frame::HOLE {
            return Some(false);
        }
    }
    if n > cap {
        let slots = cell(rd(c, object::obj::SLOTS));
        for j in 0..(n - cap) {
            if rd(slots, shape::slf::DATA + 8 * j) == crate::frame::HOLE {
                return Some(false);
            }
        }
    }
    debug_assert_eq!(shape::count(to), n);
    debug_assert!(!shape::is_extensible(to));
    debug_assert!(!shape::is_prototype_object(o));
    refits.pay(Purse::Objects, 0);
    shape::install(rt, o, to);
    Some(true)
}

/// SetIntegrityLevel(`o`, sealed or frozen) (§7.3.15) of an ordinary object in one step: not
/// extensible, and no property is configurable (nor a data property writable, if `frozen`). A private
/// name is no property key, so its entry stays as it is. False: nothing changed, and the caller takes
/// the steps of the spec (an object of another kind, one with elements, or one with a value that its
/// first read makes). No step runs JS. GC point: `o` lives in a Rust local.
pub(crate) fn set_integrity(rt: &Runtime, o: u64, frozen: bool) -> bool {
    let k = kind::cell_kind(o);
    if (k != kind::OBJECT.get() && k != kind::FUNCTION.get()) || object::has_elements_cell(o) {
        return false;
    }
    if k == kind::OBJECT.get() {
        let s = shape::shape_of(o);
        const PLAIN_EXT: i32 =
            shape::flag::DICTIONARY | shape::flag::UNIQUE | shape::flag::EXTENSIBLE;
        if shape::flags(s) & PLAIN_EXT == shape::flag::EXTENSIBLE
            && let Some(done) = fast_lock_object(rt, o, s, shape::count(s), frozen)
        {
            return done;
        }
    }
    set_integrity_slow(rt, o, frozen)
}

/// Slow path of [`set_integrity`] after [`fast_lock_object`] has already been checked or skipped.
/// Caller guarantees `o` is a `kind::OBJECT` or `kind::FUNCTION` with no elements cell.
pub(crate) fn set_integrity_slow(rt: &Runtime, o: u64, frozen: bool) -> bool {
    // `[[OwnPropertyKeys]]` lists a lazy `prototype`, and the level is for it too.
    if exotic::lazy_prototype_key(rt, o).is_some() {
        exotic::function_prototype(rt, o);
    }
    use object::attr::{CONFIGURABLE, WRITABLE};
    let less = CONFIGURABLE | if frozen { WRITABLE } else { 0 };
    let mut has_level = !shape::is_extensible(shape::shape_of(o));
    for i in 0..own_count(o) {
        let (key, v, attrs) = own_entry(o, i);
        if v == crate::frame::HOLE {
            return false;
        }
        has_level &= attrs & less == 0 || crate::symbol::is_private_key(key);
    }
    // A second `Object.freeze`: nothing changes, so the caches for the objects under `o` stay right.
    if has_level || lock(rt, o, less) {
        return true;
    }
    to_dictionary(rt, o);
    // GC point: `o` lives in a Rust local.
    let ds = shape::dictionary_shape_of(rt, shape::shape_of(o), false);
    if let Some(p) = table_of(o) {
        for i in 0..props_capacity(p) {
            let e = entry_in(p, i);
            // (an entry past the last one and a hole have the key undefined)
            let key = rd(p, e);
            if key != UNDEFINED && !crate::symbol::is_private_key(key) {
                init(p, e + 16, int32_bits(rd_i32(p, e + 16) & !less));
            }
        }
    }
    shape::install(rt, o, ds);
    shape::note_change(rt, o);
    true
}

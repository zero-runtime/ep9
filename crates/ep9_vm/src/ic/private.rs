//! The cache of private names (`o.#x`, `o.#x = v`, the add of `#x`, `#x in o`; E8
//! PRIVATE-NAME-IC; H16 "IC lists" and "recording policy", H19-Q7): cases in the megamorphic
//! stub cache (`stub_cache.rs`), with their own operation codes ([`PrivateOp`]).
//!
//! ```text
//!  a private site (GetKeyed, SetKeyed, DefineKeyedOwn, TestIn)   Runtime::stub_cache (lean)
//!    key k = the private symbol, from the class context           key  = op << 32 | ShapeId of o
//!    receiver o                                                   name = k
//!          |                                                      handler, by the operation:
//!          v                                                       Load    smi field (kinds 1, 2)
//!    load / store / define / has  ──── the entry for (op, ───>     Store   checked smi field (9-14)
//!          | hit: the result          shape of o, k)                       or ANY (1, 2)
//!          | miss                                                  Define  IC_HANDLER cell, kind ADD:
//!          v                                                               the shape after the add
//!    the own operation of interp/slow/private.rs
//!          | its normal result
//!          v
//!    fill_load / fill_store / fill_define  ──── one entry ───>
//! ```
//!
//! Rules:
//! - **The symbol is in the key.** A class that is evaluated again makes new private names, and
//!   all its evaluations share the sites (one FunctionInfo). Two names can be on one object (a
//!   base that returns its argument), so a case keyed by the receiver shape alone would give one
//!   class the field of the other. The slot of a private site holds no IC state: the keyed
//!   profile bits stay as they are (`profile::record_keyed_cold`).
//! - **A hit never throws and never allocates.** An entry exists only after the own operation
//!   gave its normal result for that shape and that name, so a wrong access (a missing name, a
//!   second add, a non-object, a non-extensible object) finds no entry, or an entry that does not
//!   apply, and takes the own operation, which throws as before.
//! - A private name never reads the prototype chain, so no case has a validity cell.
//! - **No entry** for a proxy (an add asks its `isExtensible` trap), a module namespace or a
//!   dictionary-mode object (every non-extensible object is one, OM-10). No `Define` entry for a
//!   prototype-mode object (each add makes a new unique shape) and for a FUNCTION (a lazy
//!   `prototype` is made before any other key, and the shape does not tell; [`super::store_pre`]).
//! - A `Define` hit needs no test that `o` lacks `k` and is extensible: its shape is the shape
//!   before an add that ran, and a fast shape is always extensible.
//! - A `Store` case is the case of a named store ([`super::checked_case`]): none while the field
//!   is const, and a value that does not fit the field's representation misses.
//! - Every GC empties the table (H16 safety rule), so an entry keeps neither the symbol, the
//!   shapes nor the ADD cell alive, and no entry outlives one of them.

use super::{field_location, hk, new_handler, read_field, smi, store_with};
use crate::frame::{UNDEFINED, int32_bits, int32_of};
use crate::kinds::{self as kind, is_cell_bits};
use crate::object::attr;
use crate::runtime::Runtime;
use crate::shape;
use crate::stub_cache::{self, PrivateOp};
use crate::symbol;

/// The four accesses to a private name (the rows of the counts). `Has` reads `Load` entries.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Access {
    Load = 0,
    Store = 1,
    Define = 2,
    Has = 3,
}

/// What an access did (the columns of the counts).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Event {
    /// An entry gave the result.
    Hit = 0,
    /// The own operation ran (its normal result or its throw).
    Miss = 1,
    /// The own operation filled an entry.
    Fill = 2,
}

/// Counts one event in tests and with feature `ic-stats`; no code in any other build.
#[inline(always)]
pub(crate) fn note(_access: Access, _event: Event) {
    #[cfg(any(test, feature = "ic-stats"))]
    counts::bump(_access, _event);
}

// ---- hits: the runtime calls of `interp/slow/private.rs` -----------------------------------------

/// The ShapeId of `o`, or 0 (which no entry has) if it is not an object.
fn receiver_id(o: u64) -> u32 {
    if is_cell_bits(o) {
        super::shape_id(o)
    } else {
        0
    }
}

/// `o.#x` from the cache: the value of `o`'s own entry `k`, a private name. `o` is any value.
/// Not a GC point.
pub(crate) fn load(rt: &Runtime, o: u64, k: u64) -> Option<u64> {
    debug_assert!(symbol::is_private_key(k));
    let h = stub_cache::find_private(rt, PrivateOp::Load, receiver_id(o), k)?;
    let v = read_field(o, int32_of(h));
    debug_assert!(v.is_some() && v == own(o, k), "a stale private load entry");
    note(Access::Load, Event::Hit);
    v
}

/// `#x in o` from the cache: true if an entry says that `o` has the own entry `k`; false if the
/// cache does not know. `o` is any value. Not a GC point.
pub(crate) fn has(rt: &Runtime, o: u64, k: u64) -> bool {
    debug_assert!(symbol::is_private_key(k));
    let hit = stub_cache::find_private(rt, PrivateOp::Load, receiver_id(o), k).is_some();
    if hit {
        debug_assert!(own(o, k).is_some(), "a stale private load entry");
        note(Access::Has, Event::Hit);
    }
    hit
}

/// `o.#x = v` from the cache: true once `v` is in `o`'s own entry `k`; false: nothing stored.
/// `o` is any value. Not a GC point.
pub(crate) fn store(rt: &Runtime, o: u64, k: u64, v: u64) -> bool {
    debug_assert!(symbol::is_private_key(k));
    let Some(h) = stub_cache::find_private(rt, PrivateOp::Store, receiver_id(o), k) else {
        return false;
    };
    debug_assert!(own(o, k).is_some(), "a stale private store entry");
    let done = store_with::<false>(rt, o, move || k, v, h);
    if done {
        debug_assert!(own(o, k) == Some(v));
        note(Access::Store, Event::Hit);
    }
    done
}

/// The add of the private name `k` to `o` from the cache: true once `o` has the entry with the
/// value `v`; false: nothing changed. `o` is any value. Not a GC point.
pub(crate) fn define(rt: &Runtime, o: u64, k: u64, v: u64) -> bool {
    debug_assert!(symbol::is_private_key(k));
    let Some(h) = stub_cache::find_private(rt, PrivateOp::Define, receiver_id(o), k) else {
        return false;
    };
    debug_assert!(own(o, k).is_none(), "a stale private define entry");
    let done = store_with::<false>(rt, o, move || k, v, h);
    if done {
        debug_assert!(own(o, k) == Some(v));
        note(Access::Define, Event::Hit);
    }
    done
}

/// The own entry `k` of `o`, for the checks of a hit (debug builds run them).
fn own(o: u64, k: u64) -> Option<u64> {
    crate::props::own_get(o, k).map(|(v, _)| v)
}

// ---- fills: after the own operation gave its normal result -----------------------------------

/// The shape of the object `o`, if a case may have it as its key (module docs, "No entry").
fn case_shape(o: u64) -> Option<u64> {
    debug_assert!(kind::is_object(o));
    let s = shape::shape_of(o);
    let k = shape::object_kind(s);
    let cached = !shape::is_dictionary(s)
        && k != kind::MODULE_NAMESPACE.get()
        && !crate::proxy::is_proxy_kind(k);
    cached.then_some(s)
}

/// Puts the case of a load of `k` from objects with the shape of `o` in the cache, after a load
/// (`Access::Load`) or a test (`Access::Has`) found `k`. Not a GC point.
pub(crate) fn fill_load(rt: &Runtime, o: u64, k: u64, access: Access) {
    let Some(s) = case_shape(o) else { return };
    let Some(f) = shape::lookup(rt, s, k) else {
        return;
    };
    debug_assert!(!f.details.is_accessor(), "a private entry is a data field");
    let h = field_location(s, usize::from(f.details.field()));
    stub_cache::insert_private(rt, PrivateOp::Load, s as u32, k, h);
    note(access, Event::Fill);
}

/// Puts the case of a store of `k` to objects with the shape of `o` in the cache, after the
/// store ran: the rule of [`super::checked_case`]. Not a GC point.
pub(crate) fn fill_store(rt: &Runtime, o: u64, k: u64) {
    let Some(s) = case_shape(o) else { return };
    let Some(f) = shape::lookup(rt, s, k) else {
        return;
    };
    let d = f.details;
    debug_assert!(!d.is_accessor(), "a private entry is a data field");
    if d.is_const() {
        return;
    }
    let plain = int32_of(field_location(s, usize::from(d.field())));
    let Some(h) = smi::checked(plain, d.rep()) else {
        return;
    };
    stub_cache::insert_private(rt, PrivateOp::Store, s as u32, k, int32_bits(h));
    note(Access::Store, Event::Fill);
}

/// Puts the case of an add of `k` in the cache, after the add ran: `from` is the shape of `o`
/// before it. The rule of [`super::store_case_after`], for the attributes of a private entry
/// (WRITABLE only). GC point (the ADD cell, before the insert).
pub(crate) fn fill_define(rt: &Runtime, o: u64, k: u64, from: u64) {
    let Some(to) = case_shape(o) else { return };
    if kind::is_function(o)
        || shape::is_dictionary(from)
        || (shape::flags(from) | shape::flags(to)) & shape::flag::UNIQUE != 0
        || shape::parent(to) != from
    {
        return;
    }
    let n = shape::count(from);
    if shape::count(to) != n + 1 || shape::key_at(to, n) != k {
        return;
    }
    let d = shape::details_at(to, n);
    if d.attrs() != attr::WRITABLE || usize::from(d.field()) != n {
        return;
    }
    // GC point: `k`, `from` and `to` live in Rust locals (conservative scan). The collection
    // empties the table; the insert comes after it, with no allocation between.
    let h = new_handler(rt, hk::ADD, UNDEFINED, to, int32_of(field_location(to, n)));
    stub_cache::insert_private(rt, PrivateOp::Define, from as u32, k, h);
    note(Access::Define, Event::Fill);
}

/// The counts of the accesses on this thread, per [`Access`] and [`Event`]. With feature
/// `ic-stats` each access that ran prints one line at the end of the thread:
/// `ep9 ic-stats: private load hit=.. miss=.. fill=..`.
#[cfg(any(test, feature = "ic-stats"))]
pub(crate) mod counts {
    use core::cell::Cell;

    use super::{Access, Event};

    pub(crate) struct Counts([[Cell<u64>; 3]; 4]);

    #[cfg(feature = "ic-stats")]
    impl Drop for Counts {
        fn drop(&mut self) {
            for (name, row) in ["load", "store", "define", "has"].iter().zip(&self.0) {
                let [hit, miss, fill] = [row[0].get(), row[1].get(), row[2].get()];
                if hit + miss > 0 {
                    eprintln!("ep9 ic-stats: private {name} hit={hit} miss={miss} fill={fill}");
                }
            }
        }
    }

    thread_local! {
        static C: Counts = const { Counts([const { [const { Cell::new(0) }; 3] }; 4]) };
    }

    #[inline(never)]
    pub(super) fn bump(access: Access, event: Event) {
        C.with(|c| {
            let x = &c.0[access as usize][event as usize];
            x.set(x.get() + 1);
        });
    }

    /// The counts of `access` so far: (hits, misses, fills).
    #[cfg(test)]
    pub(crate) fn of(access: Access) -> (u64, u64, u64) {
        C.with(|c| {
            let [h, m, f] = &c.0[access as usize];
            (h.get(), m.get(), f.get())
        })
    }
}

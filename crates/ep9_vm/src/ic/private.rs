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
//!    1. the cold body of the opcode: probe_load, probe_store,      Store   checked smi field (9-14)
//!       probe_define, probe_has: the primary entry only                     or ANY (1, 2)
//!          | miss: the runtime call                               Define  IC_HANDLER cell, kind ADD:
//!          v                                                               the shape after the add
//!    2. load, store, define, has: the primary entry, then the
//!       victim entry
//!          | miss
//!          v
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
//! - **Two places ask the cache.** The cold bodies of `GetKeyedProperty`, `SetKeyedProperty`,
//!   `DefineKeyedOwnProperty` and `TestIn` (`keyed_ic.rs`) after `profile::record_keyed_cold`, so a
//!   hit there makes no runtime call and the site records what it did before. And the runtime
//!   calls, for the callers that do not run those bodies. The fast bodies do not ask: a case there
//!   costs the Array path (`keyed_ic.rs`, "The view cases").
//! - **A hit never throws.** An entry exists only after the own operation gave its normal result
//!   for that shape and that name, so a wrong access (a missing name, a second add, a non-object, a
//!   non-extensible object) finds no entry, or an entry that does not apply, and takes the own
//!   operation, which throws as before.
//! - **A hit does not allocate** (H16:103). An add whose new field has no room in the SLOTS cell
//!   misses at both places (K13, H16:69). Then the runtime call ([`define`]) grows the cell and
//!   stores through the same entry, as the miss path of a named add does ([`super::grow_add`]).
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

use super::{field_location, hk, is_i32, new_handler, read_field, smi, store_with};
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

/// The flags of the add of a private name (`DefineKeyedOwnProperty`): the private bit, and no
/// SetFunctionName.
pub(crate) const ADD_FLAGS: u8 = 0x02;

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
    load_hit(
        o,
        k,
        stub_cache::find_private(rt, PrivateOp::Load, receiver_id(o), k)?,
    )
}

/// `#x in o` from the cache: true if an entry says that `o` has the own entry `k`; false if the
/// cache does not know. `o` is any value. Not a GC point.
pub(crate) fn has(rt: &Runtime, o: u64, k: u64) -> bool {
    debug_assert!(symbol::is_private_key(k));
    let hit = stub_cache::find_private(rt, PrivateOp::Load, receiver_id(o), k).is_some();
    if hit {
        has_hit(o, k);
    }
    hit
}

/// `o.#x = v` from the cache: true once `v` is in `o`'s own entry `k`; false: nothing stored.
/// `o` is any value. Not a GC point.
pub(crate) fn store(rt: &Runtime, o: u64, k: u64, v: u64) -> bool {
    debug_assert!(symbol::is_private_key(k));
    match stub_cache::find_private(rt, PrivateOp::Store, receiver_id(o), k) {
        Some(h) => store_hit(rt, o, k, v, h),
        None => false,
    }
}

/// The add of the private name `k` to `o` from the cache: true once `o` has the entry with the
/// value `v`; false: `o` does not have it (at most its SLOTS cell grew). `o` is any value. GC
/// point: the growth of the SLOTS cell, if only its room is missing.
pub(crate) fn define(rt: &Runtime, o: u64, k: u64, v: u64) -> bool {
    debug_assert!(symbol::is_private_key(k));
    match stub_cache::find_private(rt, PrivateOp::Define, receiver_id(o), k) {
        Some(h) => define_hit(rt, o, k, v, h) || define_grown(rt, o, k, v, h),
        None => false,
    }
}

/// [`define_hit`] after it missed: if the define case `h` applies except that the SLOTS cell of `o`
/// has no room, grows the cell as the own add does and stores through `h`. Without it each such add
/// (field 9, 13, ... of a class, the first private field of an Array) misses for ever, and each one
/// fills a new ADD cell. GC point (the growth): all five live in Rust locals (conservative scan).
fn define_grown(rt: &Runtime, o: u64, k: u64, v: u64, h: u64) -> bool {
    let done = super::grow_add::<false>(rt, o, k, v, h);
    if done {
        debug_assert!(own(o, k) == Some(v));
        note(Access::Define, Event::Hit);
    }
    done
}

// ---- hits: the cold bodies of the 4 keyed opcodes (`keyed_ic.rs`) ------------------------------
// Always inline, values in and out: a reference to the state would keep the cold handler from its
// tail jump. The primary entry only; a miss makes the runtime call, which asks for both entries.

/// The ShapeId to ask with, if `k` is a private name and `o` a cell. Any values.
#[inline(always)]
fn gate(o: u64, k: u64) -> Option<u32> {
    (symbol::is_private_key(k) && is_cell_bits(o)).then(|| super::shape_id(o))
}

/// [`load`] in the `GetKeyedProperty` cold body; `k` is any key. Not a GC point.
#[inline(always)]
pub(crate) fn probe_load(rt: &Runtime, o: u64, k: u64) -> Option<u64> {
    let id = gate(o, k)?;
    let h = stub_cache::probe_private(rt, PrivateOp::Load, id, k)?;
    note_probe();
    load_hit(o, k, h)
}

/// [`has`] in the `TestIn` cold body; `k` is any key. Not a GC point.
#[inline(always)]
pub(crate) fn probe_has(rt: &Runtime, o: u64, k: u64) -> bool {
    let Some(id) = gate(o, k) else { return false };
    if stub_cache::probe_private(rt, PrivateOp::Load, id, k).is_none() {
        return false;
    }
    note_probe();
    has_hit(o, k);
    true
}

/// [`store`] in the `SetKeyedProperty` cold body; `k` is any key. Not a GC point.
#[inline(always)]
pub(crate) fn probe_store(rt: &Runtime, o: u64, k: u64, v: u64) -> bool {
    let Some(id) = gate(o, k) else { return false };
    let Some(h) = stub_cache::probe_private(rt, PrivateOp::Store, id, k) else {
        return false;
    };
    // A store case is an int32 (`fill_store`): the test drops the add half of `store_with`.
    if !is_i32(h) || !store_hit(rt, o, k, v, h) {
        return false;
    }
    note_probe();
    true
}

/// [`define`] in the `DefineKeyedOwnProperty` cold body (flags [`ADD_FLAGS`]); `k` is any key. Not
/// a GC point.
#[inline(always)]
pub(crate) fn probe_define(rt: &Runtime, o: u64, k: u64, v: u64) -> bool {
    let Some(id) = gate(o, k) else { return false };
    let Some(h) = stub_cache::probe_private(rt, PrivateOp::Define, id, k) else {
        return false;
    };
    // A define case is a cell (`fill_define`): the test drops the field half of `store_with`.
    if is_i32(h) || !define_hit(rt, o, k, v, h) {
        return false;
    }
    note_probe();
    true
}

// ---- what a hit does, at both places -----------------------------------------------------------

/// The value that the load case `h` gives for `o`.
#[inline(always)]
fn load_hit(o: u64, k: u64, h: u64) -> Option<u64> {
    let v = read_field(o, int32_of(h));
    debug_assert!(v.is_some() && v == own(o, k), "a stale private load entry");
    note(Access::Load, Event::Hit);
    v
}

/// A load case says that `o` has `k`.
#[inline(always)]
fn has_hit(o: u64, k: u64) {
    debug_assert!(own(o, k).is_some(), "a stale private load entry");
    note(Access::Has, Event::Hit);
}

/// Stores `v` through the store case `h`; false if `v` does not fit the field.
#[inline(always)]
fn store_hit(rt: &Runtime, o: u64, k: u64, v: u64, h: u64) -> bool {
    debug_assert!(own(o, k).is_some(), "a stale private store entry");
    let done = store_with::<false>(rt, o, move || k, v, h);
    if done {
        debug_assert!(own(o, k) == Some(v));
        note(Access::Store, Event::Hit);
    }
    done
}

/// Adds `k` with the value `v` through the define case `h`; false if `v` does not fit the new
/// field or the SLOTS cell has no room.
#[inline(always)]
fn define_hit(rt: &Runtime, o: u64, k: u64, v: u64, h: u64) -> bool {
    debug_assert!(own(o, k).is_none(), "a stale private define entry");
    let done = store_with::<false>(rt, o, move || k, v, h);
    if done {
        debug_assert!(own(o, k) == Some(v));
        note(Access::Define, Event::Hit);
    }
    done
}

/// Counts a hit of a cold body in tests (`counts::probes`).
#[inline(always)]
fn note_probe() {
    #[cfg(test)]
    counts::PROBES.with(|c| c.set(c.get() + 1));
}

/// The own entry `k` of `o`, for the checks of a hit (debug builds run them). Out of line: no
/// copy in a handler.
#[cold]
#[inline(never)]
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

    #[cfg(test)]
    thread_local! {
        /// The hits of the 4 cold bodies (`probe_*`); every other hit is one of a runtime call.
        pub(crate) static PROBES: Cell<u64> = const { Cell::new(0) };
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

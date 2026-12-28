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
//!   calls, for the callers that do not run those bodies. Of the fast bodies only that of
//!   `GetKeyedProperty` asks, and only when there is nothing new to record ([`fast_load`]).
//! - **A hit never throws.** An entry exists only after the own operation gave its normal result
//!   for that shape and that name, so a wrong access (a missing name, a second add, a non-object, a
//!   non-extensible object) finds no entry, or an entry that does not apply, and takes the own
//!   operation, which throws as before.
//! - **A hit does not allocate** (H16:103). An add whose new field has no room in the SLOTS cell
//!   misses at both places (K13, H16:69). Then the runtime call ([`define`]) grows the cell and
//!   stores through the same entry, as the miss path of a named add does ([`super::grow_add`]).
//! - A private name never reads the prototype chain, so no case has a validity cell. A public symbol
//!   key has only a `Load` case, of an own data property ([`learn_symbol`]). An atom key has cases of
//!   its own operation, `Name` ([`learn_name`], [`learn_chain_name`]).
//! - **No entry** for a proxy (an add asks its `isExtensible` trap), a module namespace or a
//!   dictionary-mode object. No `Define` entry for a non-extensible object (its add throws), a
//!   prototype-mode object (each add makes a new unique shape) and for a FUNCTION (a lazy
//!   `prototype` is made before any other key, and the shape does not tell; [`super::store_pre`]).
//! - A `Define` hit needs no test that `o` lacks `k` and is extensible: its shape is the shape
//!   before an add that ran, and a shape says both.
//! - A `Store` case is the case of a named store ([`super::checked_case`]): none while the field
//!   is const, and a value that does not fit the field's representation misses.
//! - Every GC empties the table (H16 safety rule), so an entry keeps neither the symbol, the
//!   shapes nor the ADD cell alive, and no entry outlives one of them.

use super::{field_location, hk, is_i32, known_cell, new_handler, smi, store_with};
use crate::error::FrameRef;
use crate::frame::{HOLE, UNDEFINED, int32_bits, int32_of};
use crate::interp::Cx;
use crate::kinds::{self as kind, is_cell_bits};
use crate::object::{attr, obj, rd};
use crate::runtime::Runtime;
use crate::shape;
use crate::stub_cache::{self, PrivateOp};
use crate::symbol;
use crate::unit::FunctionInfo;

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

/// The length of a one-byte `GetKeyedProperty` and the place of its slot operand in it.
const GET_KEYED_LEN: usize = 3;
const GET_KEYED_SLOT_AT: usize = 2;
const _: () = {
    let info = ep9_bytecode::Opcode::GetKeyedProperty.info();
    assert!(info.size(ep9_bytecode::OperandScale::Single) == GET_KEYED_LEN);
};

/// The load of a private name or of an own public symbol ([`learn_symbol`]) in the `GetKeyedProperty`
/// fast body (KEYS); `o` and `k` are any values. The primary entry only, and only for the one-byte
/// form. `None`: the cold body. No allocation, no call: not a GC point.
///
/// In a function that records now (`profile::records_at`) a hit needs a site that has the bits of
/// this access already (`profile::record_keyed_cold`: a symbol key, an Array or another object), because
/// the fast body records nothing. So the record of a site is the same as with no fast path.
///
/// The x86-64 handler saves no register on entry (5 are free there) because few values are live at
/// once: one test for both cells, no other use of the cell mask (`known_cell`), the operand, the
/// frame and the runtime pointer read late, and the entry address in one register.
///
/// # Safety
/// `pc` is a `GetKeyedProperty` of verified code that runs in the live top frame `fp`, and `next`
/// is the start of the instruction after it.
#[inline(always)]
pub(crate) unsafe fn fast_load(
    cx: &Cx,
    fp: *mut u64,
    pc: *const u8,
    next: *const u8,
    o: u64,
    k: u64,
) -> Option<u64> {
    if next != pc.wrapping_add(GET_KEYED_LEN) || !is_cell_bits(o | k) {
        return None;
    }
    if !is_kind(k, kind::SYMBOL.get()) {
        return None;
    }
    core::hint::cold_path();
    // SAFETY: the block has no instructions. It may write memory, so the reads below stay below
    // it: with the slot operand read on entry, the Array path has one value more live.
    unsafe { core::arch::asm!("", options(nostack, preserves_flags)) };
    // The mode first: a run with no reader of records does not read the frame here.
    if crate::exec::records(cx.rt()) && crate::profile::records_at(fp) {
        // SAFETY: the slot operand of the one-byte form (caller contract).
        let slot = unsafe { *pc.add(GET_KEYED_SLOT_AT) };
        if !recorded(FrameRef(fp).info(), u32::from(slot), o) {
            return None;
        }
    }
    // SAFETY: as in [`is_kind`].
    let id = unsafe { known_cell(o).header() }.shape_id().get();
    let i = stub_cache::index_lean(id, k);
    // SAFETY: the block has no instructions. It may read and write memory, so the runtime pointer
    // is read after the index is known.
    unsafe { core::arch::asm!("/* {0} */", in(reg) i, options(nostack, preserves_flags)) };
    let h = stub_cache::probe_private_at(cx.rt(), i, PrivateOp::Load, id, k)?;
    #[cfg(test)]
    counts::FAST.with(|c| c.set(c.get() + 1));
    load_hit(o, k, h)
}

/// True if the cell `b` has the kind `k`: [`kind::cell_kind`] with no test of the word.
#[inline(always)]
fn is_kind(b: u64, k: u8) -> bool {
    // SAFETY: a cell Value held by the VM is live (crate invariant, object.rs).
    unsafe { known_cell(b).header() }.kind() == k
}

/// True if the LoadKeyed slot `slot` of the vector of `fi` has the profile bits of a symbol key on
/// the cell `o`. Not a GC point.
#[inline(always)]
pub(crate) fn recorded(fi: &FunctionInfo, slot: u32, o: u64) -> bool {
    use crate::profile::keyed;
    let Some((_, bits)) = super::word_entry(fi, slot) else {
        return false;
    };
    let receiver = if is_kind(o, kind::ARRAY.get()) {
        keyed::ARRAY
    } else {
        keyed::OBJECT
    };
    let want = keyed::SYMBOL | receiver;
    bits as u32 & want == want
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

/// The value of the field of `o` that the load case `h` names. `None` for the hole: a lazy property
/// of a namespace object has it until its first read (a public symbol only, [`learn_symbol`]).
#[inline(always)]
fn load_hit(o: u64, k: u64, h: u64) -> Option<u64> {
    let v = load_field(o, k, h)?;
    note(Access::Load, Event::Hit);
    Some(v)
}

/// [`load_hit`] with no count.
#[inline(always)]
fn load_field(o: u64, k: u64, h: u64) -> Option<u64> {
    let loc = int32_of(h);
    // A load entry names a field of `o` ([`fill_load`]), and an object with a field out of line has
    // a SLOTS cell, so no word needs a test.
    let at = if loc & smi::KIND_MASK == smi::FIELD_IN_OBJECT {
        known_cell(o)
    } else {
        debug_assert_eq!(loc & smi::KIND_MASK, smi::FIELD_OUT_OF_LINE);
        known_cell(rd(known_cell(o), obj::SLOTS))
    };
    let v = rd(at, (loc >> smi::SHIFT) as usize);
    debug_assert_eq!(Some(v), own(o, k), "a stale private load entry");
    (v != HOLE).then_some(v)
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
        /// The probes of the `GetKeyedProperty` fast body that found an entry (`fast_load`).
        pub(crate) static FAST: Cell<u64> = const { Cell::new(0) };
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

/// The load of `this.#x` in a getter that the caller does not run (`accessor::direct_read`): the
/// value of the object `o`'s own entry `k`, a private name or the hole, if the primary entry has
/// the case. The key of the entry holds the operation and `k`, so `k` needs no test. No allocation,
/// no call: not a GC point.
#[inline(always)]
pub(crate) fn load_this(rt: &Runtime, o: u64, k: u64) -> Option<u64> {
    let h = stub_cache::probe_private(rt, PrivateOp::Load, super::shape_id(o), k)?;
    load_hit(o, k, h)
}

/// `o[k]` for the object `o` and the public symbol `k`, if the primary entry has the case: for the
/// callers of `slow::prop`, which have no fast body (T1). Not a GC point.
#[inline(always)]
pub(crate) fn symbol_hit(rt: &Runtime, o: u64, k: u64) -> Option<u64> {
    debug_assert!(kind::is_object(o) && kind::is_symbol(k) && !symbol::is_private_key(k));
    let h = stub_cache::probe_private(rt, PrivateOp::Load, super::shape_id(o), k)?;
    load_hit(o, k, h)
}

/// The walk found the public symbol `k` as an own data property of the object `o`: puts the case in
/// the cache, if it is not there. A dictionary has none ([`case_shape`]), so it stops here. A load
/// that finds no own data property never gets here, so it pays nothing for the case. Not a GC
/// point.
///
/// The case is a `Load` entry as that of a private name: its key is the symbol, and a shape says for
/// good where a data property is (a delete or another kind of property gives the object another
/// shape). A symbol key is no index and no `length`, so no exotic object of those kinds answers it
/// before its storage; a hooked kind does not get here (`slow::property::get_symbol`).
#[inline(always)]
pub(crate) fn learn_symbol(rt: &Runtime, o: u64, k: u64) {
    debug_assert!(kind::is_object(o) && kind::is_symbol(k) && !symbol::is_private_key(k));
    let s = shape::shape_of(o);
    if !shape::is_dictionary(s)
        && stub_cache::probe_private(rt, PrivateOp::Load, s as u32, k).is_none()
    {
        fill_symbol(rt, o, k);
    }
}

/// The fill of [`learn_symbol`]: once for a shape and a symbol after each GC.
#[cold]
#[inline(never)]
fn fill_symbol(rt: &Runtime, o: u64, k: u64) {
    note(Access::Load, Event::Miss);
    fill_load(rt, o, k, Access::Load);
}

/// The handler of `o[k]` for the object `o` and the atom `k`, if the primary entry has the case
/// ([`learn_name`], [`learn_chain_name`]); else undefined. The entry holds `k`, so an index never has
/// one. Not a GC point.
#[inline(always)]
pub(crate) fn name_case(rt: &Runtime, o: u64, k: u64) -> u64 {
    debug_assert!(kind::is_object(o) && crate::string::is_atom(k));
    stub_cache::probe_private(rt, PrivateOp::Name, super::shape_id(o), k).unwrap_or(UNDEFINED)
}

/// The own data property that the handler `h` of [`name_case`] names. Not a GC point.
#[inline(always)]
pub(crate) fn own_name_hit(o: u64, k: u64, h: u64) -> Option<u64> {
    if is_i32(h) { load_hit(o, k, h) } else { None }
}

/// The same for a handler cell: a data property of a prototype, or undefined for a name that no object
/// of the chain has. `None` if the chain changed. Not a GC point.
#[inline(always)]
pub(crate) fn chain_name_hit(rt: &Runtime, o: u64, k: u64, h: u64) -> Option<u64> {
    if !is_cell_bits(h) {
        return None;
    }
    let v = super::load_lean(rt, o, super::shape_id(o), move || k, h, &mut {
        super::NO_CASE
    })?;
    debug_assert!(v != HOLE, "a case for a lazy property that is not made yet");
    note(Access::Load, Event::Hit);
    Some(v)
}

/// The own property with the atom `k` of the object `o`, which has a fast shape and a kind with no hooks,
/// by 1 lookup: the outer `None` if its storage has none, else (value or ACCESSOR_PAIR, attributes), or
/// `None` for the hole of a lazy property. A data property gets its case in the cache, if its turn is now
/// (`stub_cache::takes_own_name`). As [`learn_symbol`]: a shape says for good where a data property is.
/// An exotic own property (an element, `length` of an Array, a character of a String wrapper) is in no
/// storage, and an object whose storage has the name cannot answer it from another place
/// (`property::stored_get`). Not a GC point.
#[inline(always)]
pub(crate) fn learn_name(rt: &Runtime, o: u64, k: u64) -> Option<Option<(u64, i32)>> {
    debug_assert!(kind::is_object(o) && crate::string::is_atom(k));
    let s = shape::shape_of(o);
    let f = crate::shape_cache::lookup(rt, s, k, crate::key::Probe::Bits)?;
    let h = field_location(s, usize::from(f.details.field()));
    let v = load_field(o, k, h);
    if v.is_some() && !f.details.is_accessor() {
        note(Access::Load, Event::Miss);
        if stub_cache::takes_own_name(rt, s as u32, k) {
            stub_cache::insert_private(rt, PrivateOp::Name, s as u32, k, h);
            note(Access::Load, Event::Fill);
        }
    }
    Some(v.map(|v| (v, f.details.attrs())))
}

/// Puts the case of `o[k]` in the cache after a load that found the atom `k` as a data property of a
/// prototype of the object `o`, or found that no object of the chain has it. The case and its guard are
/// those of a named load with this name (`ic::load_case`, `ic::chain_cell`): `o[k]` and `o.k` are one
/// operation for a name that is no index. No case for a dictionary, a name that an exotic own property
/// may have, an accessor, or a holder in dictionary mode. GC point (the cells, before the insert): the
/// caller has published its frame.
pub(crate) fn learn_chain_name(rt: &Runtime, o: u64, k: u64) {
    use super::{Chain, Handler};
    let Some(case) = super::load_case(rt, o, k) else {
        return;
    };
    let (kind, holder, location, seen) = match case.handler {
        Handler::ProtoLoad {
            holder,
            location,
            cell,
            ..
        } => (hk::PROTO_LOAD, holder, location, cell),
        Handler::Missing { cell, .. } => (hk::MISSING, UNDEFINED, 0, cell),
        _ => return,
    };
    let same = |c: Chain| match c {
        Chain::Data(h, l, _) => h == holder && int32_of(l) == location,
        Chain::Missing => kind == hk::MISSING,
        _ => false,
    };
    // GC points: the shape, `k` and the holder live in Rust locals (conservative scan). A collection
    // empties the table; the insert comes after it, with no allocation between.
    let Some(cell) = super::chain_cell(rt, case.key, seen, k, same) else {
        return;
    };
    let h = new_handler(rt, kind, cell, holder, location);
    note(Access::Load, Event::Miss);
    stub_cache::insert_private(rt, PrivateOp::Name, case.key as u32, k, h);
    note(Access::Load, Event::Fill);
}

//! Keyed access (owner M4-P3 KEYED; OI-04): the fast bodies of the keyed opcodes and the key
//! half of their feedback slots (LoadKeyed, StoreKeyed, DefineKeyedOwn, HasKeyed,
//! StoreInArrayLiteral: 2, 4, 6, 10, 17; IC_LAYOUT 2, the `profile.rs` table).
//!
//! ```text
//! interp/ops.rs (M4-P0 hooks; each after profile::record_keyed, which records nothing)
//!   GetKeyedProperty          array-only inline path (implicit), then -> fast_get   (cold)
//!   SetKeyedProperty          -> fast_set: the usual hits; cold_front: every hit (set_whole)
//!   DefineKeyedOwnProperty    -> fast_define_own                                    (cold)
//!   StaInArrayLiteral         -> fast_sta_in_array_literal (always cold), then literal_element
//!   TestIn                    -> fast_has                                           (cold)
//! cold body: profile::record_keyed_cold (the value half), then (GetKeyedProperty) the views, then
//!   a private name's case (E8), then `get_keyed`, ... (an int32 index makes no string key, M4-P3)
//! ```
//!
//! **The keyed IC state is the key half** (weak), and only this module writes it:
//!
//! | Key half | State | A fast case hits |
//! |---|---|---|
//! | undefined | new (or the shape died at a GC) | no: it records the receiver's shape and goes cold |
//! | a shape | monomorphic: the fast case ran cold once with a receiver of this shape | for a receiver of this shape |
//! | the hole | megamorphic: the fast case ran cold with 2 or more shapes | for any receiver |
//!
//! The **fast case** of `SetKeyedProperty`: the receiver is an Array, the key an int32
//! `i >= 0`, and element `i` is present (below `length`, inside the elements capacity, not a
//! hole), and the value fits the array's elements kind as it is (H18, M5-P1 ELEM1: an int32
//! fits every kind; a non-int32 Value does not fit an INT32 kind; a DOUBLE kind takes only
//! numbers, written as raw f64 with a canonical NaN). Its store replaces the value of an own
//! writable data property (an element is always {w, e, c}), so it needs no `[[Extensible]]`
//! test, no prototype walk and no `proto_index` fuse, and it changes no shape, no kind and
//! no length: a store that needs a kind transition goes cold (transitions happen on the
//! cold store path only). Every other keyed case leaves the key half alone (MC-w14-6), so
//! the key half names only receivers of the fast case.
//!
//! **The cold-miss rule (profile.rs "Keyed sites", MC-w14-6).** A hit records nothing, so a
//! hit is allowed only where the cold path already recorded everything the hit would have
//! recorded: a state change happens only on the fast case and returns `Flow::Cold`, so the
//! cold body records that execution ([`profile::keyed`](crate::profile) `INDEX | ARRAY`; a
//! present element adds no element bit). A hit needs a state that a cold fast-case execution
//! made, so its bits `INDEX | ARRAY` are in the value half (under `type feedback: full`). A
//! function without a vector hits in `cold_front` (no record hook records there); its first
//! fast-case execution with a vector is cold. A hole or out-of-bounds case is never a hit:
//! its bits (`HOLE`, `OUT_OF_BOUNDS`) differ per execution, and the key half has no room to
//! remember them (V9-D39). The store grow case (`grow_in_place`) records them as the cold body
//! does (`Flow::Record`). A LoadKeyed site keeps the implicit INDEX of the ops.rs array path
//! (`facts_export.rs`); this module does not change what an INDEX bit means there
//! (MODES-D17).
//!
//! **IC data only (MC-w14-8, MODES-D11).** The hit reads the key half and the receiver, never
//! the value half that the `profile.rs` record hooks write, so a T0 table that runs no record
//! hook (`type feedback: ics_only`) keeps every hit.
//!
//! **Two tails (M5-P1-ORCH-3, MC-w19-10; M5-P2 ELEM2).** The StoreKeyed hit has two tails
//! with no flag between them: the monomorphic one (store, `Flow::Next`) and the megamorphic
//! one (store, then the sampled kinds-set bit, `profile::keyed_hit_kind`). The monomorphic path
//! pays no budget test. The kinds-set record is the only `profile.rs` hook on either keyed hit path
//! (here, and after the array path of `GetKeyedProperty`, where the bit goes out through
//! `record_next` if new (`profile::adds_bit`), else `skip_next`); `ics_only` strips it (PROFILE6).
//!
//! **Fuses (MC-w14-18).** The fast case assumes no fuse: it writes a present own element.
//! The generic paths of `property.rs` keep using the `proto_index` flag
//! (`shape::proto_index_keys`, V8's "no elements" protector) for a new element and a hole
//! read.
//!
//! Rules (H16:103, plan rule 8): a hit never allocates and never calls (the element store's
//! barrier and the state change are out of line and cold); the key half holds a shape weakly
//! (a dead shape reads undefined after the GC, and the next cold fast case records the new
//! one), and its store takes the barrier.

use crate::elements;
use crate::feedback::{self, fv};
use crate::frame::{HOLE, UNDEFINED, int32_bits, int32_of};
use crate::interp::dsl::FSlot;
use crate::interp::{Cx, Done, Flow, St};
use crate::kinds;
use crate::object::{self, delems, elems, obj, rd, rd_i32};
use crate::profile::{self, keyed};
use crate::runtime::{Runtime, val};
use crate::shape;
use ep9_heap::CellPtr;
use ep9_value::encoding::NUMBER_TAG;

/// The byte offset of the key half of slot `i` in a FEEDBACK cell.
#[inline(always)]
const fn key_off(i: u32) -> usize {
    fv::SLOTS + fv::SLOT_SIZE * i as usize + fv::KEY
}

/// The ShapeId of the object `o` (word0), as the key half's low 32 bits hold it.
#[inline(always)]
fn shape_id(o: u64) -> u32 {
    // SAFETY: a cell value the VM holds is live (crate invariant, object.rs).
    unsafe { object::cell(o).header() }.shape_id().get()
}

/// The elements cell and byte offset of element `i` of the receiver `o` for the fast case:
/// `o` an Array, `k` an int32 `>= 0` below `length` and the capacity, the element not a hole.
/// The cell is an ELEMENTS cell (Values) or an ELEMENTS_DOUBLE cell (raw f64, hole
/// [`delems::HOLE`]); the bool is true for the latter. Not a GC point; reads only.
#[inline(always)]
fn present_element(o: u64, k: u64) -> Option<(CellPtr, usize, bool)> {
    if k & NUMBER_TAG != NUMBER_TAG || !kinds::is_array(o) {
        return None;
    }
    let i = u32::try_from(int32_of(k)).ok()?;
    // The dense bound (one load): a DICTIONARY array (M5-P2 ELEM2) has a capacity of 0, so it
    // misses below whatever its `length` word says.
    if i >= object::array_len_dense(o) {
        return None;
    }
    let e = rd(object::cell(o), obj::ELEMENTS);
    if e == UNDEFINED {
        return None;
    }
    let e = object::cell(e);
    if i >= rd_i32(e, elems::CAPACITY) as u32 {
        return None;
    }
    let off = elems::DATA + 8 * i as usize;
    // SAFETY: `e` is live (crate invariant).
    if unsafe { e.header() }.kind() == kinds::ELEMENTS.get() {
        return (rd(e, off) != HOLE).then_some((e, off, false));
    }
    (object::raw_get(e, off) != delems::HOLE).then_some((e, off, true))
}

/// The keyed IC state change of slot `i` of the vector `v` for a fast-case receiver `o`
/// whose shape the key half `key` does not name: new -> monomorphic (the shape),
/// monomorphic -> megamorphic (the hole). Out of line: once per state change.
#[cold]
#[inline(never)]
fn note_receiver(rt: &Runtime, v: u64, i: u32, o: u64, key: u64) {
    let new = if key == UNDEFINED {
        shape::shape_of(o)
    } else {
        HOLE
    };
    // A shape is a cell: the store takes the barrier (the slot is weak for the GC).
    object::wr(&rt.heap, object::cell(v), key_off(i), new);
}

/// `o[k]` (LoadKeyed slot `s`), after the array-only path of `GetKeyedProperty` missed (a
/// hole, out of bounds, another receiver or key): a symbol key with a case in the stub cache
/// (`ic::private::fast_load`), else cold. The view case is in the cold body ([`cold_get`]; here it
/// made the x86-64 handler save 6 registers on entry, TA-X86-KEYED).
#[inline(always)]
pub(crate) fn fast_get(st: &mut St<'_>, o: u64, k: u64, _s: FSlot) -> Flow {
    // SAFETY: `st` is the state of this `GetKeyedProperty` (`St::new`).
    match unsafe { private::fast_load(st.cx, st.fp, st.pc, st.next, o, k) } {
        Some(v) => {
            st.acc = v;
            Flow::Next
        }
        None => Flow::Cold,
    }
}

/// `o[k] = v` (StoreKeyed slot `s`): the fast case stores a present Array element in place,
/// in the storage form of its kind, when `v` needs no kind transition.
///
/// The monomorphic hit (the key half names the receiver's shape) and a function without a
/// vector store and return `Flow::Next`: one ShapeId compare, no record, no budget test (the
/// shape holds the kind; the miss that installed the shape recorded it). The megamorphic hit
/// is its own tail (M5-P1-ORCH-3, MC-w19-10; V8 keeps its megamorphic keyed store apart): its
/// own store, then the sampled kinds-set record ([`set_megamorphic`]); no flag joins the two
/// tails, so the monomorphic path pays nothing for it. A state change goes cold
/// ([`note_receiver`]). A missing element goes to the grow case ([`grow_in_place`]).
///
/// The fast body of `SetKeyedProperty` ([`fast_set`]) does the usual case of it; the cold body
/// runs the whole ([`cold_front`]).
#[inline(always)]
fn set_whole(st: &mut St<'_>, o: u64, k: u64, v: u64, s: FSlot) -> Flow {
    let Some((e, off, doubles)) = present_element(o, k) else {
        // M7-P5 ICWIDE: a missing element of an Array, in place (in line, no call).
        return if k & NUMBER_TAG == NUMBER_TAG
            && kinds::is_array(o)
            && let Ok(i) = u32::try_from(int32_of(k))
            && let Some(bits) = grow_in_place(st.rt(), o, i, v)
        {
            record_as_cold(s, bits)
        } else {
            view::set(st, o, k, v, s)
        };
    };
    let fits = if doubles {
        val(v).is_number()
    } else {
        // An int32 fits every Values kind; anything else does not fit an INT32 kind.
        v & NUMBER_TAG == NUMBER_TAG || elements::kind_of(o) > elements::kind::HOLEY_INT32
    };
    if !fits {
        return Flow::Cold;
    }
    // A FROZEN array (M7-P3 ELEMKINDS) takes no store: it goes cold before the key half can
    // name its shape, so the monomorphic hit (a shape id compare) needs no test of its own.
    if let Some(vec) = feedback::vector(st.info()) {
        let key = feedback::key(vec, s.0);
        // An undefined key and the hole never equal a ShapeId (as in `ic::handler_for`).
        if key as u32 != shape_id(o) {
            if is_frozen(o) {
                return Flow::Cold;
            }
            if key == HOLE {
                return set_megamorphic(st, o, v, s, e, off, doubles);
            }
            note_receiver(st.rt(), vec, s.0, o, key);
            return Flow::Cold;
        }
    } else if is_frozen(o) {
        return Flow::Cold;
    }
    store_present(st.rt(), e, off, doubles, v);
    Flow::Next
}

/// **The grow case** of `SetKeyedProperty` (M7-P5 ICWIDE).
///
/// `a[i] = v` for the Array `a` whose element `i` is missing (a hole, or at or past `length`)
/// with no allocation: `property::array_store` (the array is extensible and no object above it
/// has an index key, so no setter or read-only property on the chain decides, §10.1.9.2), then
/// `object::array_set` in the case its in-line store takes (the kind `v` needs is the kind
/// the array has, the index is inside the capacity of the elements cell, the array is not a
/// prototype), with `length` set to `i + 1` at or past it. The bits the cold body records
/// (INDEX, ARRAY, the element case and the kinds-set bit of the kind before the store), or
/// `None` and nothing stored. Not a GC point.
///
/// It does not allocate and does not call, and it reads and writes neither half of the slot:
/// [`record_as_cold`] gives the bits to the record of the handler, so the value half after a
/// grow case is the one the cold path gives (the cold-miss rule), and the key half still
/// names only receivers of the fast case.
///
/// The load side has no such case. M7-P5 ICWIDE measured the wide load cases of [`fast_get`]
/// (a hole or an index past `length` of an Array, an element of another object, a string key
/// through the named-load case computation) and left them cold: that body is in line in the
/// `GetKeyedProperty` handler, so any call in it (the shape lookup, `object::element_get`)
/// and any new panic path (the fuse read through `Runtime::root`) makes LLVM put the frame
/// record on entry of the whole handler, and even a call-free hole case moved the block order
/// of the array path (+2 instructions per array hit; crypto +0.3% to +0.6%, mac a64). Their
/// place is the cold body (`interp/ops.rs`).
#[inline(always)]
fn grow_in_place(rt: &Runtime, a: u64, i: u32, v: u64) -> Option<u32> {
    use elements::kind as ek;
    if !crate::property::is_extensible(a) || shape::store_walks(rt, a) {
        return None;
    }
    let (from, refuse) = elements::store_kind(a, v);
    if refuse || from == ek::DICTIONARY || i >= object::arr::MAX_LENGTH {
        return None;
    }
    let len = object::array_len_dense(a);
    debug_assert!(object::array_get(a, i).is_none());
    // The kind of `object::array_set`; only a store that needs no transition goes on.
    let int32 = v & NUMBER_TAG == NUMBER_TAG;
    let values = from & !ek::HOLEY_BIT == ek::PACKED_ELEMENTS;
    let to = if i <= len && (int32 || (values && v != HOLE)) {
        from
    } else {
        let k = elements::join(from, elements::value_kind(v));
        if i > len { elements::holey(k) } else { k }
    };
    if to != from || shape::is_prototype_object(a) {
        return None;
    }
    let e = rd(object::cell(a), obj::ELEMENTS);
    if e == UNDEFINED {
        return None;
    }
    let e = object::cell(e);
    if i >= rd_i32(e, elems::CAPACITY) as u32 {
        return None;
    }
    // `profile::element_case`; not DICTIONARY, so the dense bound is the length.
    let case = if i >= len {
        keyed::OUT_OF_BOUNDS
    } else {
        keyed::HOLE
    };
    let bits = keyed::INDEX | keyed::ARRAY | case | elements::kinds_set_bit(from);
    let doubles = elements::storage(to) == Some(elements::Storage::Doubles);
    store_present(rt, e, elems::DATA + 8 * i as usize, doubles, v);
    if i >= len {
        object::wr(
            &rt.heap,
            object::cell(a),
            object::arr::LENGTH,
            int32_bits(i as i32 + 1),
        );
    }
    #[cfg(test)]
    GROW_HITS.with(|c| c.set(c.get() + 1));
    Some(bits)
}

/// The dispatch of a grow case ([`grow_in_place`]): `bits` (never 0) as a record of slot
/// `s`, which ORs them into the value half as `profile::record_keyed_cold` would have on the
/// cold path (the record of a `full` table; an `ics_only` table runs none, as its cold hook
/// records nothing). So a slot's value half after a grow case is the one the cold path gives,
/// and the case reads neither half (MC-w14-8).
#[inline(always)]
fn record_as_cold(s: FSlot, bits: u32) -> Flow {
    Flow::Record(profile::Rec::new(s, bits))
}

#[cfg(test)]
thread_local! {
    /// Tests (M7-P5 ICWIDE): how many stores the grow case ([`grow_in_place`]) did.
    pub(crate) static GROW_HITS: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

/// True if the Array `o` is FROZEN (`shape::level::FROZEN`, M7-P3 ELEMKINDS): its elements
/// are not writable. Not a GC point.
#[inline(always)]
fn is_frozen(o: u64) -> bool {
    elements::integrity_of(o) & crate::shape::level::FROZEN != 0
}

/// The store of a fast-case hit: `v` in place at `off` of the elements cell `e`, as raw f64
/// with a canonical NaN in a DOUBLE cell, else as a Value with the barrier. Not a GC point.
#[inline(always)]
fn store_present(rt: &Runtime, e: CellPtr, off: usize, doubles: bool, v: u64) {
    if doubles {
        object::raw_set(e, off, object::double_bits(v));
    } else {
        object::wr(&rt.heap, e, off, v);
    }
}

/// The megamorphic tail of [`fast_set`]: the store, then the kinds-set bit of a sampled kind
/// for its dispatch (`profile::keyed_hit_kind`; the hook PROFILE6 strips for `ics_only`). Not
/// a GC point.
#[inline(always)]
fn set_megamorphic(
    st: &mut St<'_>,
    o: u64,
    v: u64,
    s: FSlot,
    e: CellPtr,
    off: usize,
    doubles: bool,
) -> Flow {
    core::hint::cold_path();
    store_present(st.rt(), e, off, doubles, v);
    match profile::keyed_hit_kind(st, o) {
        0 => Flow::Next,
        bits => Flow::Record(profile::Rec::new(s, bits)),
    }
}

/// CreateDataProperty `o[k] = v` with the opcode's `flags` (DefineKeyedOwn slot `s`). Always
/// cold.
#[inline(always)]
pub(crate) fn fast_define_own(
    _st: &mut St<'_>,
    _o: u64,
    _k: u64,
    _v: u64,
    _flags: u8,
    _s: FSlot,
) -> Flow {
    Flow::Cold
}

/// An array literal element `a[i] = v` (StoreInArrayLiteral slot `s`). Always cold: the
/// element is a hole of the boilerplate (a `HOLE` record per execution). The cold body does the
/// usual store in place ([`literal_element`]).
#[inline(always)]
pub(crate) fn fast_sta_in_array_literal(
    _st: &mut St<'_>,
    _a: u64,
    _i: u64,
    _v: u64,
    _s: FSlot,
) -> Flow {
    Flow::Cold
}

/// `k in o` (HasKeyed slot `s`): the result goes to the accumulator. Always cold: the generic
/// `property::has` answers an int32 index without a string key.
#[inline(always)]
pub(crate) fn fast_has(_st: &mut St<'_>, _k: u64, _o: u64, _s: FSlot) -> Flow {
    Flow::Cold
}

#[cfg(test)]
pub(crate) use view::VIEW_HITS;

/// The bits that `profile::keyed_bits` records for the index key `i` of the view `o`: its element type, and
/// an index past its length. 0 for a receiver that is no view. Not a GC point.
#[inline(always)]
pub(crate) fn view_bits(o: u64, i: u32) -> u32 {
    view::index_bits(o, i)
}

// The view cases of the keyed bodies (TypedArray TA-2 TA-KEYED; module docs inside).
mod view {
    //! **The view cases (TypedArray TA-2 TA-KEYED; design `docs/plan/notes/typedarray-design.md`
    //! §6.1, §4.1, §5.2).** [`set`] is the tail of `fast_set`, and [`get`] the first step of
    //! the `GetKeyedProperty` cold body (`super::cold_get`), for a receiver that is no Array
    //! case: a TypedArray (a view kind, `kinds::is_view_kind`) with an int32 key `i >= 0`;
    //! anything else is cold. [`set`] starts with one compare of the cell kind (a kind past
    //! `PROXY_CALLABLE` is a view), then a cold-path hint (M7-P5 ICWIDE: a new case on the
    //! array paths cost +2 instructions per array hit; this one costs none per Array store
    //! hit). [`get`] is not in the fast handler (TA-X86-KEYED): there its bound code made the
    //! x86-64 handler save 6 registers on entry, +16 instructions per Array load hit
    //! (navier-stokes +6.1%). Neither makes a call or reads IC state.
    //!
    //! ```text
    //! element type t = cell kind - INT8_VIEW; BigInt64, BigUint64 (a BigInt allocates) and
    //!   Float16 (its conversion is a call, `ep9_math::f16`) are cold
    //! bound (IsValidIntegerIndex, read at each access: a detach or resize between two calls
    //!   changes it, so no IC state remembers it):
    //!   TYPED_FIXED (7)     the +40 length (0 once detached)
    //!   TYPED_VARIABLE (8)  a resizable ArrayBuffer: its byte length (slot 1; detached: out of
    //!                       bounds), the +48 byte offset, the +40 length or "auto" (out of
    //!                       bounds when the view does not fit)
    //!   a SharedArrayBuffer (any form): cold, in bounds or not (see below)
    //! GetKeyedProperty   i in bounds: the element as a Number (Uint32 above 2^31 - 1 a double,
    //!                    a float NaN the one NaN); else undefined (no prototype walk, §10.4.5.4)
    //! SetKeyedProperty   i in bounds and v a Number that needs no call (an int32 for the integer
    //!                    types, which Uint8Clamped clamps; any Number for Float32 and Float64):
    //!                    the store; else cold (out of bounds too; a double into an integer type
    //!                    needs `trunc`, a libm call on baseline x86-64)
    //! ```
    //!
    //! A view on a SharedArrayBuffer is cold (TA-ORCH-12, TA-ORCH-13): a plain access to shared
    //! bytes goes through `shared_mem` (an element: one racy access of its width, `read_raw` with
    //! `IsTypedArray::Yes`), and the spec path does it. An atomic arm here would make the hit
    //! code larger for every view; the miss costs one compare of the buffer's class, which
    //! the case read before too. So a hit reads and writes only non-shared bytes, with plain
    //! loads and stores. A view element is aligned to its size (a byte offset that is a
    //! multiple of the size, on a store base that is 8-aligned), else the case is cold. The
    //! bound and the data word come from the view and from its buffer, which
    //! `typed_array::new_view` took only after `array_buffer::buffer_class` passed: an engine
    //! buffer keeps its table entry while it lives, and only `array_buffer.rs` writes its slots
    //! (BRAND-T, design §5.1 note (1)), so the raw slot reads here trust them. The view case reads no Value slot it does not check
    //! and writes none (a store writes raw bytes: no barrier).
    //!
    //! **The cold-miss rule** holds for the views as for the Arrays: the cold body records
    //! `INDEX | OBJECT` for an int32 key `>= 0` on a view, the element type of the view and an
    //! index past its length ([`super::view_bits`]), and no kinds-set bit: the view kinds are no
    //! `elements::plain_elements_kind`, and the kinds-set bits 7 and 8 have no writer (a negative
    //! int32 records `OTHER_KEY`, so it is cold here).
    //! - A LoadKeyed view hit runs in the cold body, after `profile::record_keyed_cold`
    //!   recorded these bits: the LoadKeyed key half keeps no state (H16 "the keyed IC state is
    //!   live only for StoreKeyed"), so a view load needs no fast handler state (a state change
    //!   in the `GetKeyedProperty` handler gives its array path a frame, M7-P5 ICWIDE).
    //! - A StoreKeyed view hit records as cold too, and it leaves the key half alone (as every
    //!   case that is not the Array fast case, MC-w14-6), so the key half names only Array
    //!   receivers, and an Array hit still needs a cold `ARRAY` record first. A view shape in
    //!   the key half (design §6.1) would make the hit read the vector, and that read gave the
    //!   `SetKeyedProperty` handler two more saved registers on entry (+3 instructions per
    //!   Array store hit; navier-stokes +0.4%, mac a64).

    use super::{known_cell, record_as_cold};
    use crate::abi::ObjectClass;
    use crate::array_buffer as ab;
    use crate::conv;
    use crate::elements::kind as ek;
    use crate::external_ref::ExternalRef;
    use crate::frame::{UNDEFINED, int32_bits, int32_of};
    use crate::interp::dsl::FSlot;
    use crate::interp::{Flow, St};
    use crate::kinds;
    use crate::layout;
    use crate::object::{self, elems, rd};
    use crate::profile::keyed;
    use crate::runtime::val;
    use crate::shape;
    use ep9_heap::CellPtr;
    use ep9_value::encoding::NUMBER_TAG;

    #[cfg(test)]
    thread_local! {
        /// Tests (TA-2 TA-KEYED): the view hits, loads and stores ([`get`], [`set`]).
        pub(crate) static VIEW_HITS: core::cell::Cell<[u32; 2]> =
            const { core::cell::Cell::new([0, 0]) };
    }

    /// The bits the cold body records for an int32 key `>= 0` on a view
    /// (`profile::keyed_key`, `profile::keyed_receiver`).
    pub(super) const VIEW_BITS: u32 = keyed::INDEX | keyed::OBJECT;

    /// False if `o` is no view, by one compare: a JS receiver whose cell kind is past
    /// `PROXY_CALLABLE` is a view (the kinds after the views are engine cells, never a
    /// receiver Value); a non-cell gives kind 0. The first test of [`get`] and [`set`], before
    /// the cold-path hint (module doc). Not a GC point.
    #[inline(always)]
    fn maybe_view(o: u64) -> bool {
        kinds::cell_kind(o) > kinds::PROXY_CALLABLE.get()
    }

    /// True if `o` is a TypedArray: a cell of one of the 12 view kinds. Not a GC point.
    #[inline(always)]
    fn is_view(o: u64) -> bool {
        kinds::is_view_kind(kinds::cell_kind(o))
    }

    /// The int32 of the Value `v`, if it is an int32.
    #[inline(always)]
    fn int32(v: u64) -> Option<i32> {
        (v & NUMBER_TAG == NUMBER_TAG).then(|| int32_of(v))
    }

    /// The size in bytes of the element type `t` (a Table 71 row; `layout::VIEW_ELEMENT_SIZES`
    /// with no bounds check).
    #[inline(always)]
    fn elem_size(t: u8) -> usize {
        match t {
            0..=2 => 1,
            3 | 4 | 9 => 2,
            5 | 6 | 10 => 4,
            _ => 8,
        }
    }

    /// Where the key of a view access lands ([`element`]).
    enum At {
        /// Element `i` of type `t` at `p`, aligned to its size, inside the view's live store
        /// (never shared bytes).
        Elem { t: u8, p: *mut u8 },
        /// IsValidIntegerIndex is false (out of bounds, detached): a load gives undefined.
        Out,
        /// A case the view hit does not take: the cold body.
        Cold,
    }

    /// Internal slot `i` of the engine buffer `b` (a view's +24: trusted, module doc), read
    /// raw, with no check that can panic. `None` if `b` or its slots word is not a cell (never
    /// for an engine buffer). Not a GC point.
    #[inline(always)]
    fn buffer_slot(b: u64, i: usize) -> Option<u64> {
        let bc = CellPtr::from_value(val(b))?;
        let s = CellPtr::from_value(val(rd(bc, object::slot_obj::SLOTS)))?;
        Some(rd(s, elems::DATA + 8 * i))
    }

    /// IsValidIntegerIndex (§10.4.5.14) of the int32 key `k` on the view `o` against its
    /// current bound, and the address of the element: the rules of the module doc. Not a GC
    /// point; reads only.
    #[inline(always)]
    fn element(o: u64, k: u64) -> At {
        debug_assert!(is_view(o));
        let Some(i) = int32(k).and_then(|i| usize::try_from(i).ok()) else {
            return At::Cold;
        };
        let t = kinds::cell_kind(o) - kinds::INT8_VIEW.get();
        if matches!(t, 7..=9) {
            return At::Cold;
        }
        let size = elem_size(t);
        let c = known_cell(o);
        let b = rd(c, layout::VIEW_BUFFER as usize);
        let Some(bc) = CellPtr::from_value(val(b)) else {
            return At::Cold;
        };
        const SAB: u64 = int32_bits(ObjectClass::SharedArrayBuffer.id() as i32);
        if rd(bc, object::slot_obj::CLASS) == SAB {
            // TA-ORCH-12, -13: shared bytes take the atomic spec path (module doc).
            return At::Cold;
        }
        let len = int32(rd(c, layout::VIEW_LENGTH as usize));
        let n = if shape::elements_kind(shape::shape_of(o)) == ek::TYPED_FIXED {
            // The +40 length (0 once detached); a length of 2^31 or more is a double: cold.
            match len {
                Some(n) => n as usize,
                None => return At::Cold,
            }
        } else {
            // TYPED_VARIABLE (a resizable ArrayBuffer): the bound reads the buffer at each
            // access (a resize writes no view).
            let (Some(flags), Some(bytes), Some(off), Some(len)) = (
                buffer_slot(b, ab::slot::FLAGS).and_then(int32),
                buffer_slot(b, ab::slot::BYTE_LENGTH).and_then(int32),
                int32(rd(c, layout::VIEW_BYTE_OFFSET as usize)),
                len,
            ) else {
                return At::Cold;
            };
            if flags & ab::flag::DETACHED != 0 {
                return At::Out;
            }
            let (bytes, off) = (bytes as usize, off as usize);
            if len == layout::VIEW_LENGTH_AUTO {
                if off > bytes {
                    return At::Out;
                }
                (bytes - off) / size
            } else {
                // A fixed length on a resizable buffer: out of bounds when it does not fit.
                let n = len as usize;
                if off + n * size > bytes {
                    return At::Out;
                }
                n
            }
        };
        if i >= n {
            return At::Out;
        }
        let data = ExternalRef::<u8>::from_word(rd(c, layout::VIEW_DATA as usize))
            .get()
            .cast_mut();
        let p = data.wrapping_add(i * size);
        if data.is_null() || !p.addr().is_multiple_of(size) {
            return At::Cold;
        }
        At::Elem { t, p }
    }

    /// The little-endian bytes of element type `t` at `p` (never shared bytes).
    ///
    /// # Safety
    /// `[p, p + elem_size(t))` is inside a live store that no other thread writes, and `p` is
    /// aligned to that size.
    #[inline(always)]
    unsafe fn load_raw(p: *mut u8, t: u8) -> u64 {
        // SAFETY: the caller's contract.
        unsafe {
            match elem_size(t) {
                1 => u64::from(p.read()),
                2 => u64::from(u16::from_le(p.cast::<u16>().read())),
                4 => u64::from(u32::from_le(p.cast::<u32>().read())),
                _ => u64::from_le(p.cast::<u64>().read()),
            }
        }
    }

    /// Writes the low bytes of `x` as element type `t` at `p`, little endian ([`load_raw`]'s
    /// rules).
    ///
    /// # Safety
    /// As [`load_raw`].
    #[inline(always)]
    unsafe fn store_raw(p: *mut u8, t: u8, x: u64) {
        // SAFETY: as `load_raw`.
        unsafe {
            match elem_size(t) {
                1 => p.write(x as u8),
                2 => p.cast::<u16>().write((x as u16).to_le()),
                4 => p.cast::<u32>().write((x as u32).to_le()),
                _ => p.cast::<u64>().write(x.to_le()),
            }
        }
    }

    /// RawBytesToNumeric (§25.1.3.15) of the bytes `x` of the Number element type `t`, as
    /// `array_buffer::raw_to_value` boxes it (the int32 form when it fits; the one NaN).
    #[inline(always)]
    fn raw_value(t: u8, x: u64) -> u64 {
        match t {
            0 => int32_bits(i32::from(x as u8 as i8)),
            1 | 2 => int32_bits(i32::from(x as u8)),
            3 => int32_bits(i32::from(x as u16 as i16)),
            4 => int32_bits(i32::from(x as u16)),
            5 => int32_bits(x as u32 as i32),
            6 => conv::num(ep9_value::uint32_to_double(x as u32)),
            10 => conv::num(f64::from(f32::from_bits(x as u32))),
            _ => conv::num(f64::from_bits(x)),
        }
    }

    /// NumericToRawBytes (§25.1.3.17) of `v` for the element type `t` when it needs no call:
    /// an int32 for the integer types (Uint8Clamped clamps it: ToUint8Clamp of an integer), any
    /// Number for Float32 and Float64 (one NaN pattern each, as `array_buffer::number_to_raw`).
    /// `None` for any other value or type.
    #[inline(always)]
    fn value_raw(t: u8, v: u64) -> Option<u64> {
        match t {
            2 => Some(int32(v)?.clamp(0, 255) as u64),
            0..=6 => Some(u64::from(int32(v)? as u32)),
            10 => {
                let n = val(v).as_number()?;
                let f = if n.is_nan() { f32::NAN } else { n as f32 };
                Some(u64::from(f.to_bits()))
            }
            11 => {
                let n = val(v).as_number()?;
                Some(if n.is_nan() { f64::NAN } else { n }.to_bits())
            }
            _ => None,
        }
    }

    /// The view case of `GetKeyedProperty` (its cold body, `super::cold_get`): for a view `o`
    /// and a key the case takes, the element or undefined; else `None` (the generic operation).
    /// Records nothing (the cold body recorded [`VIEW_BITS`] before). Never allocates, never
    /// calls; not a GC point.
    #[inline(always)]
    pub(super) fn get(o: u64, k: u64) -> Option<u64> {
        if !is_view(o) {
            return None;
        }
        let v = match element(o, k) {
            At::Cold => return None,
            At::Out => UNDEFINED,
            At::Elem { t, p } => {
                // SAFETY: element `i` is below the view's current bound, so it is inside the
                // live store (the view holds its buffer and the buffer its store, design
                // §5.1), not a shared one (checked), and `p` is aligned (checked).
                raw_value(t, unsafe { load_raw(p, t) })
            }
        };
        #[cfg(test)]
        VIEW_HITS.with(|c| c.set([c.get()[0] + 1, c.get()[1]]));
        Some(v)
    }

    /// The view case of `SetKeyedProperty`: for a view `o` (the receiver), the in-bounds store
    /// of a Number that needs no call, recorded as the cold body records it ([`VIEW_BITS`]);
    /// else cold. The key half stays as it is (module doc). Never allocates, never calls; not
    /// a GC point.
    #[inline(always)]
    pub(super) fn set(_st: &mut St<'_>, o: u64, k: u64, v: u64, s: FSlot) -> Flow {
        if !maybe_view(o) {
            return Flow::Cold;
        }
        core::hint::cold_path();
        if !is_view(o) {
            return Flow::Cold;
        }
        let At::Elem { t, p } = element(o, k) else {
            return Flow::Cold;
        };
        let Some(x) = value_raw(t, v) else {
            return Flow::Cold;
        };
        // SAFETY: as `get`; no JS ran after the bound was read (`v` is a Number already).
        unsafe { store_raw(p, t, x) };
        #[cfg(test)]
        VIEW_HITS.with(|c| c.set([c.get()[0], c.get()[1] + 1]));
        record_as_cold(s, VIEW_BITS | type_bits(o))
    }

    /// The bits of the element type of the view `o` (`profile::keyed::view_code`): that of a view of a fixed
    /// length on bytes that are not shared, which compiled code reads and writes with one instruction. Not a
    /// GC point.
    #[inline(always)]
    pub(super) fn type_bits(o: u64) -> u32 {
        const SAB: u64 = int32_bits(ObjectClass::SharedArrayBuffer.id() as i32);
        let buffer = rd(known_cell(o), layout::VIEW_BUFFER as usize);
        let shared =
            CellPtr::from_value(val(buffer)).is_none_or(|b| rd(b, object::slot_obj::CLASS) == SAB);
        if shared || shape::elements_kind(shape::shape_of(o)) != ek::TYPED_FIXED {
            return keyed::VIEW_MANY;
        }
        keyed::view_code(kinds::cell_kind(o) - kinds::INT8_VIEW.get())
    }

    /// `profile::keyed_bits` of an index key `i`: the element type, and an index past the length.
    pub(super) fn index_bits(o: u64, i: u32) -> u32 {
        if !is_view(o) {
            return 0;
        }
        let past = i32::try_from(i).is_ok_and(|i| matches!(element(o, int32_bits(i)), At::Out));
        type_bits(o) | if past { keyed::OUT_OF_BOUNDS } else { 0 }
    }

    /// Stores `v` as element `i` of type `t` of the live, not shared store at `data`, with `i`
    /// below the bound of the view: the last steps of [`set`], with one arm for each type, so
    /// each has its size as a constant. False, with nothing stored, for a value or a type that
    /// [`value_raw`] refuses, and for an element that is not aligned.
    #[inline(always)]
    pub(super) fn store_at(data: *mut u8, i: usize, t: u8, v: u64) -> bool {
        /// The arm of the type `T`.
        #[inline(always)]
        fn arm<const T: u8>(data: *mut u8, i: usize, v: u64) -> bool {
            let p = data.wrapping_add(i * elem_size(T));
            if !p.addr().is_multiple_of(elem_size(T)) {
                return false;
            }
            let Some(x) = value_raw(T, v) else {
                return false;
            };
            // SAFETY: as `get` (the caller checked the bound and the buffer); `p` is aligned.
            unsafe { store_raw(p, T, x) };
            #[cfg(test)]
            VIEW_HITS.with(|c| c.set([c.get()[0], c.get()[1] + 1]));
            true
        }
        match t {
            0 | 1 => arm::<1>(data, i, v),
            2 => arm::<2>(data, i, v),
            3 | 4 => arm::<4>(data, i, v),
            5 | 6 => arm::<6>(data, i, v),
            10 => arm::<10>(data, i, v),
            11 => arm::<11>(data, i, v),
            _ => false,
        }
    }
}

/// The `GetKeyedProperty` cold body after `profile::record_keyed_cold`: the view case
/// ([`view::get`]: the element or undefined into the accumulator), then a private name that the
/// stub cache knows (`ic::private::probe_load`, E8), then a public symbol key
/// (`slow::property::get_symbol`), then an atom key of an object ([`get_name`]) and a character of
/// a string ([`char_of`]), else the generic operation (`slow::prop`, as `ops.rs` `prop_cold`). The
/// view case is here, not in [`fast_get`], so the
/// fast handler keeps the base code of its Array path (TA-X86-KEYED: in the fast handler its
/// bound code made the x86-64 handler save 6 registers on entry). A view load hit pays the
/// jump to the cold handler and its record, as before TA-2.
#[inline(always)]
pub(crate) fn cold_get(st: &mut St<'_>, o: u64, k: u64) -> Done {
    if let Some(v) = view::get(o, k) {
        st.acc = v;
        return Done::Next;
    }
    if kinds::is_symbol(k) {
        if let Some(v) = private::probe_load(st.rt(), o, k) {
            st.acc = v;
            return Done::Next;
        }
        // A public symbol: the walk. The fast body of a one-byte site has asked the stub cache.
        if !crate::symbol::is_private_key(k) && kinds::is_object(o) {
            let r = slow::property::get_symbol(st.cx, st.fp, st.pc, o, k);
            return st.result(r);
        }
    } else if kinds::is_object(o) {
        // A proxy, an arguments object, a view or a namespace has no case and no answer in its storage.
        if crate::string::is_atom(k) && !crate::exotic::is_hooked(kinds::cell_kind(o)) {
            // The shape of an object in dictionary mode says nothing about its names: no case.
            let r = if shape::is_dictionary(shape::shape_of(o)) {
                get_dictionary_name(st.cx, st.fp, st.pc, o, k)
            } else {
                let h = private::name_case(st.rt(), o, k);
                if let Some(v) = private::own_name_hit(o, k, h) {
                    st.acc = v;
                    return Done::Next;
                }
                get_name(st.cx, st.fp, st.pc, o, k, h)
            };
            return st.result(r);
        }
    } else if let Some(v) = char_of(st.rt(), o, k) {
        st.acc = v;
        return Done::Next;
    }
    let r = crate::interp::slow::prop(
        st.cx,
        st.fp,
        st.pc,
        crate::interp::slow::PropOp::GetKeyed,
        o,
        k,
        UNDEFINED,
    );
    st.result(r)
}

// ---- E8 PRIVATE-NAME-IC: the cold bodies of the other 3 keyed opcodes that take a private name.
// At the file end: no line above moves. Each one runs after `profile::record_keyed_cold`, so a
// hit records what it did before: the cold-miss rule (module docs) and every fact stay.

use crate::frame::TRUE;
use crate::ic::private;
use crate::interp::slow::{self, CmpOp, PropOp};

/// The `SetKeyedProperty` cold body: `o.#x = v` through the stub cache
/// (`ic::private::probe_store`), else the generic operation. `v` is the accumulator.
#[inline(always)]
pub(crate) fn cold_set(st: &mut St<'_>, o: u64, k: u64, v: u64) -> Done {
    if private::probe_store(st.rt(), o, k, v) {
        return Done::Next;
    }
    let r = slow::prop(st.cx, st.fp, st.pc, PropOp::SetKeyed, o, k, v);
    st.result(r)
}

/// The `DefineKeyedOwnProperty` cold body: the add of a private name (flags 0x02) through the
/// stub cache (`ic::private::probe_define`), else the generic operation. `v` is the accumulator.
#[inline(always)]
pub(crate) fn cold_define_own(st: &mut St<'_>, o: u64, k: u64, v: u64, flags: u8) -> Done {
    if flags == private::ADD_FLAGS && private::probe_define(st.rt(), o, k, v) {
        return Done::Next;
    }
    let r = slow::prop(st.cx, st.fp, st.pc, PropOp::DefineKeyedOwn(flags), o, k, v);
    st.result(r)
}

/// The `TestIn` cold body (`k in` the accumulator): true for a private name that the stub cache
/// knows (`ic::private::probe_has`), else the generic operation.
#[inline(always)]
pub(crate) fn cold_has(st: &mut St<'_>, k: u64) -> Done {
    if private::probe_has(st.rt(), st.acc, k) {
        st.acc = TRUE;
        return Done::Next;
    }
    let r = slow::compare(st.cx, st.fp, st.pc, CmpOp::In, k, st.acc);
    st.result(r)
}

// ---- the lean fast body of SetKeyedProperty (KEYED-STORE-LEAN) ---------------------------------
//
// [`set_whole`] has checked reads (each one a panic path), it calls out in three rare places (the
// barrier, the key half's state change, the view conversions), and its grow case keeps many
// values live, so its x86-64 handler saved 6 registers on entry: 12 instructions and 12 stack
// accesses on every element store. The fast body does the common hits of it only: a present
// element of a monomorphic or a megamorphic site ([`site_takes`]) and an append or a hole
// ([`grow_lean`]). The cold body runs [`set_whole`] first ([`cold_front`]), so every other hit
// stays a hit with the same record (the form of `interp/tails.rs`).

/// The fast body of `SetKeyedProperty`: a hit of [`set_whole`], or the cold body, with nothing
/// changed. One tail for each storage form, so few values are live at once. The barrier stays
/// in the store of a present element (x86-64: a keep-call, `object::wr_keep`): a large elements
/// cell logs each store of a cell (`ep9_heap::remembered`), so that case is no rare one.
#[inline(always)]
pub(crate) fn fast_set(st: &mut St<'_>, o: u64, k: u64, v: u64, s: FSlot) -> Flow {
    if !fits_int32(k) || !is_cell(o) {
        return Flow::Cold;
    }
    let oc = known_cell(o);
    // SAFETY: `o` is live (crate invariant).
    if unsafe { oc.header() }.kind() != kinds::ARRAY.get() {
        core::hint::cold_path();
        return set_fixed_view(o, k, v, s);
    }
    // A negative index is past every length and capacity here.
    let i = k as u32;
    // One place for the missing elements, so the handler has one copy of the grow case.
    'missing: {
        if i >= rd(oc, object::arr::LENGTH) as u32 {
            break 'missing;
        }
        let Some(e) = elements_with(o, i) else {
            return Flow::Cold;
        };
        let off = elems::DATA + 8 * i as usize;
        // SAFETY: `e` is live (crate invariant).
        let values = || unsafe { e.header() }.kind() == kinds::ELEMENTS.get();
        if values() {
            if rd(e, off) == HOLE {
                break 'missing;
            }
        } else if object::raw_get(e, off) == delems::HOLE {
            break 'missing;
        }
        // One place for both forms, so the slot operand is read here and not before.
        if !site_takes(st, s, o) {
            return Flow::Cold;
        }
        if values() {
            if fits_int32(v) {
                put(e, off, v);
                return Flow::Next;
            }
            // Anything but an int32 does not fit an INT32 kind.
            if kind_known(o) <= elements::kind::HOLEY_INT32 {
                return Flow::Cold;
            }
            object::wr_keep(&st.rt().heap, e, off, v);
            return Flow::Next;
        }
        if !is_number(v) {
            return Flow::Cold;
        }
        object::raw_set(e, off, double_word(v));
        return Flow::Next;
    }
    grow_lean::<false>(st, o, i, v, s)
}

/// The elements cell of the Array `o` if it has room for element `i`. A DICTIONARY array has a
/// capacity of 0.
#[inline(always)]
fn elements_with(o: u64, i: u32) -> Option<CellPtr> {
    let e = rd(known_cell(o), obj::ELEMENTS);
    if e == UNDEFINED {
        return None;
    }
    let e = known_cell(e);
    (i < rd_i32(e, elems::CAPACITY) as u32).then_some(e)
}

/// True if the slot `s` lets the fast body store into a present element of the Array `o` with
/// no record: its key half names the shape of `o` (the site ran cold once with it, and the shape
/// is not FROZEN), or the site is megamorphic, `o` is not FROZEN and no kind sample is due
/// (`profile::keyed_hit_kind`). A function with no vector goes cold.
#[inline(always)]
fn site_takes(st: &St<'_>, s: FSlot, o: u64) -> bool {
    let vec = st.info().vector.get();
    if vec == UNDEFINED {
        return false;
    }
    let key = rd(known_cell(vec), key_off(s.0)) as u32;
    // SAFETY: `o` is a live object (crate invariant).
    key == unsafe { known_cell(o).header() }.shape_id().get()
        || (key == HOLE as u32
            && st.cx.budget <= crate::interp::BUDGET - profile::CALL_WINDOW
            && flags_of(shape_known(o)) & shape::level::FROZEN == 0)
}

/// `shape::shape_of(o)` with no panic path.
#[inline(always)]
fn shape_known(o: u64) -> CellPtr {
    // SAFETY: `o` is a live object (crate invariant).
    let id = unsafe { known_cell(o).header() }.shape_id().get();
    const CAGE: u32 = crate::layout::SHAPE_CAGE_ALIGN.trailing_zeros();
    let base = if cfg!(target_arch = "x86_64") {
        // Two shifts, so no 64-bit constant is in a register ([`fits_int32`]).
        opaque(o >> CAGE) << CAGE
    } else {
        o & !(crate::layout::SHAPE_CAGE_ALIGN - 1)
    };
    let s = base | u64::from(id);
    debug_assert_eq!(s, shape::shape_of(o));
    known_cell(s)
}

/// The flags word of the shape `s`.
#[inline(always)]
fn flags_of(s: CellPtr) -> i32 {
    rd_i32(s, crate::layout::SHAPE_FLAGS as usize)
}

/// [`elements::kind_of`] with no panic path.
#[inline(always)]
fn kind_known(o: u64) -> u8 {
    let counts = rd_i32(shape_known(o), crate::layout::SHAPE_COUNTS as usize);
    (counts as u32 >> crate::layout::SHAPE_ELEMENTS_KIND_SHIFT) as u8
}

/// True if the Array `o` is under the current realm's initial `%Array.prototype%` and no object
/// from there up has an index key (static fuse 11, `fuse::no_index_key_from`), so a missing
/// element of `o` is on no object of its chain. This is the usual Array, also after fuse 6
/// popped (`shape::proto_index_keys`: one Proxy or one object with an element became a
/// prototype somewhere). `false` for any other Array: [`grow_in_place`] asks both fuses. No
/// panic path, no call.
#[inline(always)]
fn no_index_above(rt: &Runtime, o: u64) -> bool {
    Some(shape::proto_known(shape_known(o)))
        == rt.root_checked(crate::runtime::Root::ArrayPrototype)
        && crate::fuse::initial_intact(rt)
        && !crate::call::any_fast_paths_off()
}

/// [`grow_in_place`] of the fast body: the store of `v` into the missing element `i` of the Array
/// `o` (a hole, or at or past `length`, which becomes `i + 1`), if it needs no allocation, no
/// kind transition and no call for the barrier, with the record of the cold path; else the cold
/// body, with nothing changed. Each word is read where it is used, so few values are live at
/// once. `DEFINE`: CreateDataProperty (§7.3.5), which asks no object above `o`.
#[inline(always)]
fn grow_lean<const DEFINE: bool>(st: &mut St<'_>, o: u64, i: u32, v: u64, s: FSlot) -> Flow {
    use elements::kind as ek;
    let oc = known_cell(o);
    // Room first: an append that has to allocate leaves early.
    let Some(e) = elements_with(o, i) else {
        return Flow::Cold;
    };
    // Growth doubles a capacity, so it can be past the dense limit: an element there makes the
    // array a DICTIONARY.
    if i >= object::arr::MAX_LENGTH {
        return Flow::Cold;
    }
    // An extensible shape has no integrity level, so the elements are writable.
    // SAFETY: `o` is live (crate invariant).
    if unsafe { oc.header() }.flags() & kinds::FLAG_IS_PROTOTYPE != 0
        || !(DEFINE || no_index_above(rt_late(st.cx), o))
        || flags_of(shape_known(o)) & shape::flag::EXTENSIBLE == 0
    {
        return Flow::Cold;
    }
    let from = kind_known(o);
    // `object::array_set`: a gap makes the kind holey.
    if from & ek::HOLEY_BIT == 0 && i > rd(oc, object::arr::LENGTH) as u32 {
        return Flow::Cold;
    }
    // Anything but an int32 does not fit an INT32 kind, and the hole is no value to store.
    if !fits_int32(v) && (from < ek::PACKED_DOUBLE || v == HOLE) {
        return Flow::Cold;
    }
    debug_assert!(object::array_get(o, i).is_none() && from < ek::DICTIONARY);
    // SAFETY: `e` is live (crate invariant).
    let values = || unsafe { e.header() }.kind() == kinds::ELEMENTS.get();
    // The last tests: a store that logs `e` (each store of a cell, if `e` is old and above 8 KiB:
    // with the barrier call here, aarch64 saves 2 registers on entry), and a value that no double
    // is.
    if !is_number(v) && (!values() || (is_cell(v) && host_fires(rt_late(st.cx), e))) {
        return Flow::Cold;
    }
    let case = if i >= rd(oc, object::arr::LENGTH) as u32 {
        // An int32: no barrier. `i` is below a capacity, so `i + 1` is an int32.
        put(oc, object::arr::LENGTH, int32_bits(i as i32 + 1));
        keyed::OUT_OF_BOUNDS
    } else {
        keyed::HOLE
    };
    let off = elems::DATA + 8 * i as usize;
    if values() {
        put(e, off, v);
    } else {
        object::raw_set(e, off, double_word(v));
    }
    #[cfg(any(test, feature = "fastdiff-hits"))]
    if !DEFINE {
        // Counts the walk that fuse 11 saved, as the cold path does.
        let walks = shape::store_walks(st.rt(), o);
        debug_assert!(!walks);
    }
    #[cfg(test)]
    GROW_HITS.with(|c| c.set(c.get() + 1));
    // The kind did not change: read again (`opaque`), so nothing of it is live across the store.
    let now = elements::KINDS_SET_SHIFT + u32::from(kind_known(opaque(o)));
    // `elements::kinds_set_bit`; `opaque` for the x86-64 `bts`: a shift by `cl` would move `v`.
    let now = 1 << (opaque(u64::from(now)) as u32 & 31);
    record_as_cold(s, keyed::INDEX | keyed::ARRAY | case | now)
}

/// True if `v` is an int32: it fits every elements kind and needs no barrier. x86-64: a shift, so
/// no 64-bit constant is in a register (`keepcall::is_cell`).
#[inline(always)]
fn fits_int32(v: u64) -> bool {
    if cfg!(target_arch = "x86_64") {
        tag_bits(v) == NUMBER_TAG >> TAG_SHIFT
    } else {
        v & NUMBER_TAG == NUMBER_TAG
    }
}

/// True if `v` is a Number ([`fits_int32`]'s form).
#[inline(always)]
fn is_number(v: u64) -> bool {
    if cfg!(target_arch = "x86_64") {
        tag_bits(v) != 0
    } else {
        v & NUMBER_TAG != 0
    }
}

/// `object::double_bits` of the Number `v` (one NaN), with no panic path.
#[inline(always)]
fn double_word(v: u64) -> u64 {
    let d = if fits_int32(v) {
        ep9_value::int32_to_double(int32_of(v))
    } else {
        crate::runtime::val(v).as_double().unwrap_or(f64::NAN)
    };
    let bits = if d.is_nan() {
        delems::CANONICAL_NAN
    } else {
        d.to_bits()
    };
    debug_assert_eq!(bits, object::double_bits(v));
    bits
}

/// The view case of the fast body: [`view::set`] for a view of a fixed length (`TYPED_FIXED`) and
/// an int32 key `k`, with the same tests. Each word is read where it is used, so the x86-64 handler
/// needs no register more. Any other view goes to the cold body, whose [`view::set`] has them all.
#[inline(always)]
fn set_fixed_view(o: u64, k: u64, v: u64, s: FSlot) -> Flow {
    use crate::layout;
    let c = known_cell(o);
    // SAFETY: `c` is live (crate invariant).
    let kind = || unsafe { c.header() }.kind();
    // The cell kind first: a string has no shape.
    if !kinds::is_view_kind(kind()) || kind_known(o) != elements::kind::TYPED_FIXED {
        return Flow::Cold;
    }
    // The buffer of a view is an engine buffer, whose class word is an int32 (module docs of
    // `view`). Shared bytes take the atomic spec path.
    let buffer = known_cell(rd(c, layout::VIEW_BUFFER as usize));
    if rd_i32(buffer, object::slot_obj::CLASS)
        == crate::abi::ObjectClass::SharedArrayBuffer.id() as i32
    {
        return Flow::Cold;
    }
    // 0 once detached; past int32 it is a double. A negative index is past every length here.
    let i = k as u32;
    let len = rd(c, layout::VIEW_LENGTH as usize);
    if !fits_int32(len) || i >= len as u32 {
        return Flow::Cold;
    }
    let data = crate::external_ref::ExternalRef::<u8>::from_word(rd(c, layout::VIEW_DATA as usize))
        .get()
        .cast_mut();
    if data.is_null() {
        return Flow::Cold;
    }
    let t = kind().wrapping_sub(kinds::INT8_VIEW.get());
    if !view::store_at(data, i as usize, t, v) {
        return Flow::Cold;
    }
    #[cfg(test)]
    FIXED_VIEW_HITS.with(|c| c.set(c.get() + 1));
    record_as_cold(s, view::VIEW_BITS | profile::keyed::view_code(t))
}

#[cfg(test)]
thread_local! {
    /// Tests: the stores of [`set_fixed_view`].
    pub(crate) static FIXED_VIEW_HITS: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

// ---- the elements of an array literal (LITERAL-STORE) ------------------------------------------
//
// ```text
// [x, 1, y]   CreateArrayLiteral     a new Array: 1 in its place, a hole for each computed element
//             StaInArrayLiteral      the hole of `x` ─► `x`       (one for each computed element)
// ```
//
// The site makes the array in the elements kind that its earlier arrays reached (`literal_site.rs`),
// so the usual store finds a hole inside the capacity, and a kind that takes the value.

/// The first step of the `StaInArrayLiteral` cold body: `a[k] = v` for a missing element of the Array
/// `a`, in place and with the record of the cold path ([`grow_lean`]). True: done. False: nothing
/// changed, and the cold body goes on: a present element, no room, a value that the elements kind does
/// not take, a prototype, a level (`Object.freeze`), a barrier that has to log. Out of line, for the
/// registers of the cold handler, so it makes its own state (a `&mut St` that escapes ends the sibling
/// call, H15). Not a GC point.
#[inline(never)]
pub(crate) fn literal_element(
    cx: &mut Cx,
    at: (*const u8, *mut u64),
    a: u64,
    k: u64,
    v: u64,
    s: FSlot,
) -> bool {
    if !fits_int32(k) || !kinds::is_array(a) {
        return false;
    }
    // A negative index is past every capacity.
    let i = k as u32;
    let Some(e) = elements_with(a, i) else {
        return false;
    };
    if i < rd(known_cell(a), object::arr::LENGTH) as u32 {
        let word = object::raw_get(e, elems::DATA + 8 * i as usize);
        // SAFETY: `e` is live (crate invariant).
        let values = unsafe { e.header() }.kind() == kinds::ELEMENTS.get();
        if word != if values { HOLE } else { delems::HOLE } {
            return false;
        }
    }
    let ((pc, fp), acc, next) = (at, v, at.0);
    let st = &mut St {
        cx,
        pc,
        fp,
        acc,
        next,
    };
    let Flow::Record(r) = grow_lean::<true>(st, a, i, v, s) else {
        return false;
    };
    if profile::records_at(st.fp) {
        profile::record(st, r);
    }
    #[cfg(test)]
    LITERAL_HITS.with(|c| c.set(c.get() + 1));
    true
}

#[cfg(test)]
thread_local! {
    /// Tests: the stores of [`literal_element`].
    pub(crate) static LITERAL_HITS: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

use crate::ic::known_cell;
use crate::interp::keepcall::{TAG_SHIFT, host_fires, is_cell, opaque, put, rt_late, tag_bits};

/// The first step of the `SetKeyedProperty` cold body: [`set_whole`] for a store that
/// [`fast_set`] left. True if it stored, with its record done; false: the cold body goes on. Only
/// an int32 key on an Array with room for the element or on a view can hit there, so any other
/// store (a string key, a plain object, an append that allocates) pays these tests and no call.
#[inline(always)]
pub(crate) fn cold_front(st: &mut St<'_>, o: u64, k: u64, v: u64, s: FSlot) -> bool {
    if !fits_int32(k) {
        return false;
    }
    let kind = kinds::cell_kind(o);
    let can_hit = if kind == kinds::ARRAY.get() {
        elements_with(o, k as u32).is_some()
    } else {
        kinds::is_view_kind(kind)
    };
    can_hit && front_hit(st.cx, (st.pc, st.fp), o, k, v, s)
}

/// [`set_whole`] and its record for [`cold_front`]. Out of line, for the registers of the cold
/// handler; so it makes its own state (a `&mut St` that escapes ends the sibling call, H15).
#[inline(never)]
fn front_hit(cx: &mut Cx, at: (*const u8, *mut u64), o: u64, k: u64, v: u64, s: FSlot) -> bool {
    let ((pc, fp), acc, next) = (at, v, at.0);
    let st = &mut St {
        cx,
        pc,
        fp,
        acc,
        next,
    };
    #[cfg(test)]
    FRONT_RUNS.with(|c| c.set(c.get() + 1));
    match set_whole(st, o, k, v, s) {
        Flow::Next => true,
        Flow::Record(r) => {
            if profile::records_at(st.fp) {
                profile::record(st, r);
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: how often the cold body ran [`set_whole`].
    pub(crate) static FRONT_RUNS: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

// ---- a name key and a character (KEYED-NAME) ----------------------------------------------------
// At the file end: no line above moves.

/// `o[k]` for the object `o` with a fast shape and a kind with no hooks, and the atom `k`, whose case
/// `h` in the stub cache ([`private::name_case`]) is no own data property: the handler cell of a
/// prototype or of a missing name, or none. With none: the `length` or the element of an Array, the
/// answer of the property storage as `property::stored_get` gives it, or the generic operation where the
/// storage does not tell. One lookup for each object of the chain, as the generic walk does. A value
/// from an object with a fast shape gets a case for the next load, when it is its turn
/// (`stub_cache::turn`). GC point.
#[inline(never)]
fn get_name(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, k: u64, h: u64) -> u64 {
    let rt = cx.rt();
    if let Some(v) = private::chain_name_hit(rt, o, k, h) {
        return v;
    }
    if object::is_array(o)
        && let Some(v) = crate::property::array_own(rt, o, k)
    {
        return v;
    }
    let data = |a: i32| a & object::attr::ACCESSOR == 0;
    let hit = if let Some(own) = private::learn_name(rt, o, k) {
        own
    } else {
        let above = crate::property::stored_get_above(rt, o, k);
        if let Some((v, a)) = above
            && data(a)
            && crate::stub_cache::takes_chain_name(rt)
        {
            return learn_chain(cx, fp, pc, o, k, v);
        }
        above
    };
    match hit {
        Some((v, a)) if data(a) => v,
        Some((pair, _)) => run_getter(cx, fp, pc, o, pair),
        None => slow::prop(cx, fp, pc, PropOp::GetKeyed, o, k, UNDEFINED),
    }
}

/// `o[k]` for the object `o` in dictionary mode, whose kind has no hooks, and the atom `k`. GC point.
#[inline(never)]
fn get_dictionary_name(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, k: u64) -> u64 {
    match crate::property::stored_get(cx.rt(), o, k) {
        Some((v, a)) if a & object::attr::ACCESSOR == 0 => v,
        Some((pair, _)) => run_getter(cx, fp, pc, o, pair),
        // The `length` of an Array, an element.
        None => slow::prop(cx, fp, pc, PropOp::GetKeyed, o, k, UNDEFINED),
    }
}

/// The result of the getter of the ACCESSOR_PAIR `pair` for the object `o`, or 0 with a pending
/// exception. GC point (it runs JS).
#[inline(never)]
fn run_getter(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, pair: u64) -> u64 {
    crate::native::no_call_mark(cx);
    cx.rt().enter(fp, pc);
    crate::accessor::call_getter(cx, pair, o).unwrap_or(0)
}

/// [`private::learn_chain_name`] after the load `o[k]` gave `v`, which it gives back. Out of line: 1
/// of 32 misses gets here. GC point: `v` lives in a Rust local (conservative scan).
#[cold]
#[inline(never)]
fn learn_chain(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, k: u64, v: u64) -> u64 {
    crate::native::no_call_mark(cx);
    let rt = cx.rt();
    rt.enter(fp, pc);
    private::learn_chain_name(rt, o, k);
    v
}

/// `s[k]` for a string `s` that is one piece and an int32 index below its length, if the character
/// has its atom already. Any values. No allocation: not a GC point.
#[inline(always)]
fn char_of(rt: &Runtime, s: u64, k: u64) -> Option<u64> {
    if k & NUMBER_TAG != NUMBER_TAG {
        return None;
    }
    // A negative index is above every length.
    match crate::string::seq_read(s, int32_of(k) as u32) {
        crate::string::SeqRead::Unit(u) => {
            let a = rt.single_char(u8::try_from(u).ok()?);
            (a != UNDEFINED).then_some(a)
        }
        _ => None,
    }
}

// ---- a missing element, for the steps of T1 code (`t1_step`) -------------------------------------
// At the file end: no line above moves.

/// True if `o[k]` of the Array `o` is `undefined` because no object has the element: `k` is an int32 `>= 0`,
/// the dense store of `o` has no such element (a hole, or past `length`), and no object above `o` has an index
/// key (the tests of `property::find_index`). Not a GC point; runs no JS.
#[inline(always)]
pub(crate) fn missing_element(rt: &Runtime, o: u64, k: u64) -> bool {
    debug_assert!(kinds::is_array(o));
    if k & NUMBER_TAG != NUMBER_TAG {
        return false;
    }
    let Ok(i) = u32::try_from(int32_of(k)) else {
        return false;
    };
    // The cell of a DICTIONARY array has no dense part: its elements are not looked at here.
    if object::array_get(o, i).is_some() || elements::kind_of(o) == elements::kind::DICTIONARY {
        return false;
    }
    if !shape::proto_index_keys(rt) {
        return true;
    }
    let p = object::proto_of(o);
    p == crate::frame::NULL || shape::read_ends_at(rt, p)
}

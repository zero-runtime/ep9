//! The own properties of a plain object in one pass over its storage (OWN-WALK): `Object.keys`,
//! `values`, `entries`, `getOwnPropertyNames`, `getOwnPropertySymbols` and `assign`.
//!
//! ```text
//!  spec    ownKeys = o.[[OwnPropertyKeys]](); per key: [[GetOwnProperty]], Get
//!  here    list    for i in 0..count: key, attributes and value of property i
//!          keys    the list of the keys of a shape is kept from the second time on (`Ready::keys`)
//!          assign  the fields that the keys of the source go to are kept for a pair of shapes
//!                  (`Ready::assigns`): the next assign copies the values
//! ```
//!
//! The guards ([`source`], read before the first step):
//!
//! | Guard | Why |
//! |---|---|
//! | the kind OBJECT with no element, or an Array with a dense store and no other key | no hook answers its keys (a proxy, a String wrapper, a function with a lazy `prototype`, a namespace), and an index key comes first in the order |
//! | in dictionary mode: no key that is an index | as above (a fast shape has none, OM-10) |
//! | no accessor and no lazy value among the enumerable keys (`values`, `entries`) | Get of a data property runs no JS |
//!
//! The storage lists the string and symbol keys in creation order. All but `assign` then run no JS, so
//! the object cannot change in the loop.
//! `assign` calls `[[Set]]` on the target, which can run JS that changes the source: the loop
//! reads the shape again before each key, and goes on with the spec steps for the keys that are
//! left when it is another one (the list of keys is that of the first shape: `[[OwnPropertyKeys]]`
//! ran before the first Set).
//!
//! A kept pair of shapes ([`remember`]) says: each key of the source is an enumerable data property with a
//! string key; the target has it as a writable data property, or it has no such key and no object of its
//! prototype chain has one, up to the next structural change of a prototype. So no Set runs JS or fails.
//!
//! One interrupt budget unit per own key, as the spec loops. (The leaf forms take short lists only, and
//! none if the units would need a poll.) With the human fast paths off no guard holds.

use ep9_heap::gc_state;
use ep9_value::{JsResult, ShapeId, Word0};

use super::dense::{copy_of, new_array_of, pair_of};
use super::ready::{self, MOST_ASSIGNED};
use super::{Cx, JsArray, JsKey, JsObject, Local};
use crate::frame::{HOLE, NULL, UNDEFINED, int32_bits};
use crate::key::{self, Probe};
use crate::object::{attr, elems, obj};
use crate::runtime::Runtime;
use crate::{call, elements, interp, kinds, object, property, props, shape, shape_cache, symbol};

/// Bytes of an ARRAY cell with no in-object fields.
const ARRAY_SIZE: usize = obj::FIXED + 8 * object::arr::FIXED;
/// Word0 of a new ELEMENTS cell.
const ELEMS_WORD0: u64 = Word0::pack(ShapeId::new(0), gc_state::WHITE, kinds::ELEMENTS.get(), 0);
/// Most elements for single-bump TLAB array creation (`keys`, `names`, `values`).
const MAX_TLAB_LEN: usize = 256;
/// Most pairs for single-bump TLAB `Object.entries` creation.
const MAX_TLAB_PAIRS: usize = 100;
const _: () = assert!(elems::DATA + 8 * MAX_TLAB_LEN + ARRAY_SIZE <= 1 << 13);
const _: () = assert!(
    elems::DATA
        + 8 * MAX_TLAB_PAIRS
        + MAX_TLAB_PAIRS * (elems::DATA + 16 + ARRAY_SIZE)
        + ARRAY_SIZE
        <= 1 << 13
);

/// Word0 of a new ARRAY cell of the live shape `shape` (0 in-object fields).
#[inline(always)]
fn array_word0(rt: &Runtime, shape: u64) -> u64 {
    Word0::pack(
        rt.heap.shape_id_of(object::cell(shape)),
        gc_state::WHITE,
        kinds::ARRAY.get(),
        0,
    )
}

/// An empty Array of the current realm from the TLAB, or `None` when the TLAB has no room.
#[inline(always)]
fn tlab_empty_array(rt: &Runtime) -> Option<u64> {
    let shape = ready::of(rt).array_shape(rt, elements::kind::PACKED_INT32);
    // SAFETY: `ARRAY_SIZE` is the exact size of a 0-field ARRAY cell and `shape` is live.
    let a = unsafe { rt.heap.alloc_in_tlab(ARRAY_SIZE, array_word0(rt, shape)) }?;
    object::init(a, object::arr::LENGTH, int32_bits(0));
    Some(a.to_value().to_bits())
}

/// Copies a kept key Array `kept` (whose non-empty elements kind is known to be `PACKED_ELEMENTS`,
/// e.g. from `Ready::keys`, `Ready::plain_keys`, or `Ready::index_list`) into a new Array of the
/// current realm in one TLAB bump, skipping `elements::kind_of(kept)` + `storage()` dispatch.
#[inline(always)]
fn tlab_copy_packed_keys(rt: &Runtime, kept: u64) -> Option<u64> {
    let len = object::array_len(kept) as usize;
    if len == 0 {
        return tlab_empty_array(rt);
    }
    if len > MAX_TLAB_LEN {
        return None;
    }
    debug_assert_eq!(elements::kind_of(kept), elements::kind::PACKED_ELEMENTS);
    let shape = ready::of(rt).array_shape(rt, elements::kind::PACKED_ELEMENTS);
    let src_e = object::rd(object::cell(kept), obj::ELEMENTS);
    if src_e == UNDEFINED {
        return None;
    }
    let e_size = elems::DATA + 8 * len;
    // SAFETY: `e_size + ARRAY_SIZE <= 1 << 13`; no other allocation happens while `room` is live.
    let mut room = unsafe { rt.heap.room_in_tlab(e_size + ARRAY_SIZE) }?;
    // SAFETY: `e_size` is the exact size of an `ELEMENTS` cell of capacity `len`, written below.
    let e = unsafe { room.cell(e_size, ELEMS_WORD0) };
    object::init(e, elems::CAPACITY, int32_bits(len as i32));
    let src_c = object::cell(src_e);
    if len <= 8 {
        for i in 0..len {
            object::init(
                e,
                elems::DATA + 8 * i,
                object::rd(src_c, elems::DATA + 8 * i),
            );
        }
    } else {
        // SAFETY: `src_c` is a live `ELEMENTS` cell with at least `len` elements; `e` is newly bumped.
        unsafe {
            core::ptr::copy_nonoverlapping(
                src_c.field::<u64>(elems::DATA),
                e.field::<u64>(elems::DATA),
                len,
            );
        }
    }
    // SAFETY: `ARRAY_SIZE` is the exact size of a 0-field `ARRAY` cell with live `shape`.
    let a = unsafe { room.cell(ARRAY_SIZE, array_word0(rt, shape)) };
    object::init(a, object::arr::LENGTH, int32_bits(len as i32));
    object::init(a, obj::ELEMENTS, e.to_value().to_bits());
    Some(a.to_value().to_bits())
}

/// Copies the kept key Array `kept` into a new Array of the current realm, via TLAB when possible.
#[inline(always)]
fn copy_keys(rt: &Runtime, kept: u64) -> u64 {
    tlab_copy_packed_keys(rt, kept).unwrap_or_else(|| copy_of(rt, kept))
}

/// Allocates a packed Values-backed Array of `n` elements produced by `value(i)` in one TLAB bump.
#[inline(always)]
fn tlab_values(rt: &Runtime, need: u8, n: usize, value: impl Fn(usize) -> u64) -> Option<u64> {
    if n == 0 {
        return tlab_empty_array(rt);
    }
    if n > MAX_TLAB_LEN || elements::storage(need) != Some(elements::Storage::Values) {
        return None;
    }
    // Look up the current realm's array shape before acquiring `TlabRoom` (may GC on first use).
    let shape = ready::of(rt).array_shape(rt, need);
    let e_size = elems::DATA + 8 * n;
    // SAFETY: `e_size + ARRAY_SIZE <= 1 << 13`; `value` reads fields only and never allocates.
    let mut room = unsafe { rt.heap.room_in_tlab(e_size + ARRAY_SIZE) }?;
    // SAFETY: exact size of an `ELEMENTS` cell of capacity `n`.
    let e = unsafe { room.cell(e_size, ELEMS_WORD0) };
    object::init(e, elems::CAPACITY, int32_bits(n as i32));
    for i in 0..n {
        object::init(e, elems::DATA + 8 * i, value(i));
    }
    // SAFETY: exact size of a 0-field `ARRAY` cell with live `shape`.
    let a = unsafe { room.cell(ARRAY_SIZE, array_word0(rt, shape)) };
    object::init(a, object::arr::LENGTH, int32_bits(n as i32));
    object::init(a, obj::ELEMENTS, e.to_value().to_bits());
    Some(a.to_value().to_bits())
}

/// Allocates `[[key(0), value(0)], ...]` (`n` entries, each `PACKED_ELEMENTS` with a string key)
/// in one TLAB bump, avoiding 2n+2 separate allocations and barriers.
#[inline(always)]
fn tlab_pairs(
    rt: &Runtime,
    n: usize,
    key: impl Fn(usize) -> u64,
    value: impl Fn(usize) -> u64,
) -> Option<u64> {
    if n == 0 {
        return tlab_empty_array(rt);
    }
    if n > MAX_TLAB_PAIRS {
        return None;
    }
    // Look up the current realm's array shape before acquiring `TlabRoom` (may GC on first use).
    let shape = ready::of(rt).array_shape(rt, elements::kind::PACKED_ELEMENTS);
    let outer_e_size = elems::DATA + 8 * n;
    const PAIR_E_SIZE: usize = elems::DATA + 16;
    let total = outer_e_size + n * (PAIR_E_SIZE + ARRAY_SIZE) + ARRAY_SIZE;
    // SAFETY: `total <= 1 << 13`; `key` and `value` only read existing cells and never allocate.
    let mut room = unsafe { rt.heap.room_in_tlab(total) }?;
    let arr_w0 = array_word0(rt, shape);
    // SAFETY: exact size of outer `ELEMENTS` cell of capacity `n`.
    let outer_e = unsafe { room.cell(outer_e_size, ELEMS_WORD0) };
    object::init(outer_e, elems::CAPACITY, int32_bits(n as i32));
    for i in 0..n {
        // SAFETY: exact size of a 2-element `ELEMENTS` cell.
        let pe = unsafe { room.cell(PAIR_E_SIZE, ELEMS_WORD0) };
        object::init(pe, elems::CAPACITY, int32_bits(2));
        object::init(pe, elems::DATA, key(i));
        object::init(pe, elems::DATA + 8, value(i));
        // SAFETY: exact size of a 0-field `ARRAY` cell with live `shape`.
        let pa = unsafe { room.cell(ARRAY_SIZE, arr_w0) };
        object::init(pa, object::arr::LENGTH, int32_bits(2));
        object::init(pa, obj::ELEMENTS, pe.to_value().to_bits());
        object::init(outer_e, elems::DATA + 8 * i, pa.to_value().to_bits());
    }
    // SAFETY: exact size of outer 0-field `ARRAY` cell.
    let outer_a = unsafe { room.cell(ARRAY_SIZE, arr_w0) };
    object::init(outer_a, object::arr::LENGTH, int32_bits(n as i32));
    object::init(outer_a, obj::ELEMENTS, outer_e.to_value().to_bits());
    Some(outer_a.to_value().to_bits())
}

/// The kind of EnumerableOwnProperties (§7.3.23): what each own enumerable string key gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnKind {
    /// key: the keys.
    Keys,
    /// value: the values.
    Values,
    /// key+value: a new Array `[key, value]` for each key.
    Entries,
}

/// What [`list`] gives: an [`OwnKind`], or the keys of one type.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Keys,
    Values,
    Entries,
    /// All string keys, not only the enumerable ones: GetOwnPropertyKeys(O, string) (§20.1.2.11.1).
    Names,
    /// All symbol keys: GetOwnPropertyKeys(O, symbol).
    Symbols,
}

/// Where [`source`] finds the own keys of an object.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Keys {
    /// A fast shape.
    Shape(u64),
    /// The table of an object in dictionary mode.
    Table,
    /// The indices of a dense Array.
    Indices,
}

/// Where the keys of `o` are and how many of them the list of `part` looks at, if the guards of the module docs
/// hold but the last two. For an Array these are the places of its store below `length`: past the store there
/// is no element, and a long `length` costs nothing. Not a GC point.
#[inline(always)]
fn source(rt: &Runtime, o: u64, part: Part) -> Option<(Keys, usize)> {
    if !call::human_fast_paths(rt) {
        return None;
    }
    let kind = kinds::cell_kind(o);
    if kind == kinds::ARRAY.get() {
        // (the names of an Array have `length` too: the spec steps)
        if part == Part::Names
            || elements::kind_of(o) >= elements::kind::DICTIONARY
            || props::own_count(o) != 0
        {
            return None;
        }
        let n = match part {
            // (a symbol is a named key)
            Part::Symbols => 0,
            _ => store_len(o),
        };
        return Some((Keys::Indices, n));
    }
    if kind != kinds::OBJECT.get() || object::may_have_elements(o) {
        return None;
    }
    let s = shape::shape_of(o);
    if shape::is_dictionary(s) {
        return Some((Keys::Table, props::own_count(o)));
    }
    Some((Keys::Shape(s), shape::count(s)))
}

/// The places of the dense store of the Array `a` that are below its `length`. Not a GC point.
#[inline(always)]
fn store_len(a: u64) -> usize {
    let e = object::rd(object::cell(a), obj::ELEMENTS);
    if e == UNDEFINED {
        return 0;
    }
    let capacity = object::rd_i32(object::cell(e), elems::CAPACITY) as usize;
    capacity.min(object::array_len(a) as usize)
}

/// The list of `kind` for the object `o` with its `n` keys at `from` ([`source`]), as a new Array; `None` if a
/// guard fails. GC point: `o` lives in a Rust local (CSS). Runs no JS.
fn list(rt: &Runtime, o: u64, (from, n): (Keys, usize), kind: Part) -> Option<u64> {
    let s = match (from, kind) {
        (Keys::Indices, _) => return Some(list_of_array(rt, o, n as u32, kind)),
        (Keys::Shape(s), Part::Keys) => return Some(keys_of_shape(rt, s, n)),
        (Keys::Shape(s), _) => Some(s),
        (Keys::Table, _) => None,
    };
    if let Some(s) = s
        && let Some(keys) = plain_keys(rt, s, n)
    {
        return Some(match kind {
            // (each key is an enumerable one with a text)
            Part::Names => copy_keys(rt, keys),
            Part::Symbols => tlab_empty_array(rt).unwrap_or_else(|| object::new_array(rt, 0)),
            _ => return list_of_fields(rt, o, s, keys, kind),
        });
    }
    // (a loop of its own for the values: the kind is known in it)
    match kind {
        Part::Values => walk(rt, o, s, n, Part::Values),
        _ => walk(rt, o, s, n, kind),
    }
}

/// [`list`] of the enumerable string keys of the fast shape `s` with `n` properties. GC point.
fn keys_of_shape(rt: &Runtime, s: u64, n: usize) -> u64 {
    let ready = ready::of(rt);
    if let Some(kept) = ready.keys(s) {
        return copy_keys(rt, kept);
    }
    let listed = |i: usize| {
        let (k, d) = shape::entry_at(s, i);
        (d.attrs() & attr::ENUMERABLE != 0 && !kinds::is_symbol(k)).then_some(k)
    };
    let count = (0..n).filter(|&i| listed(i).is_some()).count() as u32;
    let need = if count == 0 {
        elements::kind::PACKED_INT32
    } else {
        elements::kind::PACKED_ELEMENTS
    };
    // GC point: `s` lives in a Rust local (CSS).
    let a = new_array_of(rt, need, count, (0..n).filter_map(listed));
    if ready.keep_keys(s, a) {
        // (`a` is kept: the caller gets another one)
        return copy_keys(rt, a);
    }
    a
}

/// [`list`] in one pass over the `n` properties of `o`, of the fast shape `s` or in dictionary mode. GC point.
#[inline(always)]
fn walk(rt: &Runtime, o: u64, s: Option<u64>, n: usize, kind: Part) -> Option<u64> {
    let values = matches!(kind, Part::Values | Part::Entries);
    // Property `i`: its key if it is in the list, its value (HOLE for one that Get makes, or an accessor).
    let at = |i: usize| {
        let (k, v, attrs) = match s {
            Some(s) => {
                let (k, d) = shape::entry_at(s, i);
                let v = match kind {
                    Part::Values | Part::Entries => props::field_get(o, s, usize::from(d.field())),
                    _ => UNDEFINED,
                };
                (k, v, d.attrs())
            }
            None => props::own_entry(o, i),
        };
        let listed = match kind {
            Part::Names => !kinds::is_symbol(k),
            Part::Symbols => kinds::is_symbol(k) && !symbol::is_private(k),
            _ => attrs & attr::ENUMERABLE != 0 && !kinds::is_symbol(k),
        };
        let v = if attrs & attr::ACCESSOR != 0 { HOLE } else { v };
        (k, v, listed)
    };
    let (mut count, mut need) = (0, elements::kind::PACKED_INT32);
    for i in 0..n {
        let (k, v, listed) = at(i);
        if s.is_none() && !kinds::is_symbol(k) && key::array_index_of(k).is_some() {
            return None;
        }
        if listed {
            if values && v == HOLE {
                return None;
            }
            need = elements::join(need, elements::value_kind(if values { v } else { k }));
            count += 1;
        }
    }
    // GC points below: `o` and `s` live in Rust locals (CSS). No JS runs, so `o` keeps its keys and values.
    let listed = (0..n).filter_map(|i| {
        let (k, v, listed) = at(i);
        listed.then_some((k, v))
    });
    if kind == Part::Entries {
        return Some(pairs(rt, count, listed));
    }
    let words = listed.map(|(k, v)| if values { v } else { k });
    Some(array_of(rt, need, count, words))
}

/// `Ready::plain_keys` of the shape `s` with `n` properties: made at the second list of the shape. GC point.
#[inline]
fn plain_keys(rt: &Runtime, s: u64, n: usize) -> Option<u64> {
    let ready = ready::of(rt);
    if let Some(keys) = ready.plain_keys(s) {
        return Some(keys);
    }
    if ready.keys(s).is_some() || !ready.keys_came(s) {
        return None;
    }
    keys_of_shape(rt, s, n);
    ready.plain_keys(s)
}

/// Allocates a packed Values-backed Array of `n` in-object fields of `src_obj` (`obj::FIXED + 8 * i`)
/// in one TLAB bump, avoiding closure/branch overhead on the hot plain-object path.
#[inline(always)]
fn tlab_values_in_object(
    rt: &Runtime,
    need: u8,
    src_obj: ep9_heap::CellPtr,
    n: usize,
) -> Option<u64> {
    if n == 0 {
        return tlab_empty_array(rt);
    }
    if n > MAX_TLAB_LEN || elements::storage(need) != Some(elements::Storage::Values) {
        return None;
    }
    let shape = ready::of(rt).array_shape(rt, need);
    let e_size = elems::DATA + 8 * n;
    // SAFETY: `e_size + ARRAY_SIZE <= 1 << 13`; no allocation happens while `room` is live.
    let mut room = unsafe { rt.heap.room_in_tlab(e_size + ARRAY_SIZE) }?;
    // SAFETY: exact size of an `ELEMENTS` cell of capacity `n`.
    let e = unsafe { room.cell(e_size, ELEMS_WORD0) };
    object::init(e, elems::CAPACITY, int32_bits(n as i32));
    for i in 0..n {
        object::init(
            e,
            elems::DATA + 8 * i,
            object::rd(src_obj, obj::FIXED + 8 * i),
        );
    }
    // SAFETY: exact size of a 0-field `ARRAY` cell with live `shape`.
    let a = unsafe { room.cell(ARRAY_SIZE, array_word0(rt, shape)) };
    object::init(a, object::arr::LENGTH, int32_bits(n as i32));
    object::init(a, obj::ELEMENTS, e.to_value().to_bits());
    Some(a.to_value().to_bits())
}

/// Allocates `[[key_cell[i], src_obj.field[i]], ...]` (`n` entries, all fields in-object of a
/// plain `OBJECT`) in one TLAB bump with zero per-field branches.
#[inline(always)]
fn tlab_pairs_in_object(
    rt: &Runtime,
    src_obj: ep9_heap::CellPtr,
    key_cell: ep9_heap::CellPtr,
    n: usize,
) -> Option<u64> {
    if n == 0 {
        return tlab_empty_array(rt);
    }
    if n > MAX_TLAB_PAIRS {
        return None;
    }
    let shape = ready::of(rt).array_shape(rt, elements::kind::PACKED_ELEMENTS);
    let outer_e_size = elems::DATA + 8 * n;
    const PAIR_E_SIZE: usize = elems::DATA + 16;
    let total = outer_e_size + n * (PAIR_E_SIZE + ARRAY_SIZE) + ARRAY_SIZE;
    // SAFETY: `total <= 1 << 13`; no allocation happens while `room` is live.
    let mut room = unsafe { rt.heap.room_in_tlab(total) }?;
    let arr_w0 = array_word0(rt, shape);
    // SAFETY: exact size of outer `ELEMENTS` cell of capacity `n`.
    let outer_e = unsafe { room.cell(outer_e_size, ELEMS_WORD0) };
    object::init(outer_e, elems::CAPACITY, int32_bits(n as i32));
    for i in 0..n {
        // SAFETY: exact size of a 2-element `ELEMENTS` cell.
        let pe = unsafe { room.cell(PAIR_E_SIZE, ELEMS_WORD0) };
        object::init(pe, elems::CAPACITY, int32_bits(2));
        object::init(pe, elems::DATA, object::rd(key_cell, elems::DATA + 8 * i));
        object::init(pe, elems::DATA + 8, object::rd(src_obj, obj::FIXED + 8 * i));
        // SAFETY: exact size of a 0-field `ARRAY` cell with live `shape`.
        let pa = unsafe { room.cell(ARRAY_SIZE, arr_w0) };
        object::init(pa, object::arr::LENGTH, int32_bits(2));
        object::init(pa, obj::ELEMENTS, pe.to_value().to_bits());
        object::init(outer_e, elems::DATA + 8 * i, pa.to_value().to_bits());
    }
    // SAFETY: exact size of outer 0-field `ARRAY` cell.
    let outer_a = unsafe { room.cell(ARRAY_SIZE, arr_w0) };
    object::init(outer_a, object::arr::LENGTH, int32_bits(n as i32));
    object::init(outer_a, obj::ELEMENTS, outer_e.to_value().to_bits());
    Some(outer_a.to_value().to_bits())
}

/// Allocates `[[key_cell[i], vals[i]], ...]` in one TLAB bump from pre-loaded values (no second
/// read of the source object).
#[inline(always)]
fn tlab_pairs_slice(rt: &Runtime, key_cell: ep9_heap::CellPtr, vals: &[u64]) -> Option<u64> {
    let n = vals.len();
    if n == 0 {
        return tlab_empty_array(rt);
    }
    if n > MAX_TLAB_PAIRS {
        return None;
    }
    let shape = ready::of(rt).array_shape(rt, elements::kind::PACKED_ELEMENTS);
    let outer_e_size = elems::DATA + 8 * n;
    const PAIR_E_SIZE: usize = elems::DATA + 16;
    let total = outer_e_size + n * (PAIR_E_SIZE + ARRAY_SIZE) + ARRAY_SIZE;
    // SAFETY: `total <= 1 << 13`; no allocation happens while `room` is live.
    let mut room = unsafe { rt.heap.room_in_tlab(total) }?;
    let arr_w0 = array_word0(rt, shape);
    // SAFETY: exact size of outer `ELEMENTS` cell of capacity `n`.
    let outer_e = unsafe { room.cell(outer_e_size, ELEMS_WORD0) };
    object::init(outer_e, elems::CAPACITY, int32_bits(n as i32));
    for (i, &v) in vals.iter().enumerate() {
        // SAFETY: exact size of a 2-element `ELEMENTS` cell.
        let pe = unsafe { room.cell(PAIR_E_SIZE, ELEMS_WORD0) };
        object::init(pe, elems::CAPACITY, int32_bits(2));
        object::init(pe, elems::DATA, object::rd(key_cell, elems::DATA + 8 * i));
        object::init(pe, elems::DATA + 8, v);
        // SAFETY: exact size of a 0-field `ARRAY` cell with live `shape`.
        let pa = unsafe { room.cell(ARRAY_SIZE, arr_w0) };
        object::init(pa, object::arr::LENGTH, int32_bits(2));
        object::init(pa, obj::ELEMENTS, pe.to_value().to_bits());
        object::init(outer_e, elems::DATA + 8 * i, pa.to_value().to_bits());
    }
    // SAFETY: exact size of outer 0-field `ARRAY` cell.
    let outer_a = unsafe { room.cell(ARRAY_SIZE, arr_w0) };
    object::init(outer_a, object::arr::LENGTH, int32_bits(n as i32));
    object::init(outer_a, obj::ELEMENTS, outer_e.to_value().to_bits());
    Some(outer_a.to_value().to_bits())
}

/// The values (or the entries) of `o` with the shape `s` whose [`Ready::plain_keys`] are `keys`; `None` if a
/// value is a lazy one. GC point: `o`, `s` and `keys` live in Rust locals (CSS).
///
/// [`Ready::plain_keys`]: ready::Ready::plain_keys
fn list_of_fields(rt: &Runtime, o: u64, s: u64, keys: u64, kind: Part) -> Option<u64> {
    let n = shape::count(s);
    if n == 0 {
        return Some(tlab_empty_array(rt).unwrap_or_else(|| object::new_array(rt, 0)));
    }
    let c = object::cell(o);
    let cap = usize::from(shape::capacity(s));
    if n <= cap {
        debug_assert_eq!(props::field_place(s, 0), (false, obj::FIXED));
        if kind == Part::Entries {
            debug_assert!(
                object::array_len(keys) as usize == n
                    && elements::kind_of(keys) == elements::kind::PACKED_ELEMENTS
            );
            let key_cell = object::cell(object::rd(object::cell(keys), obj::ELEMENTS));
            if n <= 4 {
                let mut vals = [UNDEFINED; 4];
                for (i, dst) in vals[..n].iter_mut().enumerate() {
                    let v = object::rd(c, obj::FIXED + 8 * i);
                    if v == HOLE {
                        return None;
                    }
                    *dst = v;
                }
                if let Some(r) = tlab_pairs_slice(rt, key_cell, &vals[..n]) {
                    return Some(r);
                }
                let r = pairs(
                    rt,
                    n as u32,
                    (0..n).map(|i| (object::rd(key_cell, elems::DATA + 8 * i), vals[i])),
                );
                core::hint::black_box((o, keys));
                return Some(r);
            }
            for i in 0..n {
                if object::rd(c, obj::FIXED + 8 * i) == HOLE {
                    return None;
                }
            }
            if let Some(r) = tlab_pairs_in_object(rt, c, key_cell, n) {
                return Some(r);
            }
            let r = pairs(
                rt,
                n as u32,
                (0..n).map(|i| {
                    (
                        object::rd(key_cell, elems::DATA + 8 * i),
                        object::rd(c, obj::FIXED + 8 * i),
                    )
                }),
            );
            core::hint::black_box((o, keys));
            return Some(r);
        }
        const TAG: u64 = ep9_value::encoding::NUMBER_TAG;
        let (mut all, mut other, mut lazy) = (TAG, false, false);
        for i in 0..n {
            let v = object::rd(c, obj::FIXED + 8 * i);
            all &= v;
            other |= v & TAG == 0;
            lazy |= v == HOLE;
        }
        if lazy {
            return None;
        }
        let need = if all == TAG {
            elements::kind::PACKED_INT32
        } else if other {
            elements::kind::PACKED_ELEMENTS
        } else {
            elements::kind::PACKED_DOUBLE
        };
        if let Some(r) = tlab_values_in_object(rt, need, c, n) {
            return Some(r);
        }
        let r = array_of(
            rt,
            need,
            n as u32,
            (0..n).map(|i| object::rd(c, obj::FIXED + 8 * i)),
        );
        core::hint::black_box(o);
        return Some(r);
    }
    let inside = cap;
    let at = if inside > 0 { obj::FIXED } else { 0 };
    let (slots, sl_at) = (
        object::cell(object::rd(c, obj::SLOTS)),
        props::field_place(s, inside).1,
    );
    let field = |i: usize| {
        if i < inside {
            object::rd(c, at + 8 * i)
        } else {
            object::rd(slots, sl_at + 8 * (i - inside))
        }
    };
    if kind == Part::Entries {
        if (0..n).any(|i| field(i) == HOLE) {
            return None;
        }
        debug_assert!(
            object::array_len(keys) as usize == n
                && elements::kind_of(keys) == elements::kind::PACKED_ELEMENTS
        );
        let key_cell = object::cell(object::rd(object::cell(keys), obj::ELEMENTS));
        let key = |i: usize| object::rd(key_cell, elems::DATA + 8 * i);
        // One TLAB bump for the outer array and all `[key, value]` pairs when they fit.
        if let Some(r) = tlab_pairs(rt, n, key, field) {
            return Some(r);
        }
        // GC points inside `pairs`: `o`, `s` and `keys` stay rooted in this frame (CSS); the heap is non-moving.
        let r = pairs(rt, n as u32, (0..n).map(|i| (key(i), field(i))));
        core::hint::black_box((o, keys));
        return Some(r);
    }
    // The bits of `NUMBER_TAG`: all of them in an int32, some of them in a double, none in any other value (as
    // `Cx::array_of_entries`). So one pass with no jump per value gives the kind of all.
    const TAG: u64 = ep9_value::encoding::NUMBER_TAG;
    let (mut all, mut other, mut lazy) = (TAG, false, false);
    for i in 0..n {
        let v = field(i);
        all &= v;
        other |= v & TAG == 0;
        lazy |= v == HOLE;
    }
    if lazy {
        return None;
    }
    let need = if all == TAG {
        elements::kind::PACKED_INT32
    } else if other {
        elements::kind::PACKED_ELEMENTS
    } else {
        elements::kind::PACKED_DOUBLE
    };
    if let Some(r) = tlab_values(rt, need, n, field) {
        return Some(r);
    }
    let r = array_of(rt, need, n as u32, (0..n).map(field));
    core::hint::black_box(o);
    Some(r)
}

/// A new Array of the `count` elements `words`, of the elements kind `need`. GC point, as [`new_array_of`].
fn array_of(rt: &Runtime, need: u8, count: u32, words: impl Iterator<Item = u64>) -> u64 {
    if elements::storage(need) == Some(elements::Storage::Values) {
        return new_array_of(rt, need, count, words);
    }
    let a = object::new_array(rt, count as usize);
    for (at, v) in (0..count).zip(words) {
        object::array_set(rt, a, at, v);
    }
    a
}

/// A new Array of a new Array `[key, value]` for each of the `count` items of `listed`. GC point: what
/// `listed` reads lives in the caller's frame.
fn pairs(rt: &Runtime, count: u32, listed: impl Iterator<Item = (u64, u64)>) -> u64 {
    if count == 0 {
        return object::new_array(rt, 0);
    }
    let a = new_array_of(
        rt,
        elements::kind::PACKED_ELEMENTS,
        count,
        (0..count).map(|_| UNDEFINED),
    );
    // The store of a new Array with a dense kind, and the shape of each pair, which is that of `a`.
    let (store, s) = (
        object::rd(object::cell(a), obj::ELEMENTS),
        shape::shape_of(a),
    );
    for (at, (k, v)) in (0..count as usize).zip(listed) {
        // GC point: `a` lives in this frame, and it keeps `s`.
        let pair = pair_of(rt, s, k, v);
        object::wr(&rt.heap, object::cell(store), elems::DATA + 8 * at, pair);
    }
    core::hint::black_box(a)
}

/// [`list`] for the dense Array `o` with no named property, whose elements are below `n`. GC point.
fn list_of_array(rt: &Runtime, o: u64, n: u32, kind: Part) -> u64 {
    let there = || (0..n).filter_map(|i| object::array_get(o, i).map(|v| (i, v)));
    let count = there().count() as u32;
    let key = |i: u32| key::number_key(rt, f64::from(i));
    match kind {
        Part::Keys => {
            if count == n
                && let Some(kept) = ready::of(rt).index_list(rt, n)
            {
                return copy_keys(rt, kept);
            }
            let a = object::new_array(rt, count as usize);
            for (at, (i, _)) in (0..count).zip(there()) {
                object::array_set(rt, a, at, key(i));
            }
            a
        }
        Part::Values => {
            let need = elements::kind_of(o) & !elements::kind::HOLEY_BIT;
            array_of(rt, need, count, there().map(|(_, v)| v))
        }
        Part::Entries => pairs(rt, count, there().map(|(i, v)| (key(i), v))),
        // (`source` lists no name of an Array)
        Part::Symbols | Part::Names => object::new_array(rt, 0),
    }
}

/// The most own keys that a leaf form takes: it has no poll.
const SHORT: usize = 64;

/// [`Cx::own_enumerable`] for the leaf forms: `None` also for a long list, and if a poll is due. GC point.
#[inline(always)]
pub(crate) fn short_list(cx: &mut interp::Cx, o: u64, kind: Part) -> Option<u64> {
    let rt = cx.rt();
    if call::human_fast_paths(rt)
        && kinds::cell_kind(o) == kinds::OBJECT.get()
        && !object::may_have_elements(o)
    {
        let s = shape::shape_of(o);
        if !shape::is_dictionary(s) {
            let n = shape::count(s);
            if n > SHORT || cx.budget <= n as i64 {
                return None;
            }
            let ready = ready::of(rt);
            let r = match kind {
                Part::Keys => match ready.keys(s) {
                    Some(kept) => copy_keys(rt, kept),
                    None => keys_of_shape(rt, s, n),
                },
                Part::Names => match ready.plain_keys(s) {
                    Some(kept) => copy_keys(rt, kept),
                    None => list(rt, o, (Keys::Shape(s), n), Part::Names)?,
                },
                Part::Symbols => match ready.plain_keys(s) {
                    Some(_) => tlab_empty_array(rt).unwrap_or_else(|| object::new_array(rt, 0)),
                    None => list(rt, o, (Keys::Shape(s), n), Part::Symbols)?,
                },
                Part::Values | Part::Entries => match ready.plain_keys(s) {
                    Some(keys) => list_of_fields(rt, o, s, keys, kind)?,
                    None => list(rt, o, (Keys::Shape(s), n), kind)?,
                },
            };
            cx.budget -= n as i64;
            return Some(r);
        }
    }
    let from = source(rt, o, kind).filter(|&(_, n)| n <= SHORT && cx.budget > n as i64)?;
    let r = list(rt, o, from, kind)?;
    cx.budget -= from.1 as i64;
    Some(r)
}

/// [`assign_from_kept`] with its interrupt units, one per key; true also for a plain source with no key. False also
/// if a poll is due.
#[inline(always)]
pub(crate) fn assign_short(cx: &mut interp::Cx, to: u64, from: u64) -> bool {
    let rt = cx.rt();
    if !call::human_fast_paths(rt) {
        return false;
    }
    let object = kinds::OBJECT.get();
    if kinds::cell_kind(from) != object {
        return false;
    }
    let s = shape::shape_of(from);
    if kinds::cell_kind(to) == object {
        let t = shape::shape_of(to);
        if let Some((end, places)) = ready::of(rt).assigns(rt, s, t) {
            // A hit in `ready.assigns` already guarantees `!is_dictionary(s)`, `1 <= n <= MOST_ASSIGNED`,
            // and `!is_prototype_object(to)` (`remember` requires `UNIQUE == 0` on `t`).
            debug_assert!(!shape::is_dictionary(s) && !shape::is_prototype_object(to));
            let n = shape::count(s);
            if cx.budget <= n as i64 || !assign_from_kept(rt, (to, t), (from, s), n, end, places) {
                return false;
            }
            cx.budget -= n as i64;
            return true;
        }
    }
    // No key, so no step: no pair with this shape is ever kept.
    !shape::is_dictionary(s) && shape::count(s) == 0 && !object::may_have_elements(from)
}

/// Fast path for [`assign_short`]: when `to` is empty (`have == 0`) and all fields of both `from`
/// and `end` live in-object, there is no GC point and `to != from` (`n > 0`), so fields copy
/// directly without a stack buffer. Otherwise delegates to [`assign_places`].
#[inline(always)]
fn assign_from_kept(
    rt: &Runtime,
    (to, t): (u64, u64),
    (from, s): (u64, u64),
    n: usize,
    end: u64,
    places: [u8; MOST_ASSIGNED],
) -> bool {
    if object::may_have_elements(from) {
        return false;
    }
    let have = shape::count(t);
    if have == 0
        && n <= usize::from(shape::capacity(s))
        && shape::count(end) <= usize::from(shape::capacity(end))
    {
        debug_assert_ne!(to, from);
        let fc = object::cell(from);
        let tc = object::cell(to);
        if s == end {
            if n <= 4 {
                const TAG: u64 = ep9_value::encoding::NUMBER_TAG;
                let mut vals = [UNDEFINED; 4];
                let mut all_i32 = TAG;
                for (i, dst) in vals[..n].iter_mut().enumerate() {
                    let v = object::rd(fc, obj::FIXED + 8 * i);
                    all_i32 &= v;
                    *dst = v;
                }
                if all_i32 == TAG {
                    // Every value is an int32: neither HOLE nor a heap cell (E1: no write barrier).
                    for (i, &v) in vals[..n].iter().enumerate() {
                        debug_assert_eq!(usize::from(places[i]), i);
                        debug_assert!(crate::field_rep::fits(shape::details_at(end, i).rep(), v));
                        object::init(tc, obj::FIXED + 8 * i, v);
                    }
                } else {
                    if vals[..n].contains(&HOLE) {
                        return false;
                    }
                    for (i, &v) in vals[..n].iter().enumerate() {
                        debug_assert_eq!(usize::from(places[i]), i);
                        debug_assert!(crate::field_rep::fits(shape::details_at(end, i).rep(), v));
                        object::wr(&rt.heap, tc, obj::FIXED + 8 * i, v);
                    }
                }
            } else {
                for i in 0..n {
                    if object::rd(fc, obj::FIXED + 8 * i) == HOLE {
                        return false;
                    }
                }
                for (i, &p) in places[..n].iter().enumerate() {
                    let v = object::rd(fc, obj::FIXED + 8 * i);
                    debug_assert_eq!(usize::from(p), i);
                    debug_assert!(crate::field_rep::fits(shape::details_at(end, i).rep(), v));
                    object::wr(&rt.heap, tc, obj::FIXED + 8 * i, v);
                }
            }
        } else {
            for i in 0..n {
                if object::rd(fc, obj::FIXED + 8 * i) == HOLE {
                    return false;
                }
            }
            for (i, &f) in places[..n].iter().enumerate() {
                let f = usize::from(f);
                let v = object::rd(fc, obj::FIXED + 8 * i);
                debug_assert_eq!(props::field_place(end, f), (false, obj::FIXED + 8 * f));
                crate::field_rep::on_init_store(rt, end, f, v);
                object::wr(&rt.heap, tc, obj::FIXED + 8 * f, v);
            }
        }
        shape::install(rt, to, end);
        return true;
    }
    assign_places(rt, (to, t), (from, s), end, places)
}

/// [`assign_from_kept`] fallback from `from` with the shape `s` to `to` with the shape `t`, for the kept `end` and `places`.
#[inline(never)]
fn assign_places(
    rt: &Runtime,
    (to, t): (u64, u64),
    (from, s): (u64, u64),
    end: u64,
    places: [u8; MOST_ASSIGNED],
) -> bool {
    let (n, have) = (shape::count(s), shape::count(t));
    let mut values = [UNDEFINED; MOST_ASSIGNED];
    for (i, v) in values[..n].iter_mut().enumerate() {
        *v = props::field_get(from, s, i);
        if *v == HOLE {
            return false;
        }
    }
    if end != t {
        // GC point.
        props::reserve_field(rt, to, end, shape::count(end) - 1);
    }
    for (&f, &v) in places.iter().zip(&values[..n]) {
        let f = usize::from(f);
        if f < have {
            props::field_set(rt, to, t, f, v);
        } else {
            props::field_init(rt, to, end, f, v);
        }
    }
    if end != t {
        shape::install(rt, to, end);
    }
    true
}

/// The most objects of a prototype chain that [`remember`] looks at.
const CHAIN: usize = 8;

/// Keeps the pair of shapes `s` (the source) and `t` (the target) of an assign that gave the target the shape
/// `end`, if the module docs allow it. Not a GC point.
fn remember(rt: &Runtime, s: u64, t: u64, end: u64) {
    let ready = ready::of(rt);
    if !ready.assigned_before(rt, s, t) {
        return;
    }
    let fast = |x: u64| shape::flags(x) & (shape::flag::DICTIONARY | shape::flag::UNIQUE) == 0;
    let (n, have, all) = (shape::count(s), shape::count(t), shape::count(end));
    if !(1..=MOST_ASSIGNED).contains(&n) || !fast(s) || !fast(t) || !fast(end) {
        return;
    }
    // `end` is `t` with some properties added.
    let mut below = end;
    for _ in have..all {
        below = shape::parent(below);
        if below == UNDEFINED {
            return;
        }
    }
    if below != t || all > usize::from(u8::MAX) {
        return;
    }
    let mut places = [0; MOST_ASSIGNED];
    let mut new = 0;
    for (i, place) in places[..n].iter_mut().enumerate() {
        let (k, d) = shape::entry_at(s, i);
        if kinds::is_symbol(k) || d.attrs() & attr::ENUMERABLE == 0 || d.is_accessor() {
            return;
        }
        let Some(f) = shape_cache::lookup(rt, end, k, Probe::Bits) else {
            return;
        };
        if f.details.is_accessor() || f.details.attrs() & attr::WRITABLE == 0 {
            return;
        }
        *place = f.index as u8;
        if f.index < have {
            continue;
        }
        new += 1;
        let mut p = shape::proto(t);
        for _ in 0..CHAIN {
            if p == NULL {
                break;
            }
            if kinds::cell_kind(p) != kinds::OBJECT.get()
                || props::own_get_with(rt, p, k, Probe::Bits).is_some()
            {
                return;
            }
            p = object::proto_of(p);
        }
        if p != NULL {
            return;
        }
    }
    if new == all - have {
        ready.keep_assign(rt, (s, t), end, places);
    }
}

/// The shape of `o` if the guards of the module docs hold but the last one. Not a GC point.
fn plain_shape(rt: &Runtime, o: u64) -> Option<u64> {
    if !call::human_fast_paths(rt)
        || kinds::cell_kind(o) != kinds::OBJECT.get()
        || object::may_have_elements(o)
    {
        return None;
    }
    let s = shape::shape_of(o);
    (!shape::is_dictionary(s)).then_some(s)
}

/// The value of property `i` of the shape `s` of `o`, or `None` if Get of it may run JS (an
/// accessor) or makes its value first (a lazy key). Not a GC point.
#[inline(always)]
fn value_at(o: u64, s: u64, i: usize) -> Option<u64> {
    let d = shape::details_at(s, i);
    let v = props::field_get(o, s, usize::from(d.field()));
    (!d.is_accessor() && v != HOLE).then_some(v)
}

/// True if property `i` of the shape `s` is an enumerable one. Not a GC point.
#[inline(always)]
fn is_enumerable(s: u64, i: usize) -> bool {
    shape::details_at(s, i).attrs() & attr::ENUMERABLE != 0
}

impl<'s> Cx<'s> {
    /// CreateArrayFromList(EnumerableOwnProperties(`o`, `kind`)) (§7.3.23): `Object.keys`,
    /// `values` and `entries`, for a plain object or Array; `None` if a guard fails
    /// (the module docs): nothing ran. GC point; runs no JS. `Err` if the isolate must stop.
    pub fn own_enumerable(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        kind: OwnKind,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        let kind = match kind {
            OwnKind::Keys => Part::Keys,
            OwnKind::Values => Part::Values,
            OwnKind::Entries => Part::Entries,
        };
        self.own_part(o.into().bits(), kind)
    }

    /// CreateArrayFromList(GetOwnPropertyKeys(`o`, string or symbol)) (§20.1.2.11.1): all keys of the type, not
    /// only the enumerable ones; else as [`Cx::own_enumerable`].
    pub fn own_names(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        symbols: bool,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        let part = if symbols { Part::Symbols } else { Part::Names };
        self.own_part(o.into().bits(), part)
    }

    fn own_part(&mut self, o: u64, kind: Part) -> JsResult<Option<Local<'s, JsArray>>> {
        let Some(from) = source(self.rt(), o, kind) else {
            return Ok(None);
        };
        // The units first: a poll can change the object (H23), so its keys are looked at again.
        if self.own_units(from.1)? && source(self.rt(), o, kind) != Some(from) {
            return Ok(None);
        }
        Ok(list(self.rt(), o, from, kind).map(Self::local))
    }

    /// Steps 3.a.ii-3.a.iii of Object.assign (§20.1.2.1) for the source `from`: each own
    /// enumerable property goes to `to` by Set(`to`, key, value, true). False if a guard fails
    /// (the module docs): nothing ran, and the caller takes the steps. GC point; runs JS (a
    /// setter, a proxy target).
    pub fn assign_own(
        &mut self,
        to: impl Into<Local<'s, JsObject>>,
        from: impl Into<Local<'s, JsObject>>,
    ) -> JsResult<bool> {
        let (to, from) = (to.into().bits(), from.into().bits());
        let Some(s) = plain_shape(self.rt(), from) else {
            return Ok(false);
        };
        let n = shape::count(s);
        // (the values of a pair of shapes that came before: one unit per key)
        if assign_short(self.cx, to, from) {
            return Ok(true);
        }
        let t = shape::shape_of(to);
        // OrdinaryOwnPropertyKeys: the strings, then the symbols (a private name is no key).
        // GC points below: `to`, `from`, `s` and each key and value live in Rust locals (CSS).
        for symbols in [false, true] {
            let mut left = false;
            for i in 0..n {
                let k = shape::key_at(s, i);
                if kinds::is_symbol(k) != symbols {
                    left = true;
                    continue;
                }
                if symbols && symbol::is_private(k) {
                    continue;
                }
                self.poll_interrupt()?;
                let v = if shape::shape_of(from) == s {
                    if !is_enumerable(s, i) {
                        continue;
                    }
                    match value_at(from, s, i) {
                        Some(v) => v,
                        None => property::get(self.cx, from, k)?,
                    }
                } else {
                    // JS changed the source: [[GetOwnProperty]], then Get.
                    match property::get_own_property(self.cx, from, k)? {
                        Some(d) if d.enumerable == Some(true) => property::get(self.cx, from, k)?,
                        _ => continue,
                    }
                };
                property::set(self.cx, to, k, v, true)?;
            }
            if !left {
                break;
            }
        }
        let rt = self.rt();
        if n <= MOST_ASSIGNED
            && kinds::cell_kind(to) == kinds::OBJECT.get()
            && !shape::is_prototype_object(to)
        {
            remember(rt, s, t, shape::shape_of(to));
        }
        Ok(true)
    }

    /// CreateDataPropertyOrThrow(`o`, `key`, `v`) (§7.3.7). For a plain object that has no such key it is an
    /// add with no descriptor: its shape says that it is extensible, and a `key` that is no index
    /// goes to no hook. GC point; runs JS only for a proxy.
    pub fn put_own(
        &mut self,
        o: Local<'s, JsObject>,
        key: Local<'s, JsKey>,
        v: Local<'s>,
    ) -> JsResult<()> {
        let (rt, b, k) = (self.rt(), o.bits(), key.bits());
        if kinds::cell_kind(b) == kinds::OBJECT.get()
            && shape::refit::takes_adds(shape::shape_of(b))
            && key::probe(k) == Probe::Bits
            && key::array_index_of(k).is_none()
            && props::own_get_with(rt, b, k, Probe::Bits).is_none()
        {
            // GC point: the three live in Rust locals (CSS).
            props::own_add(rt, b, k, v.bits(), attr::DEFAULT);
            return Ok(());
        }
        self.create_data_property_or_throw(o, key, v)
    }

    /// Takes the interrupt budget units of a loop over `n` keys that runs no JS. True if one of
    /// them polled.
    #[inline(always)]
    fn own_units(&mut self, n: usize) -> JsResult<bool> {
        if self.cx.budget > n as i64 {
            self.cx.budget -= n as i64;
            return Ok(false);
        }
        for _ in 0..n {
            self.poll_interrupt()?;
        }
        Ok(true)
    }
}

// ---- SetIntegrityLevel in one step (OBJECTS-FAST) ----------------------------------------------

impl<'s> Cx<'s> {
    /// SetIntegrityLevel(`o`, sealed, or frozen if `frozen`) (§7.3.15) of an ordinary object or a
    /// function in one step. `Ok(false)`: nothing ran, and the caller takes the steps of the spec. One
    /// interrupt budget unit per own key, as those steps. GC point; runs no JS. `Err` if the isolate
    /// must stop.
    pub fn set_own_integrity(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        frozen: bool,
    ) -> JsResult<bool> {
        let o = o.into().bits();
        let rt = self.rt();
        if !call::human_fast_paths(rt) {
            return Ok(false);
        }
        let k = kinds::cell_kind(o);
        if k == kinds::OBJECT.get() && !object::has_elements_cell(o) {
            let s = shape::shape_of(o);
            const PLAIN_EXT: i32 =
                shape::flag::DICTIONARY | shape::flag::UNIQUE | shape::flag::EXTENSIBLE;
            if shape::flags(s) & PLAIN_EXT == shape::flag::EXTENSIBLE {
                let n = shape::count(s);
                if self.cx.budget > n as i64 {
                    self.cx.budget -= n as i64;
                    if let Some(done) = props::refit::fast_lock_object(rt, o, s, n, frozen) {
                        return Ok(done);
                    }
                    return Ok(props::refit::set_integrity_slow(rt, o, frozen));
                }
                self.own_units(n)?;
                return Ok(props::refit::set_integrity(self.rt(), o, frozen));
            }
        }
        if crate::exotic::is_hooked(k) {
            return Ok(false);
        }
        self.own_units(props::own_count(o))?;
        Ok(props::refit::set_integrity(self.rt(), o, frozen))
    }
}

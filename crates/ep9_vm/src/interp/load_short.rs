//! The array element of T0 (`GetKeyedProperty`) in fewer steps: [`element`].

use super::tag::Tag;
use crate::frame::{HOLE, UNDEFINED};
use crate::ic::known_cell;
use crate::kinds::{ARRAY, ELEMENTS, ELEMENTS_DOUBLE};
use crate::object::{self, arr, delems, elems, obj, rd};

/// Element `i` of `o`, both Values, if `o` is an Array and `i` an int32 index of a present element:
/// `object::array_get`. Reads only.
#[inline(always)]
pub(crate) fn element(o: u64, i: u64) -> Option<u64> {
    let k = Tag::new();
    // Every int32 word is at or above the tag, and nothing else is.
    if i < k.0 || !k.is_cell(o) || k.kind(o) != ARRAY.get() {
        core::hint::cold_path();
        return None;
    }
    let (a, i) = (known_cell(o), i as u32);
    let e = rd(a, obj::ELEMENTS);
    // The low half: `object::array_len_dense`. The writers of `length` leave holes in the slots from
    // `length` on, but nothing checks that rule, so each reader of an element tests the length
    // (`object::array_get`, `keyed_ic`, the text of T1), and this one does too.
    if i >= rd(a, arr::LENGTH) as u32 || e == UNDEFINED {
        core::hint::cold_path();
        return None;
    }
    let e = known_cell(e);
    // The capacity is no negative int32, so a negative `i` is not below it.
    if i >= rd(e, elems::CAPACITY) as u32 {
        core::hint::cold_path();
        return None;
    }
    let at = elems::DATA + 8 * i as usize;
    let kind = k.kind(e.to_value().to_bits());
    if kind == ELEMENTS.get() {
        let v = rd(e, at);
        return (v != HOLE).then_some(v);
    }
    debug_assert_eq!(kind, ELEMENTS_DOUBLE.get());
    let bits = object::raw_get(e, at);
    if bits == delems::HOLE {
        core::hint::cold_path();
        return None;
    }
    Some(object::double_value(bits))
}

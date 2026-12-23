//! The front of a named store that its fast body leaves to the runtime (the cold body of the handler,
//! `ops::access_store`, and `slow::set_named_miss`), as [`super::front`] is for a named load: what the
//! case of the slot says, read before anything is saved.
//!
//! ```text
//!  slot of `o.name = v` ─► case of the shape of `o`
//!    SETTER, the chain as it was ─► StoreFront::Setter(s)    the setter runs, no lookup
//!    SLOW, `o` in dictionary mode ─► StoreFront::Dictionary  its table is asked
//!    anything else                ─► None                    the miss path
//! ```

use super::*;

/// The case of a named store that the front of `slow::set_named_miss` takes ([`store_front`]).
pub(crate) enum StoreFront {
    /// The setter to call on the receiver: a callable.
    Setter(u64),
    /// The receiver is in dictionary mode and its case is known: `props::dictionary_store`.
    Dictionary,
}

/// The case of the object `o` in slot `slot` of the vector of `fi` for the store `o.key = v`
/// (0x24 only), if it is one with nothing to record: a `SETTER` case that holds and has a setter
/// (as [`cold_setter`]), or `SLOW` for a dictionary-mode object that is no Array and whose hooks
/// answer no key (`exotic::is_hooked`). `None`: the miss path. No JS, no allocation: not a GC
/// point.
#[inline(always)]
pub(crate) fn store_front(
    rt: &Runtime,
    fi: &FunctionInfo,
    o: u64,
    slot: u32,
    key: u64,
) -> Option<StoreFront> {
    if !is_cell_bits(o) {
        return None;
    }
    let id = shape_id(o);
    if id == 0 {
        // A string, a symbol or a BigInt.
        return None;
    }
    let (k, value) = word_entry(fi, slot)?;
    let h = if k as u32 == id {
        value
    } else if k == HOLE && is_cell_bits(value) {
        poly_case(value, id)?
    } else {
        return None;
    };
    if is_i32(h) {
        let k = kind::cell_kind(o);
        let stored = h == SLOW
            && shape::is_dictionary(shape::shape_of(o))
            && k != kind::ARRAY.get()
            && !crate::exotic::is_hooked(k);
        return stored.then_some(StoreFront::Dictionary);
    }
    let c = known_cell(h);
    if rd_i32(c, hc::KIND) != hk::SETTER {
        return None;
    }
    // [`cached_pair`]: the receiver has the pair, or the holder while the chain is as it was.
    let holder = if rd(c, hc::CELL) == int32_bits(0) {
        o
    } else {
        if !chain_valid(c) {
            return None;
        }
        match rd(c, hc::REF) {
            UNDEFINED => return None,
            holder => holder,
        }
    };
    let loc = rd_i32(c, hc::LOCATION);
    let at = match loc & smi::KIND_MASK {
        smi::FIELD_IN_OBJECT => known_cell(holder),
        smi::FIELD_OUT_OF_LINE => known_cell(rd(known_cell(holder), obj::SLOTS)),
        _ => return None,
    };
    let pair = rd(at, (loc >> smi::SHIFT) as usize);
    debug_assert_eq!(cached_pair(rt, o, c, key), Some(pair));
    #[cfg(not(debug_assertions))]
    let _ = (rt, key);
    // A pair with no setter: the store fails, in the miss path.
    match crate::accessor::setter_of(known_cell(pair)) {
        UNDEFINED => None,
        s => cold_hit(Some(StoreFront::Setter(s))),
    }
}

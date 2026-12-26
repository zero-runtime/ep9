//! The front of a named store that its fast body leaves to the runtime (the cold body of the handler,
//! `ops::access_store`, and `slow::set_named_miss`), as [`super::front`] is for a named load: what the
//! case of the slot says, read before anything is saved. And the same for the getter of a named load in
//! its handler (`ops::access_load`).
//!
//! ```text
//!  slot of `o.name = v` ─► case of the shape of `o`
//!    SETTER, the chain as it was ─► StoreFront::Setter(s)    the setter runs, no lookup
//!    SLOW, `o` in dictionary mode ─► StoreFront::Dictionary  its table is asked
//!    anything else                ─► None                    the miss path
//!  slot of `o.name` ─► case of the shape of `o`
//!    GETTER, the chain as it was ─► getter_front             the getter runs, no lookup
//!    anything else               ─► None                     `super::front`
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
    let h = case_of(word_entry(fi, slot)?, o)?;
    if is_i32(h) {
        let k = kind::cell_kind(o);
        let stored = h == SLOW
            && shape::is_dictionary(shape::shape_of(o))
            && k != kind::ARRAY.get()
            && !crate::exotic::is_hooked(k);
        return stored.then_some(StoreFront::Dictionary);
    }
    let pair = pair_of(rt, o, known_cell(h), hk::SETTER, key)?;
    // A pair with no setter: the store fails, in the miss path.
    match crate::accessor::setter_of(known_cell(pair)) {
        UNDEFINED => None,
        s => cold_hit(Some(StoreFront::Setter(s))),
    }
}

/// The getter (undefined if the pair has none) of the `GETTER` case of the object `o` in slot `slot` of
/// the vector of `fi` for the load `o.key`, if the case holds: [`front`] for this one kind, in the
/// handler that gives the getter its frame. `None`: `front` has the answer. No JS, no allocation: not a
/// GC point. Out of line in debug builds: a debug handler has no tail call, so its frame stays on the
/// native stack.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn getter_front(
    rt: &Runtime,
    fi: &FunctionInfo,
    o: u64,
    slot: u32,
    key: u64,
) -> Option<u64> {
    // Only a handler cell or the cell of a poly slot can name a getter. The word of a dictionary-mode
    // object or a proxy (`SLOW`), of a megamorphic slot and of an empty one is no cell, so such a load
    // leaves here, before its receiver is read.
    let entry = word_entry(fi, slot)?;
    if !is_cell_bits(entry.1) {
        return None;
    }
    let h = case_of(entry, o)?;
    if is_i32(h) {
        return None;
    }
    let pair = pair_of(rt, o, known_cell(h), hk::GETTER, key)?;
    #[cfg(test)]
    GETTER_FRONT.with(|n| n.set(n.get() + 1));
    cold_hit(Some(crate::accessor::getter_of(known_cell(pair))))
}

/// For the case `h` of a site: its handler cell if it is a `GETTER` case (false) or a `SETTER` case (true).
/// `h` is the word that T1 text found for the ShapeId of the receiver in the slot of the site, or undefined.
#[inline(always)]
pub(crate) fn accessor_case(h: u64) -> Option<(CellPtr, bool)> {
    if !is_cell_bits(h) {
        return None;
    }
    let c = known_cell(h);
    match rd_i32(c, hc::KIND) {
        hk::GETTER => Some((c, false)),
        hk::SETTER => Some((c, true)),
        _ => None,
    }
}

/// The getter, or with `SET` the setter, that the case `c` of the shape of `o` names ([`accessor_case`]), if
/// the case holds. `key` gives the name of the site, for the debug cross-check only. The function is
/// undefined for a pair with none. `o` can be a string, whose prototype has the accessor. No JS, no
/// allocation: not a GC point.
#[inline(always)]
pub(crate) fn accessor_of<const SET: bool>(
    rt: &Runtime,
    c: CellPtr,
    o: u64,
    key: impl Fn() -> u64,
) -> Option<u64> {
    // The steps of [`pair_of`], with one read of each word.
    let valid = rd(c, hc::CELL);
    let holder = if valid == int32_bits(0) {
        o
    } else {
        let state = rd(known_cell(valid), validity::vf::STATE);
        if state as u32 != validity::VALID as u32 {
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
    debug_assert_eq!(
        pair_of(rt, o, c, if SET { hk::SETTER } else { hk::GETTER }, key()),
        Some(pair)
    );
    #[cfg(not(debug_assertions))]
    let _ = (rt, key);
    let p = known_cell(pair);
    Some(if SET {
        crate::accessor::setter_of(p)
    } else {
        crate::accessor::getter_of(p)
    })
}

/// The case (a handler word) of the shape of the object `o` in a slot with the words `(k, value)`: the
/// one of a mono slot or an entry of a poly one. A string, a symbol and a BigInt have none here.
#[inline(always)]
fn case_of((k, value): (u64, u64), o: u64) -> Option<u64> {
    if !is_cell_bits(o) {
        return None;
    }
    let id = shape_id(o);
    if id == 0 {
        return None;
    }
    if k as u32 == id {
        Some(value)
    } else if k == HOLE && is_cell_bits(value) {
        poly_case(value, id)
    } else {
        None
    }
}

/// The accessor pair of the handler `c`, if it is of the kind `case`: [`cached_pair`] with the words
/// read in place. The receiver has the pair, or the holder while the chain is as it was.
#[inline(always)]
fn pair_of(rt: &Runtime, o: u64, c: CellPtr, case: i32, key: u64) -> Option<u64> {
    if rd_i32(c, hc::KIND) != case {
        return None;
    }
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
    Some(pair)
}

#[cfg(test)]
thread_local! {
    /// Tests: the cases that [`getter_front`] found on this thread. Without it `front` gives the same
    /// answer, so no result shows it.
    pub(crate) static GETTER_FRONT: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

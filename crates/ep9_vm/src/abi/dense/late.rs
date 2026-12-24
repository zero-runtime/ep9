//! The result of `map` and `filter`: the elements go into a cell of their own while the callbacks
//! run, and the Array is made at the end, with its last shape.
//!
//! ```text
//!  Cx::late_array(room)               nothing is made yet
//!  Cx::put_late(&mut r, k, v)         CreateDataPropertyOrThrow(A, k, v), k from low to high
//!    a cell with room for k             one store; `r` notes the kind and the end
//!    no room                            a cell of twice the room
//!    the first element is a double      a cell of raw f64 words, as a DOUBLE Array has it
//!    then a value that is no Number     a cell of Values again
//!    a far index                        the Array is made now (`put_element`)
//!  Cx::end_late_array(r, len)         the Array with the `length` len
//! ```
//!
//! It is the A of ArraySpeciesCreate only where that is a new %Array% with nothing to see
//! (`Cx::array_species_is_intrinsic`): JS gets A when the builtin returns, so nobody can tell
//! whether it was there before.

use super::*;
use crate::elements::kind as ek;

/// The elements of a result (the module docs). Stack-only (H20 R2): it holds a `Local`.
#[derive(Debug)]
pub struct LateArray<'s> {
    /// The ELEMENTS cell, with holes from `end` on; undefined: none yet. With `is_array`: the
    /// Array.
    at: Local<'s>,
    is_array: bool,
    /// The elements that a cell of Values has room for (else 0).
    room: u32,
    /// The elements that a cell of raw f64 words (ELEMENTS_DOUBLE) has room for (else 0): each
    /// element is a Number, and the first one was no int32.
    raw_room: u32,
    /// The room of the first cell.
    first: u32,
    /// One past the last element.
    end: u32,
    /// The elements kind that the elements need.
    kind: u8,
}

impl<'s> Cx<'s> {
    /// A result with no element yet. `room`: a guess of how many come (taken up to 2^16).
    pub fn late_array(&self, room: u64) -> LateArray<'s> {
        LateArray {
            at: Local::undefined(),
            is_array: false,
            room: 0,
            raw_room: 0,
            first: room.min(1 << 16) as u32,
            end: 0,
            kind: ek::PACKED_INT32,
        }
    }

    /// The element `v` of `r` at the index `k`, which is past each index before it. A RangeError
    /// at 2^32 - 1. GC point; runs no JS.
    #[inline(always)]
    pub fn put_late(&mut self, r: &mut LateArray<'s>, k: u64, v: Local<'s>) -> JsResult<()> {
        debug_assert!(k >= u64::from(r.end));
        let kind = elements::value_kind(v.bits());
        let (rt, at) = (self.rt(), elems::DATA + 8 * k as usize);
        if k < u64::from(r.room) {
            object::wr(&rt.heap, object::cell(r.at.bits()), at, v.bits());
        } else if k < u64::from(r.raw_room) && kind != ek::PACKED_ELEMENTS {
            let bits = object::double_bits(v.bits());
            object::raw_set(object::cell(r.at.bits()), at, bits);
        } else {
            return self.put_late_slow(r, k, v);
        }
        let k = k as u32;
        if k != r.end {
            r.kind |= ek::HOLEY_BIT;
        }
        r.kind = elements::join(r.kind, kind);
        r.end = k + 1;
        Ok(())
    }

    /// [`Cx::put_late`] when the cell has no place for `v`: no room, or the wrong form.
    #[inline(never)]
    fn put_late_slow(&mut self, r: &mut LateArray<'s>, k: u64, v: Local<'s>) -> JsResult<()> {
        let (doubles, room) = (r.raw_room > 0, r.room.max(r.raw_room));
        let limit = object::dense_limit(room, k != u64::from(r.end) || elements::is_holey(r.kind));
        let far = u64::from(room + elements::ARRAY_GAP).min(u64::from(limit));
        if r.is_array || k >= far {
            if !r.is_array {
                let a = self.array_of_late(r);
                r.at = a.into();
                (r.is_array, r.room, r.raw_room) = (true, 0, 0);
            }
            let a = r.at.as_array().expect("the Array of the result");
            return self.put_element(a, k, v, u64::from(r.first));
        }
        // GC point: `v` and the old cell live in Rust locals (CSS).
        let room = if k < u64::from(room) {
            room
        } else {
            let end = (k as u32 + 1).max(r.first.max(1));
            object::grown_capacity(room as usize, end as usize) as u32
        };
        let kind = elements::value_kind(v.bits());
        let doubles = if r.end == 0 {
            kind == ek::PACKED_DOUBLE
        } else {
            doubles && kind != ek::PACKED_ELEMENTS
        };
        self.move_late(r, room, doubles);
        self.put_late(r, k, v)
    }

    /// Moves the elements of `r` (which is no Array yet) to a new cell with room for `room`, of
    /// raw f64 words if `doubles` (then each element is a Number). Holes come after them. GC point:
    /// the old cell lives in the caller's frame (CSS).
    fn move_late(&self, r: &mut LateArray<'s>, room: u32, doubles: bool) {
        const _: () = assert!(elems::DATA == delems::DATA);
        let rt = self.rt();
        let at = |i: u32| elems::DATA + 8 * i as usize;
        let (n, raw) = (r.end.min(r.room.max(r.raw_room)), r.raw_room > 0);
        let c = if doubles {
            let c = elements::new_double_cell(rt, room as usize);
            // (with n = 0 there may be no old cell)
            let old = if n > 0 { object::cell(r.at.bits()) } else { c };
            for i in 0..n {
                if raw {
                    object::raw_set(c, at(i), object::raw_get(old, at(i)));
                } else {
                    // int32 values, then another Number.
                    let v = object::rd(old, at(i));
                    if v != HOLE {
                        object::raw_set(c, at(i), object::double_bits(v));
                    }
                }
            }
            c
        } else {
            let c = rt.alloc(kinds::ELEMENTS, at(room));
            let put = InitStores::new();
            put.init(c, elems::CAPACITY, int32_bits(room as i32));
            let old = if n > 0 { object::cell(r.at.bits()) } else { c };
            for i in 0..n {
                let v = if raw {
                    let bits = object::raw_get(old, at(i));
                    if bits == delems::HOLE {
                        HOLE
                    } else {
                        object::double_value(bits)
                    }
                } else {
                    object::rd(old, at(i))
                };
                put.init(c, at(i), v);
            }
            for i in n..room {
                put.init(c, at(i), HOLE);
            }
            c
        };
        r.at = Self::local(c.to_value().to_bits());
        (r.room, r.raw_room) = if doubles { (0, room) } else { (room, 0) };
    }

    /// The Array of the elements of `r`, with the `length` `len`: a valid length, not below an
    /// element. GC point; runs no JS.
    #[inline]
    pub fn end_late_array(&mut self, mut r: LateArray<'s>, len: u64) -> Local<'s, JsArray> {
        let holey = len != u64::from(r.end) || elements::is_holey(r.kind);
        let limit = object::dense_limit(r.room.max(r.raw_room), holey);
        if !r.is_array && len <= u64::from(limit) {
            if len != u64::from(r.end) {
                r.kind |= ek::HOLEY_BIT;
                r.end = len as u32;
            }
            return self.array_of_late(&mut r);
        }
        let a = if r.is_array {
            r.at.as_array().expect("the Array of the result")
        } else {
            self.array_of_late(&mut r)
        };
        if !self.array_length_is(a, len) {
            self.set_result_length(a, len);
        }
        a
    }

    /// A new Array of this realm with the cell of `r` (which is no Array yet), and `end` as its
    /// `length`. GC point.
    #[inline]
    fn array_of_late(&mut self, r: &mut LateArray<'s>) -> Local<'s, JsArray> {
        let doubles = elements::storage(r.kind) == Some(elements::Storage::Doubles);
        if doubles && r.room > 0 {
            self.move_late(r, r.room.min(r.end), true);
        }
        debug_assert!(if doubles {
            r.room == 0
        } else {
            r.raw_room == 0
        });
        let (rt, e) = (self.rt(), r.at.bits());
        // GC points: `e` and the shape live in Rust locals (CSS).
        let s = ready::of(rt).array_shape(rt, r.kind);
        let a = object::alloc_from_shape(rt, kinds::ARRAY, s);
        // E2: `a` is new, and no GC point follows.
        object::init(a, obj::ELEMENTS, e);
        object::init(a, object::arr::LENGTH, int32_bits(r.end as i32));
        call::fast_hit!(32);
        Self::local(a.to_value().to_bits())
    }
}

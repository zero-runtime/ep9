//! The computed elements of an array literal: the shared routine `Near::LiteralElement`, and `ToString` of a
//! string.
//!
//! ```text
//! [x, 1, y]   CreateArrayLiteral    a new Array: 1 in its place, a hole for each computed element
//!             StaInArrayLiteral     the hole of `x` ─► `x`
//!
//! LITERAL_ELEMENT   T0 = the Array, T1 = the index, acc = the value, T3 = the value half of the site
//!  the site          has the record of an index, of an Array, of a hole and of the elements kind, else miss
//!  the index         an int32 below the length and the capacity, else miss
//!  the old element   the hole, else miss
//!  the value         an int32; another one that the elements kind holds, with the barrier; else miss
//!
//! ToString          acc is a string: it stays; else `step1`
//! ```
//!
//! The store is the one of `ep9_vm::keyed_ic::literal_element` for a hole. The Array is one that no script has
//! seen: the front end has this instruction only for the Array that the literal just made. So it is
//! extensible, no prototype of another object, and its elements are writable.
//!
//! GC: no call and no poll. The store of a cell runs the write barrier test against the elements cell first; if it
//! has to log, it is a miss with nothing changed.

use ep9_masm::Label;

use super::Emitter;
use crate::ops::{Base, Cc, F, R};
use crate::request::Refusal;

impl Emitter<'_, '_> {
    /// The body of `Near::LiteralElement`.
    pub(super) fn literal_element_body(&mut self, _: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, n, s) = (l.values, l.heap, l.number, l.steps);
        let data = h.elements_data;
        let counts = i64::from(h.shape_counts);
        let [doubles, value, store] = [0; 3].map(|_| self.new_label());
        for bit in [s.index_bit, s.array_bit, s.hole_bit] {
            self.ops.jz_bit(R::T3, bit, miss)?;
        }
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.is_kind(R::T0, h.kind_off, h.kind_array, miss)?;
        self.ops.shape_of(R::T2, R::T0, l.shared.shape_cage)?;
        self.ops.ld(R::T2, Base::R(R::T2), counts)?;
        self.ops
            .bits32(R::T2, R::T2, h.shape_elements_kind_shift, 4)?;
        self.ops.add_imm(R::T2, s.kinds_shift)?;
        self.ops.kind_in(R::T2, R::T3, miss)?;
        // T3 = the counts word of the shape, for the elements kind below.
        self.ops.shape_of(R::T3, R::T0, l.shared.shape_cage)?;
        self.ops.ld(R::T3, Base::R(R::T3), counts)?;
        self.element_cell(R::T1, miss)?;
        self.ops
            .is_kind(R::T0, h.kind_off, h.kind_elements, doubles)?;
        self.ops.ld_elem(R::T2, R::T0, R::T1, data)?;
        self.ops.cmp_imm(R::T2, v.hole)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.is_int32(R::Acc, v.int32_tag, value)?;
        self.ops.bind(store)?;
        self.ops.st_elem(R::Acc, R::T0, R::T1, data)?;
        self.ops.near_ret(true)?;
        // Another value: the kind PACKED_ELEMENTS or HOLEY_ELEMENTS (bit 2 of the elements kind).
        self.ops.bind(value)?;
        self.ops
            .jz_bit(R::T3, h.shape_elements_kind_shift + 2, miss)?;
        self.ops.cmp_imm(R::Acc, v.hole)?;
        self.ops.jcc(Cc::Eq, miss)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, store)?;
        self.barrier(R::T0, miss)?;
        self.ops.jmp(store)?;
        self.ops.bind(doubles)?;
        self.ops
            .is_kind(R::T0, h.kind_off, h.kind_elements_double, miss)?;
        self.ops.ld_elem(R::T2, R::T0, R::T1, data)?;
        self.ops.cmp_imm(R::T2, h.double_hole)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.num_to_f(F::F0, R::Acc, n.double_offset, miss)?;
        self.ops
            .f_to_raw(R::T2, F::F0, n.nan.wrapping_sub(n.double_offset))?;
        Ok(self.ops.st_elem(R::T2, R::T0, R::T1, data)?)
    }
}

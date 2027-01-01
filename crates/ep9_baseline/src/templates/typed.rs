//! The keyed loads and stores that are no present element of an Array: the shared routines
//! [`Near::KeyAny`] and [`Near::StoreAny`], test for test the hits of `ep9_vm::keyed_ic::char_of` and of
//! `keyed_ic::grow_in_place`.
//!
//! ```text
//! KEY_ANY    T1 = the receiver, acc = the key, T3 = the value half of the site
//!  the site has the record of a symbol    the routine of the symbols (`templates/shared.rs`)
//!  the key is an int32       the site has the record of an index key and of a string, else miss
//!    a string                SEQ, or a flat CONS: the string of the 1 character from the root table, if it
//!                            is there; else miss
//!  another key               the site has the record of a name: the routine of the names, else miss
//!
//! STORE_ANY  T0 = the receiver, T1 = the key, acc = the value, T3 = the value half of the site
//!  the site has the record of a symbol    the routine of the private names
//!  the key is an int32       the site has the record of an index key, else miss
//!    an Array                an element that is not there: a hole, or the one at `length`. The site has the
//!                            record of the case and of the elements kind; the Array is extensible and no
//!                            prototype of another object; no object above it has an index key; the elements
//!                            cell has the room; the kind holds the value. Then the element, and the new length
//! ```
//!
//! The routines of the names take any key: an entry of the stub cache has its key in it, so another one finds
//! nothing and misses. So a private name, the usual symbol, goes there with 1 test.
//!
//! **A typed array is a miss.** Its element is behind a native word of its cell, and T1 text decodes no
//! native word of a heap cell (H25). So its load and its store are steps.
//!
//! **No feedback write (H38 R11).** T0 records the kind of the key and of the receiver, a set of bits, in
//! the value half of the site: with the bits there it writes nothing.
//!
//! GC: no call and no poll. A store of a cell runs the write barrier test against the elements cell first; if it
//! has to log, it is a miss with nothing changed.

use ep9_masm::Label;

use super::Emitter;
use super::shared::Near;
use crate::ops::{Base, Cc, F, R, Raw};
use crate::request::Refusal;

impl Emitter<'_, '_> {
    /// The body of [`Near::KeyAny`].
    pub(super) fn key_any_body(&mut self, done: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, s, k) = (l.values, l.steps, l.shared.stub);
        let [plain, other_key] = [0; 2].map(|_| self.new_label());
        self.ops.jz_bit(R::T3, k.symbol_bit, plain)?;
        let to = self.near(Near::KeyLoad { name: false });
        self.ops.jmp(to)?;
        self.ops.bind(plain)?;
        self.ops.is_int32(R::Acc, v.int32_tag, other_key)?;
        self.ops.jz_bit(R::T3, s.index_bit, miss)?;
        self.ops.is_cell(R::T1, v.not_cell_mask, miss)?;
        self.char_load(done, miss)?;

        self.ops.bind(other_key)?;
        self.ops.jz_bit(R::T3, k.name_bit, miss)?;
        let to = self.near(Near::KeyLoad { name: true });
        Ok(self.ops.jmp(to)?)
    }

    /// acc = the string of the character acc of the string T1 (a cell).
    fn char_load(&mut self, done: Label, miss: Label) -> Result<(), Refusal> {
        /// The kind ids of the strings with their code units in the cell (bytes, or 2 bytes each), and of
        /// the one that joins 2 strings, minus 1.
        const LATIN1: u32 = 0;
        const CONS: u32 = 2;
        let l = self.req.layout;
        let (v, h, s) = (l.values, l.heap, l.steps);
        let [flat, wide, unit] = [0; 3].map(|_| self.new_label());
        self.ops.jz_bit(R::T3, s.string_bit, miss)?;
        self.ops.ld_kind(R::T2, R::T1, h.kind_off, 1)?;
        self.ops.cmp32_imm(R::T2, CONS)?;
        self.ops.jcc(Cc::Lo, flat)?;
        self.ops.jcc(Cc::Ne, miss)?;
        // A flat CONS: the first part is the whole string, the second one is empty.
        let [first, second] = s.cons_parts;
        let length = l.length.string_length;
        self.ops.ld(R::T0, Base::R(R::T1), i64::from(second))?;
        self.ops.ld_len(R::T0, R::T0, length, v.int32_tag)?;
        self.ops.cmp32_imm(R::T0, 0)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld(R::T1, Base::R(R::T1), i64::from(first))?;
        self.ops.ld_kind(R::T2, R::T1, h.kind_off, 1)?;
        self.ops.cmp32_imm(R::T2, CONS)?;
        self.ops.jcc(Cc::Hs, miss)?;
        self.ops.bind(flat)?;
        self.ops.ld_len(R::T0, R::T1, length, v.int32_tag)?;
        self.ops.cmp(R::Acc, R::T0)?;
        self.ops.jcc(Cc::Hs, miss)?;
        self.ops.cmp32_imm(R::T2, LATIN1)?;
        self.ops.jcc(Cc::Ne, wide)?;
        self.ops
            .view_ld(Raw::U8, R::T0, R::T1, R::Acc, s.string_data, v.int32_tag)?;
        self.ops.bind(unit)?;
        self.ops.ld(R::T1, Base::Cx, i64::from(s.roots))?;
        self.ops.ld_elem(R::T1, R::T1, R::T0, s.chars)?;
        self.ops.cmp_imm(R::T1, v.undefined)?;
        self.ops.jcc(Cc::Eq, miss)?;
        self.ops.mov(R::Acc, R::T1)?;
        self.ops.jmp(done)?;
        self.ops.bind(wide)?;
        self.ops
            .view_ld(Raw::U16, R::T0, R::T1, R::Acc, s.string_data, v.int32_tag)?;
        self.ops.cmp32_imm(R::T0, 256)?;
        self.ops.jcc(Cc::Lo, unit)?;
        Ok(self.ops.jmp(miss)?)
    }

    /// The body of [`Near::StoreAny`].
    pub(super) fn store_any_body(&mut self, done: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, s, k) = (l.values, l.heap, l.steps, l.shared.stub);
        let plain = self.new_label();
        self.ops.jz_bit(R::T3, k.symbol_bit, plain)?;
        let to = self.near(Near::SymbolStore { define: false });
        self.ops.jmp(to)?;
        self.ops.bind(plain)?;
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        self.ops.jz_bit(R::T3, s.index_bit, miss)?;
        self.ops.is_kind(R::T0, h.kind_off, h.kind_array, miss)?;
        self.missing_element(done, miss)
    }

    /// Element T1 (an int32) of the Array T0 = acc, for an element that is not there: the tests of
    /// `ep9_vm::keyed_ic::grow_in_place`, with nothing changed on the way to `miss`.
    fn missing_element(&mut self, done: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, n, s, p) = (l.values, l.heap, l.number, l.steps, l.shared);
        let (at, data) = (|off: u32| i64::from(off), h.elements_data);
        let [
            past,
            known,
            value,
            number,
            fits,
            plain,
            doubles,
            length,
            clear,
        ] = [0; 9].map(|_| self.new_label());
        // The site has the record of the case, of an Array and of its elements kind.
        self.ops.jz_bit(R::T3, s.array_bit, miss)?;
        self.ops.ld(R::T2, Base::R(R::T0), at(h.array_length))?;
        self.ops.cmp(R::T1, R::T2)?;
        self.ops.jcc(Cc::Hs, past)?;
        self.ops.jz_bit(R::T3, s.hole_bit, miss)?;
        self.ops.bind(known)?;
        self.ops.shape_of(R::T2, R::T0, p.shape_cage)?;
        self.ops.ld(R::T2, Base::R(R::T2), at(h.shape_counts))?;
        self.ops
            .bits32(R::T2, R::T2, h.shape_elements_kind_shift, 4)?;
        self.ops.add_imm(R::T2, s.kinds_shift)?;
        self.ops.kind_in(R::T2, R::T3, miss)?;
        // An extensible Array that is no prototype.
        self.ops.shape_of(R::T3, R::T0, p.shape_cage)?;
        self.ops.ld(R::T2, Base::R(R::T3), at(p.shape_flags))?;
        self.ops.jz_bit(R::T2, s.extensible_bit, miss)?;
        let (byte, bit) = s.prototype;
        self.ops.ld_kind(R::T2, R::T0, byte, 0)?;
        self.ops.bits32(R::T2, R::T2, bit, 1)?;
        self.ops.jnz(R::T2, miss)?;
        // No object above the Array has an index key (`keyed_ic::no_index_above`): no prototype at all has one,
        // or the Array is right under the initial %Array.prototype% and neither it nor the initial
        // %Object.prototype% has one. The second case is the usual Array in a program where 1 Proxy or 1 object
        // with an element became a prototype.
        self.ops.ld(R::T2, Base::Cx, at(s.roots))?;
        self.ops.ld(R::T2, Base::R(R::T2), at(s.fuses))?;
        self.ops.is_cell(R::T2, v.not_cell_mask, miss)?;
        self.ops.ld(R::T2, Base::R(R::T2), at(s.no_elements))?;
        self.ops.cmp32_imm(R::T2, s.intact)?;
        self.ops.jcc(Cc::Eq, clear)?;
        self.ops
            .ld(R::T2, Base::R(R::T3), at(p.instance.shape_proto))?;
        self.ops.ld(R::T3, Base::Cx, at(s.roots))?;
        self.ops.ld(R::T3, Base::R(R::T3), at(s.array_prototype))?;
        self.ops.cmp(R::T2, R::T3)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld(R::T2, Base::Cx, at(s.roots))?;
        self.ops.ld(R::T2, Base::R(R::T2), at(s.fuses))?;
        self.ops.ld_kind(R::T2, R::T2, s.no_elements_initial, 0)?;
        self.ops.cmp32_imm(R::T2, s.intact)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.shape_of(R::T3, R::T0, p.shape_cage)?;
        self.ops.bind(clear)?;
        // The elements kind holds the value: each kind holds an int32.
        self.ops.ld(R::T3, Base::R(R::T3), at(h.shape_counts))?;
        self.ops.is_int32(R::Acc, v.int32_tag, value)?;
        self.ops.bind(fits)?;
        self.ops.ld(R::T3, Base::R(R::T0), at(h.array_elements))?;
        self.ops.cmp_imm(R::T3, v.undefined)?;
        self.ops.jcc(Cc::Eq, miss)?;
        // (The cell of the kind DICTIONARY has the capacity 0. No capacity is past the dense limit, which T0
        // tests on its own: `ep9_vm::object::grown_capacity`.)
        self.ops
            .ld(R::T2, Base::R(R::T3), at(h.elements_capacity))?;
        self.ops.cmp(R::T1, R::T2)?;
        self.ops.jcc(Cc::Hs, miss)?;
        self.ops
            .is_kind(R::T3, h.kind_off, h.kind_elements, doubles)?;
        self.ops.ld_elem(R::T2, R::T3, R::T1, data)?;
        self.ops.cmp_imm(R::T2, v.hole)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, plain)?;
        self.barrier(R::T3, miss)?;
        self.ops.bind(plain)?;
        self.ops.st_elem(R::Acc, R::T3, R::T1, data)?;
        self.ops.bind(length)?;
        self.ops.ld(R::T2, Base::R(R::T0), at(h.array_length))?;
        self.ops.cmp(R::T1, R::T2)?;
        self.ops.jcc(Cc::Lo, done)?;
        self.ops.add_imm(R::T1, 1)?;
        self.ops.st(R::T1, Base::R(R::T0), at(h.array_length))?;
        self.ops.jmp(done)?;

        // At the length: the element after the last one. Past it, the kind may change.
        self.ops.bind(past)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.jz_bit(R::T3, s.past_bit, miss)?;
        self.ops.jmp(known)?;

        self.ops.bind(value)?;
        let kind = h.shape_elements_kind_shift;
        self.ops.jz_bit(R::T3, kind + 2, number)?;
        self.ops.cmp_imm(R::Acc, v.hole)?;
        self.ops.jcc(Cc::Ne, fits)?;
        self.ops.jmp(miss)?;
        // INT32 takes no other value; DOUBLE takes a number.
        self.ops.bind(number)?;
        self.ops.jz_bit(R::T3, kind + 1, miss)?;
        self.ops.jmp(fits)?;

        self.ops.bind(doubles)?;
        self.ops
            .is_kind(R::T3, h.kind_off, h.kind_elements_double, miss)?;
        self.ops.ld_elem(R::T2, R::T3, R::T1, data)?;
        self.ops.cmp_imm(R::T2, h.double_hole)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.num_to_f(F::F0, R::Acc, n.double_offset, miss)?;
        self.ops
            .f_to_raw(R::T2, F::F0, n.nan.wrapping_sub(n.double_offset))?;
        self.ops.st_elem(R::T2, R::T3, R::T1, data)?;
        Ok(self.ops.jmp(length)?)
    }
}

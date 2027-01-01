//! The inline keyed load and store (T1 S6 head 2): a present element of an Array, test for test
//! the hit of `ep9_vm::interp::ops::get_keyed` and of `ep9_vm::keyed_ic::fast_set`.
//!
//! ```text
//! GetKeyedProperty object, slot (the key is the accumulator)
//!  the key              an int32, else the shared routine for a symbol or an atom
//!                       (`templates/typed.rs`)
//!  Cx.budget            at or below the window floor, else miss (in the window T0 records)
//!  T0 = the object      a cell of kind ARRAY; another cell: the same routine (a string)
//!  the key              below the length and below the capacity, else miss
//!  T0 = its elements    not undefined; a cell of kind ELEMENTS, else DOUBLES
//!  acc = element        the hole: miss
//!
//! SetKeyedProperty object, key, slot (the value is the accumulator)
//!  T0 = the object      a cell of kind ARRAY; another cell: the shared routine for a private name
//!                       (`templates/typed.rs`)
//!  IC word 2s (the key half)   its low 32 bits = the ShapeId of the object, else the shared
//!                       routine for the hole (a site with many shapes, `templates/shared.rs`)
//!  T1 = the key, then the same bounds and elements tests; an element that is not there: the shared routine
//!                       for it (the same file)
//!  the old element      the hole: that routine
//!  the value            an int32 (fits each Values kind, no barrier), else ELEMENTS_VALUE
//!  element = acc
//!
//! ELEMENTS_VALUE (a cold block): a non-int32 value stored into an ELEMENTS cell (in T0)
//!  IC word 2s           a Shape cell whose elements kind is PACKED_ELEMENTS or HOLEY_ELEMENTS
//!                       (bit 2 of elements kind = bit 30 of `Shape::counts`), else miss
//!  the value            not a cell -> store (elision E1); else barrier on T0 (the ELEMENTS cell!)
//!                       -> store
//!
//! DOUBLES (a cold block): a cell of kind ELEMENTS_DOUBLE (raw f64), else miss
//!  load   the raw hole: miss; acc = the Value of the double, as `Value::number`
//!  store  the old element as above; the value a number, else miss; element = its double, a NaN
//!         in its 1 form
//!
//!  miss = step1: the T0 body (other hits, the cold path, its record)
//! ```
//!
//! The length and the capacity are int32 Values and the key is one, so each bound is 1 unsigned
//! compare of the bits: a negative key is above every bound.
//!
//! **No feedback write (H38 R11).** T0 records a load hit of an Array only in the window, the
//! first units of a budget (H16-Q2); outside it a hit writes nothing. A store hit with the shape
//! in the key half writes nothing; the first store of a shape misses there, and T0 records it.
//! A frozen array never has its shape in the key half.
//!
//! **The store.** The base is the elements cell, never the data register (R15). A non-int32 cell
//! store runs the write barrier against the `ELEMENTS` backing cell (`R::T0`) before writing;
//! if the barrier fires it misses to `step1` before any store (rule I-2).
//!
//! GC: no call and no poll, so the cells in registers live from the frame slot to the load or
//! the store.

use ep9_bytecode::Instruction;
use ep9_masm::Label;

use super::shared::Near;
use super::{Cold, Emitter};
use crate::classes::Miss;
use crate::ops::{Base, Cc, F, R};
use crate::request::Refusal;

impl Emitter<'_, '_> {
    /// `GetKeyedProperty object, slot`.
    pub(super) fn keyed_load(&mut self, insn: &Instruction<'_>, miss: Miss) -> Result<(), Refusal> {
        let object = self.slot(insn.operand(0));
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.new_label();
        let other = match self.hint_word(insn)? {
            // Another key or another receiver: a string, a symbol or an atom. Then the
            // miss block, which the stub falls into.
            Some(value) => {
                let next = self.label(insn.next_offset())?;
                let word = Some((R::T3, value));
                self.near_stub(insn.offset, Some(object), word, Near::KeyAny, next, None)
            }
            None => miss,
        };
        self.miss_at(miss, entry, insn)?;
        self.ops
            .is_int32(R::Acc, self.req.layout.values.int32_tag, other)?;
        let doubles = self.doubles(insn, None, miss)?;
        self.element(Some(object), doubles, other, miss)
    }

    /// acc = element acc (an int32) of the Array in the frame slot `object`, or with none in T0: a
    /// present element of an elements cell with Values. Raw f64 elements go to `doubles`, another cell
    /// than an Array to `other` (with T0 = it).
    pub(super) fn element(
        &mut self,
        object: Option<i64>,
        doubles: Label,
        other: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h) = (l.values, l.heap);
        self.ops.ld(R::T1, Base::Cx, i64::from(l.cx_budget))?;
        self.ops.cmp_imm(R::T1, h.window_floor)?;
        self.ops.jcc(Cc::Gt, miss)?;
        if let Some(s) = object {
            self.ops.ld_slot(R::T0, s)?;
        }
        self.array(miss, other)?;
        self.element_cell(R::Acc, miss)?;
        self.ops
            .is_kind(R::T0, h.kind_off, h.kind_elements, doubles)?;
        self.ops.ld_elem(R::T1, R::T0, R::Acc, self.elements_at())?;
        self.ops.cmp_imm(R::T1, v.hole)?;
        self.ops.jcc(Cc::Eq, miss)?;
        self.ops.mov(R::Acc, R::T1)?;
        Ok(())
    }

    /// `SetKeyedProperty object, key, slot`.
    pub(super) fn keyed_store(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h) = (l.values, l.heap);
        let (object, key) = (self.slot(insn.operand(0)), self.slot(insn.operand(1)));
        let (word, _) = Self::ic_words(insn)?.ok_or(Refusal::Bytecode(insn.offset))?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.new_label();
        let next = self.label(insn.next_offset())?;
        let (other, missing) = match self.hint_word(insn)? {
            // Another object: a private name; `missing`: an Array with no such element. Then
            // the miss block, which the stub falls into.
            Some(value) => {
                let (other, missing) = (self.new_label(), self.new_label());
                self.cold.push(Cold::Near {
                    label: other,
                    off: insn.offset,
                    slot: Some(key),
                    word: Some((R::T3, value)),
                    to: Near::StoreAny,
                    done: next,
                    miss: None,
                    again: Some((missing, object)),
                });
                (other, missing)
            }
            None => (miss, miss),
        };
        self.miss_at(miss, entry, insn)?;
        self.ops.ld_slot(R::T0, object)?;
        self.array(miss, other)?;
        let shapes = self.near_stub(
            insn.offset,
            Some(key),
            Some((R::T3, word)),
            Near::ArrayStore,
            next,
            Some(missing),
        );
        self.ops.ld_ic(R::T1, word)?;
        self.ops
            .ld(R::T2, Base::R(R::T0), i64::from(l.ic.shape_id_off))?;
        self.ops.cmp32(R::T1, R::T2)?;
        self.ops.jcc(Cc::Ne, shapes)?;
        self.ops.ld_slot(R::T1, key)?;
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        self.element_cell(R::T1, missing)?;
        let doubles = self.doubles(insn, Some(R::T1), missing)?;
        self.ops
            .is_kind(R::T0, h.kind_off, h.kind_elements, doubles)?;
        self.ops.ld_elem(R::T2, R::T0, R::T1, self.elements_at())?;
        self.ops.cmp_imm(R::T2, v.hole)?;
        self.ops.jcc(Cc::Eq, missing)?;
        let (value, store) = (self.new_label(), self.new_label());
        self.cold.push(Cold::ElementsValue {
            label: value,
            off: insn.offset,
            word,
            store,
            miss,
        });
        self.ops.is_int32(R::Acc, v.int32_tag, value)?;
        self.ops.bind(store)?;
        self.ops.st_elem(R::Acc, R::T0, R::T1, self.elements_at())?;
        Ok(())
    }

    /// The block of [`Cold::ElementsValue`]: `R::T0` is the `ELEMENTS` backing cell, `R::T1` is
    /// the in-bounds int32 key (old element already verified != hole), and `R::Acc` is a non-int32
    /// Value. Verifies the cached Shape has `PACKED_ELEMENTS` or `HOLEY_ELEMENTS` (bit 2 of the
    /// elements kind inside `Shape::counts`), runs the write barrier against `R::T0` when
    /// `R::Acc` is a cell, then jumps to `store`.
    pub(super) fn elements_value_block(
        &mut self,
        word: u32,
        store: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, s) = (l.values, l.heap, l.store);
        self.ops.ld_ic(R::T2, word)?;
        self.ops.is_cell(R::T2, v.not_cell_mask, miss)?;
        self.ops
            .ld(R::T2, Base::R(R::T2), i64::from(h.shape_counts))?;
        self.ops
            .jz_bit(R::T2, h.shape_elements_kind_shift + 2, miss)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, store)?;
        if !self.req.tests.drop_barrier {
            self.ops.barrier(R::T0, s.heap_word, s.gc_state, miss)?;
        }
        Ok(self.ops.jmp(store)?)
    }

    /// The label of a new [`Cold::Doubles`] block of `insn`.
    fn doubles(
        &mut self,
        insn: &Instruction<'_>,
        store: Option<R>,
        miss: Label,
    ) -> Result<Label, Refusal> {
        let (label, next) = (self.new_label(), self.label(insn.next_offset())?);
        self.cold.push(Cold::Doubles {
            label,
            off: insn.offset,
            store,
            next,
            miss,
        });
        Ok(label)
    }

    /// The block of [`Cold::Doubles`].
    pub(super) fn doubles_block(
        &mut self,
        store: Option<R>,
        next: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        let (h, n, at) = (
            self.req.layout.heap,
            self.req.layout.number,
            self.elements_at(),
        );
        self.ops
            .is_kind(R::T0, h.kind_off, h.kind_elements_double, miss)?;
        self.ops
            .ld_elem(R::T2, R::T0, store.unwrap_or(R::Acc), at)?;
        self.ops.cmp_imm(R::T2, h.double_hole)?;
        self.ops.jcc(Cc::Eq, miss)?;
        if let Some(key) = store {
            self.ops.num_to_f(F::F0, R::Acc, n.double_offset, miss)?;
            self.ops
                .f_to_raw(R::T2, F::F0, n.nan.wrapping_sub(n.double_offset))?;
            self.ops.st_elem(R::T2, R::T0, key, at)?;
            self.ops.jmp(next)?;
        } else {
            self.ops.raw_to_f(F::F0, R::T2)?;
            let bits = self.number_bits();
            self.ops.box_f(R::Acc, F::F0, bits, next)?;
        }
        Ok(())
    }

    /// The offset of element 0 in an elements cell (and the test control).
    pub(super) fn elements_at(&self) -> u32 {
        self.req.layout.heap.elements_data + self.req.tests.slot_bias
    }

    /// The value in T0 is a cell of kind ARRAY; a value that is no cell goes to `miss`, another cell
    /// to `other`.
    fn array(&mut self, miss: Label, other: Label) -> Result<(), Refusal> {
        let (v, h) = (self.req.layout.values, self.req.layout.heap);
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.is_kind(R::T0, h.kind_off, h.kind_array, other)?;
        Ok(())
    }

    /// `DefineKeyedOwnProperty object, key, flags, slot` that adds a private name: the call of the
    /// shared routine.
    pub(super) fn private_define(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let (object, key) = (self.slot(insn.operand(0)), self.slot(insn.operand(1)));
        let (_, value) = Self::ic_words(insn)?.ok_or(Refusal::Bytecode(insn.offset))?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        self.ops.ld_slot(R::T0, object)?;
        self.ops.ld_slot(R::T1, key)?;
        self.ops.ld_ic(R::T3, value)?;
        let to = self.near(Near::SymbolStore { define: true });
        self.ops.near_call(to)?;
        Ok(self.ops.jcc(Cc::Ne, miss)?)
    }

    /// T0 = the elements cell of the Array in T0, with the int32 in `key` below the length and
    /// the capacity. Changes T2 and, with the key in T1 or the accumulator, no other register.
    pub(super) fn element_cell(&mut self, key: R, miss: Label) -> Result<(), Refusal> {
        let (v, h) = (self.req.layout.values, self.req.layout.heap);
        self.ops
            .ld(R::T2, Base::R(R::T0), i64::from(h.array_length))?;
        self.ops.cmp(key, R::T2)?;
        self.ops.jcc(Cc::Hs, miss)?;
        self.ops
            .ld(R::T0, Base::R(R::T0), i64::from(h.array_elements))?;
        self.ops.cmp_imm(R::T0, v.undefined)?;
        self.ops.jcc(Cc::Eq, miss)?;
        self.ops
            .ld(R::T2, Base::R(R::T0), i64::from(h.elements_capacity))?;
        self.ops.cmp(key, R::T2)?;
        self.ops.jcc(Cc::Hs, miss)?;
        Ok(())
    }
}

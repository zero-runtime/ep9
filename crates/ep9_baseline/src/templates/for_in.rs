//! The steps of a `for-in` loop, `typeof` and the swap of the pending message: paths in the place of a
//! step.
//!
//! ```text
//! ForInPrepare cache, slot                   the shared routine FOR_IN_PREPARE, else `step1`
//!  T1 = the value half  the site has its record, else miss
//!  acc = the keys       a packed Array with 1 element or more, else miss
//!  its last element     the shape of the receiver: it is the cache type T0, and T1 = the number before it
//!                       a validity cell: the same, and the shape is before it; else the type is the Array
//!
//! ForInNext receiver, index, cache, slot     the shared routine FOR_IN_NEXT, else `step1`
//!  T1 = the index       an int32 of 0 or more, else miss. At 0 T0 records the shape of the receiver: miss,
//!                       if the key half acc of the site has neither that shape nor the hole
//!  T0 = the receiver    a cell with the ShapeId of the cache type T2, else CHAIN
//!  T3 = the keys        a packed Array: the index is below its last element, which is the shape and no
//!                       key, else miss
//!  acc = its element
//!  CHAIN                T2 is a validity cell that is valid, and the element before the last one is the
//!                       shape of the receiver: the index is below it; else miss
//!
//! ForInStep index                            the frame slot + 1: the index counts from 0 up, so the word
//!                                            stays an int32 Value
//! JumpIfForInDone target, index, length      the 2 slots are the same word
//!
//! TypeOf slot                                the shared routine TYPE_OF, else `step1`
//!  T2 = the type of acc its bit is in the value half T1 of the site, else miss
//!  acc = its string     from the root table
//!
//! SetPendingMessage                          swaps acc with the word that `Cx` has the address of
//! ```
//!
//! The rules of `ForInNext` are the ones of `ep9_vm::property::for_in_next_cached`; T0 on x86-64 has the
//! CHAIN part in its cold body. The proof that a key is there is the one of T0: an Array of the elements
//! kind PACKED_ELEMENTS has a Value at each index below its length.
//!
//! **No feedback write (H38 R11).** A site whose record is not there yet is a miss, and the step writes it.
//!
//! GC: no call and no poll. The pending message is a root of the isolate, so its store needs no barrier.

use ep9_bytecode::{Instruction, Opcode};
use ep9_masm::Label;

use super::Emitter;
use super::shared::Near;
use crate::classes::{Class, Miss};
use crate::ops::{Base, Cc, R};
use crate::request::Refusal;

/// The bit number of each type in the value half of a TypeOf slot (`ep9_facts::TypeSet`).
mod bit {
    pub(super) const INT32: usize = 0;
    pub(super) const DOUBLE: usize = 1;
    pub(super) const UNDEFINED: usize = 2;
    pub(super) const NULL: usize = 3;
    pub(super) const BOOLEAN: usize = 4;
    pub(super) const STRING: usize = 5;
    pub(super) const SYMBOL: usize = 6;
    pub(super) const BIGINT: usize = 7;
    pub(super) const PLAIN_OBJECT: usize = 8;
    pub(super) const ARRAY: usize = 9;
    pub(super) const FUNCTION: usize = 10;
    pub(super) const OTHER_OBJECT: usize = 11;
}

impl Emitter<'_, '_> {
    /// The class of an instruction that the table has as a step and that has a path here.
    pub(super) fn path_class(&self, insn: &Instruction<'_>) -> Result<Class, Refusal> {
        let paths = self.req.layout.ic.sites_max != 0;
        Ok(match insn.opcode {
            Opcode::ForInStep | Opcode::JumpIfForInDone | Opcode::SetPendingMessage if paths => {
                Class::Inline(Miss::None)
            }
            Opcode::ToString if paths => Class::Inline(Miss::Step),
            Opcode::ForInNext
            | Opcode::ForInPrepare
            | Opcode::StaInArrayLiteral
            | Opcode::TypeOf
                if self.hint_word(insn)?.is_some() =>
            {
                Class::Inline(Miss::Step)
            }
            _ => Class::Step,
        })
    }

    /// The path of an instruction with a class from [`Emitter::path_class`]. False (and no code) for another
    /// one.
    pub(super) fn path(&mut self, insn: &Instruction<'_>, miss: Miss) -> Result<bool, Refusal> {
        let l = self.req.layout;
        match insn.opcode {
            Opcode::ForInStep => {
                let index = self.slot(insn.operand(0));
                self.ops.inc_slot(index)?;
            }
            Opcode::JumpIfForInDone => {
                let target = insn.jump_target().ok_or(Refusal::Bytecode(insn.offset))?;
                let target = self.label(target)?;
                let [index, length] = [1, 2].map(|i| self.slot(insn.operand(i)));
                self.ops.ld_slot(R::T0, index)?;
                self.ops.ld_slot(R::T1, length)?;
                self.ops.cmp(R::T0, R::T1)?;
                self.ops.jcc(Cc::Eq, target)?;
            }
            Opcode::SetPendingMessage => {
                self.ops.ld(R::T0, Base::Cx, i64::from(l.steps.message))?;
                self.ops.ld(R::T1, Base::R(R::T0), 0)?;
                self.ops.st(R::Acc, Base::R(R::T0), 0)?;
                self.ops.mov(R::Acc, R::T1)?;
            }
            Opcode::ForInPrepare => {
                let word = self
                    .hint_word(insn)?
                    .ok_or(Refusal::Bytecode(insn.offset))?;
                let entry = self.miss_entry(miss, insn)?;
                let miss = self.miss(entry, insn)?;
                self.ops.ld_ic(R::T1, word)?;
                let to = self.near(Near::ForInPrepare);
                self.ops.near_call(to)?;
                self.ops.jcc(Cc::Ne, miss)?;
                let cache = insn.operand(0);
                for (r, i) in [(R::T0, 0), (R::Acc, 1), (R::T1, 2)] {
                    let slot = self.slot(cache + i);
                    self.ops.st_slot(r, slot)?;
                }
            }
            Opcode::ForInNext => {
                let (word, _) = Self::ic_words(insn)?.ok_or(Refusal::Bytecode(insn.offset))?;
                let entry = self.miss_entry(miss, insn)?;
                let miss = self.miss(entry, insn)?;
                let cache = insn.operand(2);
                for (r, i) in [
                    (R::T0, insn.operand(0)),
                    (R::T1, insn.operand(1)),
                    (R::T2, cache),
                    (R::T3, cache + 1),
                ] {
                    let slot = self.slot(i);
                    self.ops.ld_slot(r, slot)?;
                }
                self.ops.ld_ic(R::Acc, word)?;
                let to = self.near(Near::ForInNext);
                self.ops.near_call(to)?;
                self.ops.jcc(Cc::Ne, miss)?;
            }
            Opcode::TypeOf => {
                let word = self
                    .hint_word(insn)?
                    .ok_or(Refusal::Bytecode(insn.offset))?;
                let entry = self.miss_entry(miss, insn)?;
                let miss = self.miss(entry, insn)?;
                self.ops.ld_ic(R::T1, word)?;
                let to = self.near(Near::TypeOf);
                self.ops.near_call(to)?;
                self.ops.jcc(Cc::Ne, miss)?;
            }
            Opcode::ToString => {
                let (v, h) = (l.values, l.heap);
                let entry = self.miss_entry(miss, insn)?;
                let miss = self.miss(entry, insn)?;
                self.ops.is_cell(R::Acc, v.not_cell_mask, miss)?;
                self.ops
                    .is_string(R::Acc, h.kind_off, l.length.kind_last, miss)?;
            }
            Opcode::StaInArrayLiteral => {
                let word = self
                    .hint_word(insn)?
                    .ok_or(Refusal::Bytecode(insn.offset))?;
                let entry = self.miss_entry(miss, insn)?;
                let miss = self.miss(entry, insn)?;
                let [array, index] = [0, 1].map(|i| self.slot(insn.operand(i)));
                self.ops.ld_slot(R::T0, array)?;
                self.ops.ld_slot(R::T1, index)?;
                self.ops.ld_ic(R::T3, word)?;
                let to = self.near(Near::LiteralElement);
                self.ops.near_call(to)?;
                self.ops.jcc(Cc::Ne, miss)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The body of [`Near::ForInPrepare`].
    pub(super) fn for_in_prepare_body(&mut self, _: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, s) = (l.values, l.heap, l.steps);
        let at = |off: u32| i64::from(off);
        let [keys, all, shape] = [0; 3].map(|_| self.new_label());
        self.ops.jz_bit(R::T1, s.for_in_bit, miss)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, miss)?;
        self.ops.is_kind(R::Acc, h.kind_off, h.kind_array, miss)?;
        self.ops.mov(R::T3, R::Acc)?;
        self.packed_keys(miss)?;
        self.ops.ld(R::T1, Base::R(R::T3), at(h.array_length))?;
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        self.ops.cmp32_imm(R::T1, 0)?;
        self.ops.jcc(Cc::Le, miss)?;
        self.ops
            .add32_imm_ovf(R::T2, R::T1, -1, v.int32_tag, miss)?;
        self.ops.ld(R::T3, Base::R(R::T3), at(h.array_elements))?;
        self.ops.ld_elem(R::T0, R::T3, R::T2, h.elements_data)?;
        self.ops.is_cell(R::T0, v.not_cell_mask, all)?;
        self.ops.is_kind(R::T0, h.kind_off, s.kind_shape, shape)?;
        self.ops.bind(keys)?;
        self.ops.mov(R::T1, R::T2)?;
        self.ops.near_ret(true)?;
        self.ops.bind(shape)?;
        self.ops.is_kind(R::T0, h.kind_off, s.kind_validity, all)?;
        // The shape is before the validity cell.
        self.ops.cmp32_imm(R::T2, 0)?;
        self.ops.jcc(Cc::Eq, keys)?;
        self.ops
            .add32_imm_ovf(R::T2, R::T2, -1, v.int32_tag, miss)?;
        self.ops.jmp(keys)?;
        // The Array of a receiver with no cached one: all of its elements are keys.
        self.ops.bind(all)?;
        Ok(self.ops.mov(R::T0, R::Acc)?)
    }

    /// The body of [`Near::ForInNext`].
    pub(super) fn for_in_next_body(&mut self, done: Label, no: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h) = (l.values, l.heap);
        let at = |off: u32| i64::from(off);
        let [chain, key, first, next, miss] = [0; 5].map(|_| self.new_label());
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.is_cell(R::T3, v.not_cell_mask, miss)?;
        self.ops.is_kind(R::T3, h.kind_off, h.kind_array, miss)?;
        self.ops.ld(R::T0, Base::R(R::T0), at(l.ic.shape_id_off))?;
        self.ops.cmp32_imm(R::T1, 0)?;
        self.ops.jcc(Cc::Le, first)?;
        self.ops.bind(next)?;
        self.ops.cmp32(R::T0, R::T2)?;
        self.ops.jcc(Cc::Ne, chain)?;
        self.packed_keys(miss)?;
        // The index is below the length - 1.
        self.ops.add32_imm_ovf(R::T2, R::T1, 1, v.int32_tag, miss)?;
        self.ops.ld(R::T0, Base::R(R::T3), at(h.array_length))?;
        self.ops.cmp(R::T2, R::T0)?;
        self.ops.jcc(Cc::Hs, miss)?;
        self.ops.ld(R::T3, Base::R(R::T3), at(h.array_elements))?;
        self.ops.bind(key)?;
        self.ops.ld_elem(R::T0, R::T3, R::T1, l.steps.keys_data)?;
        self.ops.mov(R::Acc, R::T0)?;
        self.ops.jmp(done)?;

        self.ops.bind(first)?;
        self.ops.jcc(Cc::Lt, miss)?;
        self.ops.cmp32(R::Acc, R::T0)?;
        self.ops.jcc(Cc::Eq, next)?;
        self.ops.cmp_imm(R::Acc, v.hole)?;
        self.ops.jcc(Cc::Eq, next)?;
        // No body reads the accumulator before it writes it. So it leaves with a plain Value.
        self.ops.bind(miss)?;
        self.ops.mov_imm(R::Acc, v.undefined)?;
        self.ops.jmp(no)?;

        self.ops.bind(chain)?;
        let Some(p) = l.ic.proto else {
            return Ok(self.ops.jmp(miss)?);
        };
        self.ops.is_cell(R::T2, v.not_cell_mask, miss)?;
        self.ops
            .is_kind(R::T2, h.kind_off, l.steps.kind_validity, miss)?;
        self.ops.ld(R::T2, Base::R(R::T2), at(p.state))?;
        self.ops.cmp32_imm(R::T2, p.valid as u32)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.packed_keys(miss)?;
        self.ops.ld(R::T2, Base::R(R::T3), at(h.array_length))?;
        self.ops.is_int32(R::T2, v.int32_tag, miss)?;
        self.ops
            .add32_imm_ovf(R::T2, R::T2, -2, v.int32_tag, miss)?;
        self.ops.cmp32(R::T1, R::T2)?;
        self.ops.jcc(Cc::Ge, miss)?;
        self.ops.ld(R::T3, Base::R(R::T3), at(h.array_elements))?;
        self.ops.ld_elem(R::T2, R::T3, R::T2, h.elements_data)?;
        self.ops.cmp32(R::T2, R::T0)?;
        self.ops.jcc(Cc::Eq, key)?;
        Ok(self.ops.jmp(miss)?)
    }

    /// The Array T3 has the elements kind PACKED_ELEMENTS: each element below its length is there and is
    /// a Value. Changes T2.
    fn packed_keys(&mut self, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let h = l.heap;
        self.ops.shape_of(R::T2, R::T3, l.shared.shape_cage)?;
        self.ops
            .ld(R::T2, Base::R(R::T2), i64::from(h.shape_counts))?;
        self.ops
            .bits32(R::T2, R::T2, h.shape_elements_kind_shift, 4)?;
        self.ops.cmp32_imm(R::T2, l.steps.packed)?;
        Ok(self.ops.jcc(Cc::Ne, miss)?)
    }

    /// The body of [`Near::TypeOf`].
    pub(super) fn type_of_body(&mut self, done: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, s) = (l.values, l.heap, l.steps);
        let [found, no_int, no_cell, no_string] = [0; 4].map(|_| self.new_label());
        // T2 = the bit number, T3 = the place of the string.
        let is = |e: &mut Self, bit: usize| -> Result<(), Refusal> {
            e.ops.mov_imm(R::T2, bit as u64)?;
            e.ops.mov_imm(R::T3, u64::from(s.type_names[bit]))?;
            Ok(e.ops.jmp(found)?)
        };
        self.ops.is_int32(R::Acc, v.int32_tag, no_int)?;
        is(self, bit::INT32)?;
        self.ops.bind(no_int)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, no_cell)?;
        self.ops
            .is_string(R::Acc, h.kind_off, l.length.kind_last, no_string)?;
        is(self, bit::STRING)?;
        self.ops.bind(no_string)?;
        for (kind, bit) in [
            (h.kind_object, bit::PLAIN_OBJECT),
            (h.kind_function, bit::FUNCTION),
            (h.kind_array, bit::ARRAY),
            (h.kind_bound_function, bit::FUNCTION),
            (h.kind_proxy_callable, bit::FUNCTION),
            (h.kind_symbol, bit::SYMBOL),
            (h.kind_bigint, bit::BIGINT),
        ] {
            let next = self.new_label();
            self.ops.is_kind(R::Acc, h.kind_off, kind, next)?;
            is(self, bit)?;
            self.ops.bind(next)?;
        }
        is(self, bit::OTHER_OBJECT)?;
        self.ops.bind(no_cell)?;
        for (word, bit) in [
            (v.undefined, bit::UNDEFINED),
            (v.true_, bit::BOOLEAN),
            (v.false_, bit::BOOLEAN),
            (v.null, bit::NULL),
        ] {
            let next = self.new_label();
            self.ops.cmp_imm(R::Acc, word)?;
            self.ops.jcc(Cc::Ne, next)?;
            is(self, bit)?;
            self.ops.bind(next)?;
        }
        // The hole is no value of a script: a miss.
        self.ops.cmp_imm(R::Acc, v.hole)?;
        self.ops.jcc(Cc::Eq, miss)?;
        self.ops.mov_imm(R::T2, bit::DOUBLE as u64)?;
        self.ops
            .mov_imm(R::T3, u64::from(s.type_names[bit::DOUBLE]))?;
        self.ops.bind(found)?;
        self.ops.kind_in(R::T2, R::T1, miss)?;
        self.ops.ld(R::T1, Base::Cx, i64::from(s.roots))?;
        self.ops.ld_at(R::T1, R::T1, R::T3)?;
        // An atom that no code has asked for.
        self.ops.cmp_imm(R::T1, v.undefined)?;
        self.ops.jcc(Cc::Eq, miss)?;
        self.ops.mov(R::Acc, R::T1)?;
        Ok(self.ops.jmp(done)?)
    }
}

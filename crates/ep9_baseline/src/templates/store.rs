//! The inline named store of an existing slot (T1 S6 head 3b): the smi handler cases of
//! `ep9_vm::ic::store_with`, test for test.
//!
//! ```text
//!  T0 = the object register       a cell, else miss
//!  T1 = IC word 2s (the key)      its low 32 bits = the ShapeId of the object, else the poly arm
//!  T1 = IC word 2s+1 (the value)  an int32 handler, else miss (an add, a setter, no case)
//!       an even kind              -> SLOTS
//! HOST:
//!  T2 = the kinds that hold an int32
//!  acc is an int32                else VALUE
//! KIND:
//!  the kind of T1 is in T2        else miss
//!  [T0 + the offset of T1] = acc  the 1 write; no miss branch after it (rule I-2)
//!
//! SLOTS (a cold block):
//!  T0 = the field store of T0     a cell, else miss; go to HOST
//!
//! VALUE (a cold block):
//!  acc is a double                T2 = the kinds that hold a number; go to KIND
//!  else                           T2 = the kinds that hold no number
//!  acc is no cell                 go to KIND
//!  gc_state of T0 > threshold     go to KIND, else miss
//!
//!  miss = family_access: the T0 body does the whole store (nothing is written yet)
//! ```
//!
//! The kinds: a plain field holds every Value, a checked field the Values of its representation
//! (`ep9_vm::field_rep::handler_fits`). A value that does not fit misses, and the miss path
//! widens the field.
//!
//! The barrier (`docs/plan/notes/t1-s2b-contract.md`, C-3): the threshold and the gc_state are
//! read at each store of a cell, with no GC point between the test and the write. When the
//! barrier fires, the miss entry does the store with the slow path of the heap. A number and an
//! immediate need no barrier (elision E1).
//!
//! `DefineNamedOwnProperty` of an existing data property is the same store.

use ep9_bytecode::Instruction;
use ep9_masm::Label;

use super::{Cold, Emitter};
use crate::classes::Miss;
use crate::ops::{Base, R};
use crate::request::Refusal;

impl Emitter<'_, '_> {
    /// `SetNamedProperty object, name, slot` and `DefineNamedOwnProperty object, name, slot`.
    pub(super) fn named_store(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, ic, s) = (l.values, l.ic, l.store);
        let (key, value) = Self::ic_words(insn)?.ok_or(Refusal::Bytecode(insn.offset))?;
        let object = self.slot(insn.operand(0));
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        self.ops.ld_slot(R::T0, object)?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.ld_ic(R::T1, key)?;
        self.ops
            .ld(R::T2, Base::R(R::T0), i64::from(ic.shape_id_off))?;
        let handler = self.poly_site(insn.offset, value, miss)?;
        self.ops.ld_ic(R::T1, value)?;
        self.ops.bind(handler)?;
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        let off = insn.offset;
        let [slots, host, value, kind] = [0; 4].map(|_| self.new_label());
        self.cold.push(Cold::StoreSlots {
            label: slots,
            off,
            host,
            miss,
        });
        self.cold.push(Cold::StoreValue {
            label: value,
            off,
            kind,
            miss,
        });
        self.ops.jz_bit(R::T1, 0, slots)?;
        self.ops.bind(host)?;
        self.ops.mov_imm(R::T2, self.kinds(&[s.int32, s.number]))?;
        self.ops.is_int32(R::Acc, v.int32_tag, value)?;
        self.ops.bind(kind)?;
        self.ops.kind_in(R::T1, R::T2, miss)?;
        let bias = self.req.tests.slot_bias;
        Ok(self.ops.st_field(R::Acc, R::T0, R::T1, ic.field, bias)?)
    }

    /// The set of field kinds that hold a value: the 2 plain ones, and each checked kind of
    /// `checked` (in the object, and the next one: out of line). 1 bit per kind.
    fn kinds(&self, checked: &[u32]) -> u64 {
        let f = self.req.layout.ic.field;
        let plain = 1 << f.in_object | 1 << f.out_of_line;
        checked.iter().fold(plain, |set, k| set | 0b11 << k)
    }

    /// The block of [`Cold::StoreSlots`].
    pub(super) fn store_slots_block(&mut self, host: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        self.ops
            .ld(R::T0, Base::R(R::T0), i64::from(l.ic.object_slots))?;
        self.ops.is_cell(R::T0, l.values.not_cell_mask, miss)?;
        Ok(self.ops.jmp(host)?)
    }

    /// The block of [`Cold::StoreValue`].
    pub(super) fn store_value_block(&mut self, kind: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let s = l.store;
        self.ops.mov_imm(R::T2, self.kinds(&[s.number]))?;
        self.ops
            .is_no_number(R::Acc, l.number.double_offset, kind)?;
        self.ops.mov_imm(R::T2, self.kinds(&[s.heap]))?;
        self.ops.is_cell(R::Acc, l.values.not_cell_mask, kind)?;
        if !self.req.tests.drop_barrier {
            self.ops.barrier(R::T0, s.heap_word, s.gc_state, miss)?;
        }
        Ok(self.ops.jmp(kind)?)
    }
}

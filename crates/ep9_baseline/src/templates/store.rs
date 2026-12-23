//! The inline named store (T1 S6 head 3b): the hits of `ep9_vm::ic::store_with`, test for test. The
//! most common one is in line, the others are in the shared routine (`templates/shared.rs`).
//!
//! ```text
//!  T0 = the object register       a cell, else miss
//!  T1 = IC word 2s (the key)      its low 32 bits = the ShapeId of the object, else POLY
//!  T1 = IC word 2s+1 (the value)  an int32 handler of an odd kind (a field in the object), else OTHER
//!  acc is an int32                else VALUE
//!  T2 = the kinds that hold an int32
//!  the kind of T1 is in T2        else miss
//!  [T0 + the offset of T1] = acc  the 1 write; no miss branch after it (rule I-2)
//!
//! VALUE (a cold block of the site, `own_sites`; else OTHER): T2 = the kinds that hold the value, and
//!  the barrier test for a cell; then the test of the kind above
//!
//! POLY, OTHER (1 cold stub): the shared routine for 2 to 4 shapes, a field out of line, another
//!  value (with the barrier test for a cell) and the add of a field; a hit goes on after the store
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

use ep9_bytecode::{Instruction, Opcode};
use ep9_masm::Label;

use super::shared::{Near, Own};
use super::{After, Cold, Emitter};
use crate::classes::Miss;
use crate::ops::{Base, Cc, R};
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
        let [miss, poly, other] = [0; 3].map(|_| self.new_label());
        let done = self.label(insn.next_offset())?;
        self.cold.push(Cold::NearCases {
            poly,
            other,
            off: insn.offset,
            value,
            name: insn.operand(1) as u32,
            to: [
                Near::StorePoly {
                    define: insn.opcode == Opcode::DefineNamedOwnProperty,
                },
                Near::StoreHandler,
            ],
            done,
            miss,
        });
        if insn.opcode == Opcode::SetNamedProperty {
            self.miss_push_at(miss, entry, insn, After::Store(done))?;
        } else {
            self.miss_at(miss, entry, insn)?;
        }
        let kind = self.new_label();
        let own = self.own_site(Own::Store).then(|| self.new_label());
        if let Some(label) = own {
            self.cold.push(Cold::StoreValue {
                label,
                off: insn.offset,
                kind,
                miss,
            });
        }
        self.ops.ld_slot(R::T0, object)?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.ld_ic(R::T1, key)?;
        self.ops
            .ld(R::T2, Base::R(R::T0), i64::from(ic.shape_id_off))?;
        self.ops.cmp32(R::T1, R::T2)?;
        self.ops.jcc(Cc::Ne, poly)?;
        self.ops.ld_ic(R::T1, value)?;
        if let Some(value) = own {
            self.ops.is_int32(R::T1, v.int32_tag, other)?;
            self.ops.jz_bit(R::T1, 0, other)?;
            self.ops.is_int32(R::Acc, v.int32_tag, value)?;
        } else {
            self.ops.is_int32_pair(R::T1, R::Acc, v.int32_tag, other)?;
            self.ops.jz_bit(R::T1, 0, other)?;
        }
        self.ops
            .mov_imm(R::T2, self.kinds(&[s.int32, s.number], 0))?;
        self.ops.bind(kind)?;
        self.ops.kind_in(R::T1, R::T2, miss)?;
        let bias = self.req.tests.slot_bias;
        Ok(self.ops.st_field(R::Acc, R::T0, R::T1, ic.field, bias)?)
    }

    /// The block of [`Cold::StoreValue`]: the field is in the object.
    pub(super) fn store_value_block(&mut self, kind: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let s = l.store;
        self.ops.mov_imm(R::T2, self.kinds(&[s.number], 0))?;
        self.ops
            .is_no_number(R::Acc, l.number.double_offset, kind)?;
        self.ops.mov_imm(R::T2, self.kinds(&[s.heap], 0))?;
        self.ops.is_cell(R::Acc, l.values.not_cell_mask, kind)?;
        self.barrier(R::T0, miss)?;
        Ok(self.ops.jmp(kind)?)
    }
}

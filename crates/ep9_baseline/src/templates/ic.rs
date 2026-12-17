//! The inline named load (T1 S6): the own-field hit of `ep9_vm::ic::load`, test for test.
//!
//! ```text
//!  T0 = the object register       a cell, else miss
//!  T1 = IC word 2s (the key)      its low 32 bits = the ShapeId of the object, else miss
//!  T1 = IC word 2s+1 (the value)  an int32 handler, else miss
//!  T2 = the byte offset           kind in-object:    from the object cell
//!                                 kind out-of-line:  from its field store (a cell, else miss)
//!                                 any other kind:    miss
//!  acc = the field;  Star form: frame[dst] = acc
//!  miss = family_access: the T0 body (other hits, the cold path, its record)
//! ```
//!
//! The 2 IC words come from the FEEDBACK cell at each execution, through the data register (an
//! `IcCell` relocation, so the text holds no slot address and is the same for the JIT and for a
//! unit). Nothing is patched: when the site changes its state, the next execution reads the new
//! words. The text depends on the bytecode and the request only, never on the feedback.
//!
//! GC: no call and no poll, so no safepoint. The object, the key and the handler are in
//! registers only between 2 safepoints. The key half is weak: a dead key is `undefined`, whose
//! low 32 bits are no ShapeId. The one frame write is the Star write, after the last miss
//! branch; there is no heap write (H38 R15).

use ep9_bytecode::{Instruction, Opcode};

use super::Emitter;
use crate::classes::Miss;
use crate::ops::{Base, Cc, R};
use crate::request::Refusal;

impl Emitter<'_, '_> {
    /// The IC words (key, value) of the feedback slot of `insn`; `None` past u32.
    pub(super) fn ic_words(insn: &Instruction<'_>) -> Result<Option<(u32, u32)>, Refusal> {
        let slot = Self::slot_operand(insn)?;
        Ok(slot
            .checked_mul(2)
            .and_then(|k| Some((k, k.checked_add(1)?))))
    }

    /// `GetNamedProperty object, name, slot` and `GetNamedPropertyStar object, name, slot, dst`.
    pub(super) fn named_load(&mut self, insn: &Instruction<'_>, miss: Miss) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, ic) = (l.values, l.ic);
        let (key, value) = Self::ic_words(insn)?.ok_or(Refusal::Bytecode(insn.offset))?;
        let object = self.slot(insn.operand(0));
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        self.ops.ld_slot(R::T0, object)?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.ld_ic(R::T1, key)?;
        self.ops
            .ld(R::T2, Base::R(R::T0), i64::from(ic.shape_id_off))?;
        self.ops.cmp32(R::T1, R::T2)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld_ic(R::T1, value)?;
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        self.field(miss)?;
        if insn.opcode == Opcode::GetNamedPropertyStar {
            let dst = self.slot(insn.operand(3));
            self.ops.st_slot(R::Acc, dst)?;
        }
        Ok(())
    }

    /// `acc = ` the field that the smi field handler in T1 names in the object cell in T0.
    /// Changes T0 and T2.
    fn field(&mut self, miss: ep9_masm::Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let in_object = self.new_label();
        self.ops
            .smi_field(R::T2, R::T1, l.ic.field, in_object, miss)?;
        self.ops
            .ld(R::T0, Base::R(R::T0), i64::from(l.ic.object_slots))?;
        self.ops.is_cell(R::T0, l.values.not_cell_mask, miss)?;
        self.ops.bind(in_object)?;
        if self.req.tests.ic_bias != 0 {
            self.ops.add_imm(R::T2, self.req.tests.ic_bias)?;
        }
        self.ops.ld_at(R::Acc, R::T0, R::T2)?;
        Ok(())
    }
}

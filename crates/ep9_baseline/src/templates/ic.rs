//! The inline named load (T1 S6): the own-field hit and the prototype-field hit of
//! `ep9_vm::ic::load`, test for test; and the inline global load (head 2).
//!
//! ```text
//!  T0 = the object register       a cell, else miss
//!  T1 = IC word 2s (the key)      its low 32 bits = the ShapeId of the object, else POLY
//!  T1 = IC word 2s+1 (the value)  an int32 handler of the kind in-object, else OTHER
//!  acc = the field at its byte offset in the cell T0
//! DONE:
//!  Star form: frame[dst] = acc
//!
//! OTHER, first a cold block of the site (`own_sites`), then the stub:
//!  the Star form (each method load)   T1 = a handler cell of the kind PROTO_LOAD, T0 no string
//!       the state of its validity cell   VALID, else miss
//!       T0 = the holder           a cell, else miss
//!       T1 = the field of the holder   the handler test again
//!  a field out of line            acc = the field in the field store of T0; DONE
//!  the length of an Array         acc = the length; DONE
//!
//! POLY, OTHER (1 cold stub): the shared routine (`templates/shared.rs`) for 2 to 4 shapes, a field
//!  out of line, a field of a prototype, a missing property, a length; a hit goes to DONE
//!
//!  miss = family_access: the T0 body (other hits, the cold path, its record)
//! ```
//!
//! A string receiver uses a prototype case too, from %String.prototype% (a symbol has the same
//! ShapeId 0 and must not hit). A validity cell goes invalid when the
//! prototype or an object above it changes its shape (`ep9_vm::validity`), so a delete, an
//! accessor, a new prototype or a nearer property of that name ends the hits at the next
//! execution. A new value in the same field keeps it valid: the field is read at run time.
//!
//! The 2 IC words come from the FEEDBACK cell at each execution, through the data register (an
//! `IcCell` relocation: no slot address in the text; the stream is the same for the JIT and for a
//! unit). Nothing is patched: when the site changes its state, the next execution reads the new
//! words. The text depends on the bytecode and the request only, never on the feedback.
//!
//! GC: no call and no poll, so no safepoint. The object, the key and the handler are in
//! registers only between 2 safepoints. The key half is weak: a dead key is `undefined`, whose
//! low 32 bits are no ShapeId. The one frame write is the Star write, after the last miss
//! branch; there is no heap write (H38 R15).

use ep9_bytecode::{Instruction, Opcode};
use ep9_masm::Label;

use super::shared::{Near, Own};
use super::{After, Cold, Emitter};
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
        let [miss, poly, other, done] = [0; 4].map(|_| self.new_label());
        let near = Cold::NearCases {
            poly,
            other,
            off: insn.offset,
            value,
            name: insn.operand(1) as u32,
            to: [Near::LoadPoly, Near::LoadHandler],
            done,
            miss,
        };
        self.access_blocks(near, entry, insn, Some(After::Load(done)))?;
        let (field, mut no_field) = (self.new_label(), other);
        let star = insn.opcode == Opcode::GetNamedPropertyStar;
        if self.own_site(if star { Own::Method } else { Own::Load }) {
            no_field = self.new_label();
            self.cold.push(Cold::Field {
                label: no_field,
                off: insn.offset,
                method: star && ic.proto.is_some(),
                field,
                done,
                other,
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
        self.ops.bind(field)?;
        self.ops.smi_off(
            R::T2,
            R::T1,
            ic.field.in_object,
            ic.field,
            v.int32_tag,
            no_field,
        )?;
        self.ops
            .ld_off(R::Acc, R::T0, R::T2, ic.field, self.req.tests.ic_bias)?;
        self.ops.bind(done)?;
        if star {
            let dst = self.slot(insn.operand(3));
            self.ops.st_slot(R::Acc, dst)?;
        }
        Ok(())
    }

    /// The first part of [`Cold::Field`] at a method load: a prototype load (as the shared routine
    /// has it) goes on at `field`, and a handler that is no cell at the code after this part.
    pub(super) fn proto_block(
        &mut self,
        field: Label,
        other: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, ic) = (l.values, l.ic);
        let Some(p) = ic.proto else {
            return Ok(());
        };
        let at = |off: u32| i64::from(off);
        let no_cell = self.new_label();
        self.ops.is_cell(R::T1, v.not_cell_mask, no_cell)?;
        self.ops.ld(R::T2, Base::R(R::T1), at(p.kind))?;
        self.ops.cmp32_imm(R::T2, p.proto_load)?;
        self.ops.jcc(Cc::Ne, other)?;
        // ShapeId 0: a string or a symbol.
        self.ops.ld(R::T2, Base::R(R::T0), at(ic.shape_id_off))?;
        self.ops.jz32(R::T2, other)?;
        self.ops.ld(R::T2, Base::R(R::T1), at(p.cell))?;
        self.ops.is_cell(R::T2, v.not_cell_mask, miss)?;
        self.ops.ld(R::T2, Base::R(R::T2), at(p.state))?;
        self.ops.cmp32_imm(R::T2, p.valid as u32)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld(R::T0, Base::R(R::T1), at(p.holder))?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.ld(R::T1, Base::R(R::T1), at(p.location))?;
        self.ops.jmp(field)?;
        Ok(self.ops.bind(no_cell)?)
    }

    /// The last part of [`Cold::Field`]: a field out of line, and the length of an Array.
    pub(super) fn field_block(
        &mut self,
        done: Label,
        other: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, ic, bias) = (l.values, l.ic, self.req.tests.ic_bias);
        // Its handler has offset 0, so the payload is the kind: no multiple of 8, as the low half
        // of a cell is. Then the compare of 32 bits is enough.
        let length = !l.length.array.is_multiple_of(8);
        let no_field = if length { self.new_label() } else { other };
        self.ops.smi_off(
            R::T2,
            R::T1,
            ic.field.out_of_line,
            ic.field,
            v.int32_tag,
            no_field,
        )?;
        self.ops
            .ld(R::T0, Base::R(R::T0), i64::from(ic.object_slots))?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.ld_off(R::Acc, R::T0, R::T2, ic.field, bias)?;
        self.ops.jmp(done)?;
        if length {
            self.ops.bind(no_field)?;
            self.ops.cmp32_imm(R::T1, l.length.array)?;
            self.ops.jcc(Cc::Ne, other)?;
            self.ops
                .ld(R::Acc, Base::R(R::T0), i64::from(l.heap.array_length))?;
            self.length_done(bias, done)?;
        }
        Ok(())
    }

    /// `LdaGlobal name, slot` and `LdaGlobalInsideTypeof name, slot`: the hit of
    /// `ep9_vm::ic::load_global` on a site with 1 case.
    ///
    /// ```text
    ///  the key = the ShapeId of the global object:    the value half is a GLOBAL handler cell, made
    ///                                                 under the ShapeId that the lexical record has
    ///                                                 now; its field of the global object
    ///  the key = the ShapeId of the lexical record:   an int32 handler; its field of the record
    ///  another key, or the hole in the field:         miss
    /// ```
    ///
    /// The global object, the realm and its record are cells while JS runs (`realm::switch`). A
    /// new binding in the record changes its ShapeId, so a binding that hides a property of the
    /// global object ends the hits. The accumulator is written after the last miss branch.
    pub(super) fn global_load(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        let (key, value) = Self::ic_words(insn)?.ok_or(Refusal::Bytecode(insn.offset))?;
        self.ops.ld_ic(R::T1, key)?;
        self.global_value(Some(value), miss)
    }

    /// acc = the global of a site ([`Emitter::global_place`]), or `miss`.
    pub(super) fn global_value(&mut self, value: Option<u32>, miss: Label) -> Result<(), Refusal> {
        if !self.global_place(value, miss)? {
            return Ok(());
        }
        self.field(R::T0, self.req.tests.slot_bias, miss)?;
        self.ops.cmp_imm(R::T0, self.req.layout.values.hole)?;
        self.ops.jcc(Cc::Eq, miss)?;
        Ok(self.ops.mov(R::Acc, R::T0)?)
    }

    /// `StaGlobal name, slot`: the hit of `ep9_vm::ic::store_global_fast`: the place of a load, whose
    /// old value is not the hole (a binding in its TDZ), and the barrier test for a cell. A `const`
    /// has no case. No miss branch after the write (rule I-2).
    pub(super) fn global_store(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, bias) = (l.values, self.req.tests.slot_bias);
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        let (key, value) = Self::ic_words(insn)?.ok_or(Refusal::Bytecode(insn.offset))?;
        self.ops.ld_ic(R::T1, key)?;
        if !self.global_place(Some(value), miss)? {
            return Ok(());
        }
        let (cell, store) = (self.new_label(), self.new_label());
        self.cold.push(Cold::GlobalValue {
            label: cell,
            off: insn.offset,
            store,
            miss,
        });
        self.field(R::T3, bias, miss)?;
        self.ops.cmp_imm(R::T3, v.hole)?;
        self.ops.jcc(Cc::Eq, miss)?;
        self.ops.is_int32(R::Acc, v.int32_tag, cell)?;
        self.ops.bind(store)?;
        Ok(self.ops.st_field(R::Acc, R::T0, R::T1, l.ic.field, bias)?)
    }

    /// The block of [`Cold::GlobalValue`]: a value that is no int32 for a field of the cell T0.
    pub(super) fn global_value_block(&mut self, store: Label, miss: Label) -> Result<(), Refusal> {
        let v = self.req.layout.values;
        self.ops.is_cell(R::Acc, v.not_cell_mask, store)?;
        self.barrier(R::T0, miss)?;
        Ok(self.ops.jmp(store)?)
    }

    /// T0 = the global object or the lexical record, T1 = the smi field handler of its field that the
    /// site names ([`Emitter::global_load`] has the cases). T1 is the key half of the site; its value
    /// half is the IC word `value`, or with none in T3. False: no facts, and the text goes to `miss`.
    /// Changes T2 and T3.
    fn global_place(&mut self, value: Option<u32>, miss: Label) -> Result<bool, Refusal> {
        let l = self.req.layout;
        let (v, ic, h) = (l.values, l.ic, l.heap);
        let Some(p) = ic.proto else {
            self.ops.jmp(miss)?;
            return Ok(false);
        };
        let at = |off: u32| i64::from(off);
        let value_half = |e: &mut Self| match value {
            Some(cell) => e.ops.ld_ic(R::T1, cell),
            None => e.ops.mov(R::T1, R::T3),
        };
        let (lexical, field) = (self.new_label(), self.new_label());
        self.ops.ld(R::T0, Base::Cx, at(h.cx_global))?;
        self.ops.ld(R::T2, Base::R(R::T0), at(ic.shape_id_off))?;
        self.ops.cmp32(R::T1, R::T2)?;
        self.ops.jcc(Cc::Ne, lexical)?;
        value_half(self)?;
        self.ops.is_cell(R::T1, v.not_cell_mask, miss)?;
        self.ops.ld(R::T2, Base::R(R::T1), at(p.kind))?;
        self.ops.cmp32_imm(R::T2, h.global_handler)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld(R::T2, Base::R(R::T1), at(p.holder))?;
        self.ops.ld(R::T3, Base::Cx, at(h.cx_realm))?;
        self.ops.ld(R::T3, Base::R(R::T3), at(h.realm_lexical))?;
        self.ops.ld(R::T3, Base::R(R::T3), at(ic.shape_id_off))?;
        self.ops.cmp32(R::T2, R::T3)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld(R::T1, Base::R(R::T1), at(p.location))?;
        self.ops.jmp(field)?;
        self.ops.bind(lexical)?;
        self.ops.ld(R::T0, Base::Cx, at(h.cx_realm))?;
        self.ops.ld(R::T0, Base::R(R::T0), at(h.realm_lexical))?;
        self.ops.ld(R::T2, Base::R(R::T0), at(ic.shape_id_off))?;
        self.ops.cmp32(R::T1, R::T2)?;
        self.ops.jcc(Cc::Ne, miss)?;
        value_half(self)?;
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        self.ops.bind(field)?;
        Ok(true)
    }

    /// `dst = ` the field that the smi field handler in T1 names in the object cell in T0 (the
    /// global object, or the lexical record), `bias` bytes on (a test control). T0 = the cell with the
    /// field: the object, or its SLOTS cell, which is there when the handler names it. Changes T2.
    fn field(&mut self, dst: R, bias: u32, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let in_object = self.new_label();
        self.ops
            .smi_field(R::T2, R::T1, l.ic.field, in_object, miss)?;
        self.ops
            .ld(R::T0, Base::R(R::T0), i64::from(l.ic.object_slots))?;
        self.ops.bind(in_object)?;
        if bias != 0 {
            self.ops.add_imm(R::T2, bias)?;
        }
        Ok(self.ops.ld_at(dst, R::T0, R::T2)?)
    }
}

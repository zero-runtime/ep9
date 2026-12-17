//! The inline named load (T1 S6): the own-field hit and the prototype-field hit of
//! `ep9_vm::ic::load`, test for test; and the inline global load (head 2).
//!
//! ```text
//!  T0 = the object register       a cell, else miss
//!  T1 = IC word 2s (the key)      its low 32 bits = the ShapeId of the object, else the poly arm
//!                                 (`templates/poly.rs`)
//!  T1 = IC word 2s+1 (the value)
//! FIELD:
//!  T1 is an int32 handler of the kind in-object, else OTHER
//!  acc = the field at its byte offset in the cell T0
//! DONE:
//!  Star form: frame[dst] = acc
//!
//! OTHER (a cold block):
//!  T1 = the handler               a cell, else OUT OF LINE
//!       ShapeId of the object     0 (a string or a symbol): go on if it is a string, else miss
//!       the handler kind          PROTO_LOAD, else miss
//!       the state of its validity cell (a cell)   VALID, else miss
//!  T0 = the holder                a cell, else miss
//!  T1 = the field of the holder   go to FIELD
//! OUT OF LINE:
//!  T1 is an int32 handler of the kind out-of-line, else LENGTH
//!  T0 = the field store of T0     a cell, else miss
//!  acc = the field at the byte offset in it; go to DONE
//! LENGTH:
//!  T1 = the handler of the length of a string (T0 a string, else miss) or of an Array, else miss
//!  acc = the length; go to DONE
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

use super::{Cold, Emitter};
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
        let handler = self.poly_site(insn.offset, value, miss)?;
        self.ops.ld_ic(R::T1, value)?;
        self.ops.bind(handler)?;
        let (other, field, done) = (self.new_label(), self.new_label(), self.new_label());
        self.cold.push(Cold::Field {
            label: other,
            off: insn.offset,
            field,
            done,
            miss,
        });
        self.ops.bind(field)?;
        self.ops.smi_off(
            R::T2,
            R::T1,
            ic.field.in_object,
            ic.field,
            v.int32_tag,
            other,
        )?;
        self.ops
            .ld_off(R::Acc, R::T0, R::T2, ic.field, self.req.tests.ic_bias)?;
        self.ops.bind(done)?;
        if insn.opcode == Opcode::GetNamedPropertyStar {
            let dst = self.slot(insn.operand(3));
            self.ops.st_slot(R::Acc, dst)?;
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
        let l = self.req.layout;
        let (v, ic, h) = (l.values, l.ic, l.heap);
        let (key, value) = Self::ic_words(insn)?.ok_or(Refusal::Bytecode(insn.offset))?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        let Some(p) = ic.proto else {
            return Ok(self.ops.jmp(miss)?);
        };
        let at = |off: u32| i64::from(off);
        let (lexical, field) = (self.new_label(), self.new_label());
        self.ops.ld_ic(R::T1, key)?;
        self.ops.ld(R::T0, Base::Cx, at(h.cx_global))?;
        self.ops.ld(R::T2, Base::R(R::T0), at(ic.shape_id_off))?;
        self.ops.cmp32(R::T1, R::T2)?;
        self.ops.jcc(Cc::Ne, lexical)?;
        self.ops.ld_ic(R::T1, value)?;
        self.ops.is_cell(R::T1, v.not_cell_mask, miss)?;
        self.ops.ld(R::T2, Base::R(R::T1), at(p.kind))?;
        self.ops.cmp32_imm(R::T2, h.global_handler)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld(R::T2, Base::R(R::T1), at(p.holder))?;
        self.ops.ld(R::T0, Base::Cx, at(h.cx_realm))?;
        self.ops.ld(R::T0, Base::R(R::T0), at(h.realm_lexical))?;
        self.ops.ld(R::T0, Base::R(R::T0), at(ic.shape_id_off))?;
        self.ops.cmp32(R::T2, R::T0)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld(R::T1, Base::R(R::T1), at(p.location))?;
        self.ops.ld(R::T0, Base::Cx, at(h.cx_global))?;
        self.ops.jmp(field)?;
        self.ops.bind(lexical)?;
        self.ops.ld(R::T0, Base::Cx, at(h.cx_realm))?;
        self.ops.ld(R::T0, Base::R(R::T0), at(h.realm_lexical))?;
        self.ops.ld(R::T2, Base::R(R::T0), at(ic.shape_id_off))?;
        self.ops.cmp32(R::T1, R::T2)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld_ic(R::T1, value)?;
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        self.ops.bind(field)?;
        self.field(R::T0, self.req.tests.slot_bias, miss)?;
        self.ops.cmp_imm(R::T0, v.hole)?;
        self.ops.jcc(Cc::Eq, miss)?;
        Ok(self.ops.mov(R::Acc, R::T0)?)
    }

    /// The block of [`Cold::Field`]. No prototype load is made with no [`crate::ProtoFacts`].
    pub(super) fn field_block(
        &mut self,
        field: Label,
        done: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, ic, h, n) = (l.values, l.ic, l.heap, l.length);
        let bias = self.req.tests.ic_bias;
        if let Some(p) = ic.proto {
            // The kind and the state are int32 Values, as each word compared here.
            debug_assert_eq!(p.valid >> 32, v.int32_tag >> 32);
            let at = |off: u32| i64::from(off);
            let out_of_line = self.new_label();
            self.ops.is_cell(R::T1, v.not_cell_mask, out_of_line)?;
            let (string, go) = (self.new_label(), self.new_label());
            self.ops.ld(R::T2, Base::R(R::T0), at(ic.shape_id_off))?;
            self.ops.jz32(R::T2, string)?;
            self.ops.bind(go)?;
            self.ops.ld(R::T2, Base::R(R::T1), at(p.kind))?;
            self.ops.cmp32_imm(R::T2, p.proto_load)?;
            self.ops.jcc(Cc::Ne, miss)?;
            self.ops.ld(R::T2, Base::R(R::T1), at(p.cell))?;
            self.ops.is_cell(R::T2, v.not_cell_mask, miss)?;
            self.ops.ld(R::T2, Base::R(R::T2), at(p.state))?;
            self.ops.cmp32_imm(R::T2, p.valid as u32)?;
            self.ops.jcc(Cc::Ne, miss)?;
            self.ops.ld(R::T0, Base::R(R::T1), at(p.holder))?;
            self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
            self.ops.ld(R::T1, Base::R(R::T1), at(p.location))?;
            self.ops.jmp(field)?;
            self.ops.bind(string)?;
            self.ops.is_string(R::T0, h.kind_off, n.kind_last, miss)?;
            self.ops.jmp(go)?;
            self.ops.bind(out_of_line)?;
        }
        let (length, array) = (self.new_label(), self.new_label());
        self.ops.smi_off(
            R::T2,
            R::T1,
            ic.field.out_of_line,
            ic.field,
            v.int32_tag,
            length,
        )?;
        self.ops
            .ld(R::T0, Base::R(R::T0), i64::from(ic.object_slots))?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.ld_off(R::Acc, R::T0, R::T2, ic.field, bias)?;
        self.ops.jmp(done)?;
        // The 2 length handlers have offset 0, so the whole payload is the kind.
        self.ops.bind(length)?;
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        self.ops.cmp32_imm(R::T1, n.string)?;
        self.ops.jcc(Cc::Ne, array)?;
        self.ops.is_string(R::T0, h.kind_off, n.kind_last, miss)?;
        self.ops
            .ld_len(R::Acc, R::T0, n.string_length, v.int32_tag)?;
        self.length_done(bias, done)?;
        self.ops.bind(array)?;
        self.ops.cmp32_imm(R::T1, n.array)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops
            .ld(R::Acc, Base::R(R::T0), i64::from(h.array_length))?;
        self.length_done(bias, done)
    }

    /// The end of a length load: `bias` (a test control) makes the length longer.
    fn length_done(&mut self, bias: u32, done: Label) -> Result<(), Refusal> {
        if bias != 0 {
            self.ops.add_imm(R::Acc, bias)?;
        }
        Ok(self.ops.jmp(done)?)
    }

    /// `dst = ` the field that the smi field handler in T1 names in the object cell in T0 (the
    /// global object, or the lexical record), `bias` bytes on (a test control).
    /// Changes T0 and T2.
    fn field(&mut self, dst: R, bias: u32, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let in_object = self.new_label();
        self.ops
            .smi_field(R::T2, R::T1, l.ic.field, in_object, miss)?;
        self.ops
            .ld(R::T0, Base::R(R::T0), i64::from(l.ic.object_slots))?;
        self.ops.is_cell(R::T0, l.values.not_cell_mask, miss)?;
        self.ops.bind(in_object)?;
        if bias != 0 {
            self.ops.add_imm(R::T2, bias)?;
        }
        self.ops.ld_at(dst, R::T0, R::T2)?;
        Ok(())
    }
}

//! The inline loads and tests of T1 S6 head 2 that read no feedback: the constant load, the
//! context loads, the boolean results and the truth test.
//!
//! | Opcodes | Inline path | Miss |
//! |---|---|---|
//! | `LdaConstant` | `acc = FunctionInfo.consts[k]`; the cold body of T0 gives the hole for a hole constant, which is the same word, so there is no test | none |
//! | `LdaCurrentContextSlot`, `LdaContextSlot` with depth 0 to 2, their `Immutable` and `Star` forms | each context a cell of kind CONTEXT, the index below its length; then `acc = slot i` (the hole too: the T0 body has no hole test) | `family_access` |
//! | `LogicalNot`, `TestNull` | a bit compare of the accumulator | none |
//! | `ToBooleanLogicalNot` | the tests of `JumpIfToBooleanTrue` | `step1` |
//! | `ThrowReferenceErrorIfHole` | `acc == hole` misses | `step1` (it throws) |
//! | `ToNumeric`, `ToNumber` | an int32 stays | `step1` (it records or calls) |
//!
//! The T0 bodies of these paths record nothing (H38 R11): the opcodes have no feedback slot,
//! or (`ToNumeric`, `ToNumber`) T0 leaves the slot as it is for an int32.
//!
//! A boolean result before a `JumpIfTrue` or `JumpIfFalse` jumps for it, as a compare does
//! (rules CB-1 to CB-3, `templates/inline.rs`).

use ep9_bytecode::{Instruction, Opcode, TypeOfLiteral};
use ep9_masm::Label;

use super::Emitter;
use crate::classes::Miss;
use crate::ops::{Base, Cc, R};
use crate::request::Refusal;

/// The most steps up the context chain with an inline path (the text size).
const CONTEXT_DEPTH: i64 = 2;

impl Emitter<'_, '_> {
    /// The places of a context load or store: the register of its first context (`None`: the
    /// current context), the slot index, the depth, the `Star` register. `None`: neither.
    fn context_operands(insn: &Instruction<'_>) -> Option<(Option<i64>, i64, i64, Option<i64>)> {
        use Opcode as O;
        let o = |i: usize| insn.operand(i);
        Some(match insn.opcode {
            O::LdaCurrentContextSlot | O::LdaImmutableCurrentContextSlot => (None, o(0), 0, None),
            O::LdaCurrentContextSlotStar => (None, o(0), 0, Some(o(1))),
            O::LdaContextSlot | O::LdaImmutableContextSlot => (Some(o(0)), o(1), o(2), None),
            O::LdaContextSlotStar => (Some(o(0)), o(1), o(2), Some(o(3))),
            O::StaCurrentContextSlot => (None, o(0), 0, None),
            O::StaContextSlot => (Some(o(0)), o(1), o(2), None),
            _ => return None,
        })
    }

    /// True if the context load or store `insn` has the inline form: a short chain, and an index
    /// whose byte offset fits a 32-bit displacement.
    pub(super) fn context_inline(insn: &Instruction<'_>) -> bool {
        Self::context_operands(insn)
            .is_some_and(|(_, i, depth, _)| depth <= CONTEXT_DEPTH && (0..(1 << 27)).contains(&i))
    }

    /// Walks the context chain for `insn` into `R::T0` and checks that `i` is below its length.
    fn context_walk_and_check(
        &mut self,
        from: Option<i64>,
        i: i64,
        depth: i64,
        miss: Label,
    ) -> Result<(), Refusal> {
        let (v, h) = (self.req.layout.values, self.req.layout.heap);
        match from {
            Some(r) => {
                let s = self.slot(r);
                self.ops.ld_slot(R::T0, s)?;
            }
            None => self.ops.ld(R::T0, Base::Fp, i64::from(h.fp_context))?,
        }
        for hop in 0..=depth {
            if hop != 0 {
                self.ops
                    .ld(R::T0, Base::R(R::T0), i64::from(h.context_previous))?;
            }
            self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
            self.ops.is_kind(R::T0, h.kind_off, h.kind_context, miss)?;
        }
        // The length is an int32 Value, 0 or more: the index is below it when `i + 1` is not
        // above it.
        self.ops
            .ld(R::T1, Base::R(R::T0), i64::from(h.context_length))?;
        self.ops
            .cmp32_imm(R::T1, i as u32 + 1 + self.req.tests.slot_bias / 8)?;
        self.ops.jcc(Cc::Lo, miss)?;
        Ok(())
    }

    /// The context loads: the T0 `ctx_walk` and `ctx_load`, test for test.
    pub(super) fn context_load(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let h = self.req.layout.heap;
        let (from, i, depth, star) =
            Self::context_operands(insn).ok_or(Refusal::Bytecode(insn.offset))?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        self.context_walk_and_check(from, i, depth, miss)?;
        let at = i64::from(h.context_slots) + 8 * i + i64::from(self.req.tests.slot_bias);
        self.ops.ld(R::Acc, Base::R(R::T0), at)?;
        if let Some(dst) = star {
            let dst = self.slot(dst);
            self.ops.st_slot(R::Acc, dst)?;
        }
        Ok(())
    }

    /// The context stores (`StaCurrentContextSlot`, `StaContextSlot`): the T0 `ctx_walk` and
    /// `ctx_store` (`object::context_set`), with the GC write barrier on the `CONTEXT` cell in
    /// `R::T0` whenever the accumulator holds a cell. Preserves `R::Acc`.
    pub(super) fn context_store(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, s) = (l.values, l.heap, l.store);
        let (from, i, depth, _) =
            Self::context_operands(insn).ok_or(Refusal::Bytecode(insn.offset))?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        self.context_walk_and_check(from, i, depth, miss)?;
        let write = self.new_label();
        self.ops.is_cell(R::Acc, v.not_cell_mask, write)?;
        if !self.req.tests.drop_barrier {
            self.ops.barrier(R::T0, s.heap_word, s.gc_state, miss)?;
        }
        self.ops.bind(write)?;
        let at = i64::from(h.context_slots) + 8 * i + i64::from(self.req.tests.slot_bias);
        self.ops.st(R::Acc, Base::R(R::T0), at)?;
        Ok(())
    }

    /// The module environment slot index for `LdaModuleVariable cell, depth`, or `None` if the
    /// cell is invalid, out of displacement range, or statically deeper than the inline walk.
    pub(super) fn module_cell_slot(&self, insn: &Instruction<'_>) -> Option<u32> {
        let cell = i32::try_from(insn.operand(0)).ok()?;
        let depth = insn.operand(1);
        if cell == 0 || !(0..=CONTEXT_DEPTH + 1).contains(&depth) {
            return None;
        }
        let n = cell.unsigned_abs() - 1;
        let slot = self
            .req
            .layout
            .module
            .env_cells
            .checked_add(n.checked_mul(2)?)?
            .checked_add(u32::from(cell < 0))?;
        (slot < (1 << 27)).then_some(slot)
    }

    /// `LdaModuleVariable cell, depth`: walks up to `CONTEXT_DEPTH + 1` context hops to the
    /// enclosing `MODULE` cell, loads its environment `CONTEXT`, reads box `slot` (an `ELEMENTS`
    /// cell of capacity >= 1), and loads element 0 (including the TDZ hole, checked by a
    /// following `ThrowReferenceErrorIfHole`).
    pub(super) fn module_load(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, m) = (l.values, l.heap, l.module);
        let slot = self
            .module_cell_slot(insn)
            .ok_or(Refusal::Bytecode(insn.offset))?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        let check_module = self.new_label();
        self.ops.ld(R::T0, Base::Fp, i64::from(h.fp_context))?;
        for _ in 0..=CONTEXT_DEPTH {
            self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
            self.ops
                .is_kind(R::T0, h.kind_off, h.kind_context, check_module)?;
            self.ops
                .ld(R::T0, Base::R(R::T0), i64::from(h.context_previous))?;
        }
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.bind(check_module)?;
        self.ops.is_kind(R::T0, h.kind_off, m.kind, miss)?;
        // T0 = module environment CONTEXT cell.
        self.ops
            .ld(R::T0, Base::R(R::T0), i64::from(m.environment))?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.is_kind(R::T0, h.kind_off, h.kind_context, miss)?;
        self.ops
            .ld(R::T1, Base::R(R::T0), i64::from(h.context_length))?;
        self.ops
            .cmp32_imm(R::T1, slot + 1 + self.req.tests.slot_bias / 8)?;
        self.ops.jcc(Cc::Lo, miss)?;
        let at =
            i64::from(h.context_slots) + 8 * i64::from(slot) + i64::from(self.req.tests.slot_bias);
        self.ops.ld(R::T0, Base::R(R::T0), at)?;
        // T0 = box (ELEMENTS cell of capacity >= 1).
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.is_kind(R::T0, h.kind_off, h.kind_elements, miss)?;
        self.ops
            .ld(R::T1, Base::R(R::T0), i64::from(h.elements_capacity))?;
        self.ops.cmp32_imm(R::T1, 1)?;
        self.ops.jcc(Cc::Lo, miss)?;
        self.ops
            .ld(R::Acc, Base::R(R::T0), i64::from(h.elements_data))?;
        Ok(())
    }

    /// `LdaConstant k`.
    pub(super) fn constant(&mut self, insn: &Instruction<'_>) -> Result<(), Refusal> {
        let l = self.req.layout;
        self.ops
            .ld(R::T0, Base::Fp, i64::from(l.fp_function_info))?;
        self.ops.untag_native(R::T0, l.native_word_offset)?;
        self.ops
            .ld(R::T0, Base::R(R::T0), i64::from(l.heap.fi_consts))?;
        let at = 8 * insn.operand(0) + i64::from(self.req.tests.slot_bias);
        self.ops.ld(R::Acc, Base::R(R::T0), at)?;
        Ok(())
    }

    /// `acc = cc` over the flags, and the jump of a `JumpIfTrue` or `JumpIfFalse` after `insn`.
    pub(super) fn bool_result(&mut self, insn: &Instruction<'_>, cc: Cc) -> Result<(), Refusal> {
        let v = self.req.layout.values;
        match self.fused_jump(insn)? {
            // The flags stay over both moves; the accumulator gets the boolean on both ways, as
            // the 2 instructions give it.
            Some((yes, no)) => {
                self.ops.mov_keep(R::Acc, v.true_)?;
                self.ops.jcc(cc, yes)?;
                self.ops.mov_keep(R::Acc, v.false_)?;
                self.ops.jmp(no)?;
            }
            None => self.ops.set_bool(R::Acc, cc, v.true_, v.false_)?,
        }
        Ok(())
    }

    /// [`Emitter::bool_result`] with 2 labels: `acc = true` at `yes`, `acc = false` at `no`.
    pub(super) fn bool_ways(
        &mut self,
        insn: &Instruction<'_>,
        yes: Label,
        no: Label,
    ) -> Result<(), Refusal> {
        let v = self.req.layout.values;
        let ways = match self.fused_jump(insn)? {
            Some(ways) => ways,
            None => {
                let next = self.label(insn.next_offset())?;
                (next, next)
            }
        };
        for (at, value, to) in [(yes, v.true_, ways.0), (no, v.false_, ways.1)] {
            self.ops.bind(at)?;
            self.ops.mov_imm(R::Acc, value)?;
            self.ops.jmp(to)?;
        }
        Ok(())
    }

    /// ToBoolean tests of the accumulator: `yes` for true, non-zero int32, any JS object
    /// (`16..=63`, ep9 has no undetectable object kind), and any non-empty string (`1..=7`,
    /// `length != 0`); `no` for false, undefined, null, int32 0, and empty string (`length == 0`);
    /// else `miss` (doubles, symbols, BigInts). Preserves `R::Acc`.
    pub(super) fn truthy(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
        yes: Label,
        no: Label,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, n) = (l.values, l.heap, l.length);
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        self.ops.cmp_imm(R::Acc, v.true_)?;
        self.ops.jcc(Cc::Eq, yes)?;
        for falsy in [v.false_, v.undefined, v.null] {
            self.ops.cmp_imm(R::Acc, falsy)?;
            self.ops.jcc(Cc::Eq, no)?;
        }
        let (not_int, not_obj) = (self.new_label(), self.new_label());
        self.ops.is_int32(R::Acc, v.int32_tag, not_int)?;
        self.ops.jz32(R::Acc, no)?;
        self.ops.jmp(yes)?;
        self.ops.bind(not_int)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, miss)?;
        self.ops.kind_outside(
            R::Acc,
            h.kind_off,
            h.kind_object,
            h.kind_object_last,
            not_obj,
        )?;
        self.ops.jmp(yes)?;
        self.ops.bind(not_obj)?;
        self.ops.is_string(R::Acc, h.kind_off, n.kind_last, miss)?;
        self.ops
            .ld_len(R::T0, R::Acc, n.string_length, v.int32_tag)?;
        self.ops.jz32(R::T0, no)?;
        self.ops.jmp(yes)?;
        Ok(())
    }

    /// `TestTypeOf literal`: matches T0 `ops::TestTypeOf` for all 9 `TypeOfLiteral` values
    /// (with no miss, fusing with a following `JumpIfTrue` / `JumpIfFalse`).
    pub(super) fn test_type_of(&mut self, insn: &Instruction<'_>) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, n) = (l.values, l.heap, l.length);
        let lit = u8::try_from(insn.operand(0))
            .ok()
            .and_then(TypeOfLiteral::from_u8)
            .ok_or(Refusal::Bytecode(insn.offset))?;
        match lit {
            TypeOfLiteral::Undefined => {
                self.ops.cmp_imm(R::Acc, v.undefined)?;
                return self.bool_result(insn, Cc::Eq);
            }
            TypeOfLiteral::Other => {
                self.ops.mov_imm(R::Acc, v.false_)?;
                if let Some((_, no_to)) = self.fused_jump(insn)? {
                    self.ops.jmp(no_to)?;
                }
                return Ok(());
            }
            _ => {}
        }
        let (yes, no) = (self.new_label(), self.new_label());
        let callables = [
            h.kind_function,
            h.kind_bound_function,
            h.kind_proxy_callable,
        ];
        match lit {
            TypeOfLiteral::Number => {
                self.ops.is_no_number(R::Acc, l.number.double_offset, yes)?;
                self.ops.jmp(no)?;
            }
            TypeOfLiteral::String => {
                self.ops.is_cell(R::Acc, v.not_cell_mask, no)?;
                self.ops.is_string(R::Acc, h.kind_off, n.kind_last, no)?;
                self.ops.jmp(yes)?;
            }
            TypeOfLiteral::Symbol => {
                self.ops.is_cell(R::Acc, v.not_cell_mask, no)?;
                self.ops.is_kind(R::Acc, h.kind_off, h.kind_symbol, no)?;
                self.ops.jmp(yes)?;
            }
            TypeOfLiteral::Boolean => {
                self.ops.cmp_imm(R::Acc, v.true_)?;
                self.ops.jcc(Cc::Eq, yes)?;
                self.ops.cmp_imm(R::Acc, v.false_)?;
                self.ops.jcc(Cc::Eq, yes)?;
                self.ops.jmp(no)?;
            }
            TypeOfLiteral::BigInt => {
                self.ops.is_cell(R::Acc, v.not_cell_mask, no)?;
                self.ops.is_kind(R::Acc, h.kind_off, h.kind_bigint, no)?;
                self.ops.jmp(yes)?;
            }
            TypeOfLiteral::Function => {
                self.ops.is_cell(R::Acc, v.not_cell_mask, no)?;
                for k in callables {
                    let next_k = self.new_label();
                    self.ops.is_kind(R::Acc, h.kind_off, k, next_k)?;
                    self.ops.jmp(yes)?;
                    self.ops.bind(next_k)?;
                }
                self.ops.jmp(no)?;
            }
            TypeOfLiteral::Object => {
                self.ops.cmp_imm(R::Acc, v.null)?;
                self.ops.jcc(Cc::Eq, yes)?;
                self.ops.is_cell(R::Acc, v.not_cell_mask, no)?;
                self.ops
                    .kind_outside(R::Acc, h.kind_off, h.kind_object, h.kind_object_last, no)?;
                for k in callables {
                    let next_k = self.new_label();
                    self.ops.is_kind(R::Acc, h.kind_off, k, next_k)?;
                    self.ops.jmp(no)?;
                    self.ops.bind(next_k)?;
                }
                self.ops.jmp(yes)?;
            }
            TypeOfLiteral::Undefined | TypeOfLiteral::Other => unreachable!(),
        }
        self.bool_ways(insn, yes, no)
    }

    /// The tests of the accumulator that give a boolean, and the hole check.
    pub(super) fn acc_test(&mut self, insn: &Instruction<'_>, miss: Miss) -> Result<(), Refusal> {
        use Opcode as O;
        let v = self.req.layout.values;
        let word = match insn.opcode {
            O::LogicalNot => v.false_,
            O::TestNull => v.null,
            O::ThrowReferenceErrorIfHole => {
                let entry = self.miss_entry(miss, insn)?;
                let miss = self.miss(entry, insn)?;
                self.ops.cmp_imm(R::Acc, v.hole)?;
                return Ok(self.ops.jcc(Cc::Eq, miss)?);
            }
            // `ToBooleanLogicalNot`.
            _ => {
                let (yes, no) = (self.new_label(), self.new_label());
                self.truthy(insn, miss, no, yes)?;
                return self.bool_ways(insn, yes, no);
            }
        };
        self.ops.cmp_imm(R::Acc, word)?;
        self.bool_result(insn, Cc::Eq)
    }
}

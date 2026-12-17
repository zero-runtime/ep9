//! The inline loads and tests of T1 S6 head 2 that read no feedback: the constant load, the
//! context loads, the boolean results and the truth test.
//!
//! | Opcodes | Inline path | Miss |
//! |---|---|---|
//! | `LdaConstant` | `acc = FunctionInfo.consts[k]`; the cold body of T0 gives the hole for a hole constant, which is the same word, so there is no test | none |
//! | `LdaCurrentContextSlot`, `LdaContextSlot` with depth 0 to 2, their `Immutable` and `Star` forms | each context a cell of kind CONTEXT, the index below its length; then `acc = slot i` (the hole too: the T0 body has no hole test) | `family_access` |
//! | `LogicalNot`, `TestNull`, `TestUndefined`, `TestUndetectable` | bit compares of the accumulator | none |
//! | `ToBooleanLogicalNot` | the tests of `JumpIfToBooleanTrue` | `step1` |
//! | `ThrowReferenceErrorIfHole` | `acc == hole` misses | `step1` (it throws) |
//! | `ToNumeric`, `ToNumber` | an int32 stays | `step1` (it records or calls) |
//!
//! The T0 bodies of these paths record nothing (H38 R11): the opcodes have no feedback slot,
//! or (`ToNumeric`, `ToNumber`) T0 leaves the slot as it is for an int32.
//!
//! A boolean result before a `JumpIfTrue` or `JumpIfFalse` jumps for it, as a compare does
//! (rules CB-1 to CB-3, `templates/inline.rs`).

use ep9_bytecode::{Instruction, Opcode};
use ep9_masm::Label;

use super::Emitter;
use crate::classes::Miss;
use crate::ops::{Base, Cc, R};
use crate::request::Refusal;

/// The most steps up the context chain with an inline path (the text size).
const CONTEXT_DEPTH: i64 = 2;

impl Emitter<'_, '_> {
    /// The places of a context load: the register of its first context (`None`: the current
    /// context), the slot index, the depth, the `Star` register. `None`: no context load.
    fn context_operands(insn: &Instruction<'_>) -> Option<(Option<i64>, i64, i64, Option<i64>)> {
        use Opcode as O;
        let o = |i: usize| insn.operand(i);
        Some(match insn.opcode {
            O::LdaCurrentContextSlot | O::LdaImmutableCurrentContextSlot => (None, o(0), 0, None),
            O::LdaCurrentContextSlotStar => (None, o(0), 0, Some(o(1))),
            O::LdaContextSlot | O::LdaImmutableContextSlot => (Some(o(0)), o(1), o(2), None),
            O::LdaContextSlotStar => (Some(o(0)), o(1), o(2), Some(o(3))),
            _ => return None,
        })
    }

    /// True if the context load `insn` has the inline form: a short chain, and an index whose
    /// bound is an int32.
    pub(super) fn context_inline(insn: &Instruction<'_>) -> bool {
        Self::context_operands(insn).is_some_and(|(_, i, depth, _)| {
            depth <= CONTEXT_DEPTH && (0..i64::from(i32::MAX)).contains(&i)
        })
    }

    /// The context loads: the T0 `ctx_walk` and `ctx_load`, test for test.
    pub(super) fn context_load(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h) = (l.values, l.heap);
        let (from, i, depth, star) =
            Self::context_operands(insn).ok_or(Refusal::Bytecode(insn.offset))?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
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
        // The length is an int32 Value: the index is below it when its bits are at or above
        // those of `i + 1`.
        self.ops
            .ld(R::T1, Base::R(R::T0), i64::from(h.context_length))?;
        self.ops.cmp_imm(R::T1, v.int32_tag | (i as u64 + 1))?;
        self.ops.jcc(Cc::Lo, miss)?;
        let at = i64::from(h.context_slots) + 8 * i + i64::from(self.req.tests.slot_bias);
        self.ops.ld(R::Acc, Base::R(R::T0), at)?;
        if let Some(dst) = star {
            let dst = self.slot(dst);
            self.ops.st_slot(R::Acc, dst)?;
        }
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
    fn bool_ways(&mut self, insn: &Instruction<'_>, yes: Label, no: Label) -> Result<(), Refusal> {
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

    /// The T0 `fast_truthy` tests of the accumulator: `yes` for true and an int32 that is not
    /// 0, `no` for false, undefined, null and 0, else the miss.
    pub(super) fn truthy(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
        yes: Label,
        no: Label,
    ) -> Result<(), Refusal> {
        let v = self.req.layout.values;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        self.ops.cmp_imm(R::Acc, v.true_)?;
        self.ops.jcc(Cc::Eq, yes)?;
        for falsy in [v.false_, v.undefined, v.null] {
            self.ops.cmp_imm(R::Acc, falsy)?;
            self.ops.jcc(Cc::Eq, no)?;
        }
        self.ops.is_int32(R::Acc, v.int32_tag, miss)?;
        // An int32 is false only as 0, whose bits are the tag alone.
        self.ops.cmp_imm(R::Acc, v.int32_tag)?;
        self.ops.jcc(Cc::Eq, no)?;
        self.ops.jmp(yes)?;
        Ok(())
    }

    /// The tests of the accumulator that give a boolean, and the hole check.
    pub(super) fn acc_test(&mut self, insn: &Instruction<'_>, miss: Miss) -> Result<(), Refusal> {
        use Opcode as O;
        let v = self.req.layout.values;
        let word = match insn.opcode {
            O::LogicalNot => v.false_,
            O::TestNull => v.null,
            O::TestUndefined => v.undefined,
            O::ThrowReferenceErrorIfHole => {
                let entry = self.miss_entry(miss, insn)?;
                let miss = self.miss(entry, insn)?;
                self.ops.cmp_imm(R::Acc, v.hole)?;
                return Ok(self.ops.jcc(Cc::Eq, miss)?);
            }
            op => {
                let (yes, no) = (self.new_label(), self.new_label());
                if op == O::ToBooleanLogicalNot {
                    self.truthy(insn, miss, no, yes)?;
                } else {
                    // `TestUndetectable`.
                    self.ops.cmp_imm(R::Acc, v.null)?;
                    self.ops.jcc(Cc::Eq, yes)?;
                    self.ops.cmp_imm(R::Acc, v.undefined)?;
                    self.ops.jcc(Cc::Ne, no)?;
                }
                return self.bool_ways(insn, yes, no);
            }
        };
        self.ops.cmp_imm(R::Acc, word)?;
        self.bool_result(insn, Cc::Eq)
    }
}

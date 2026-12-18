//! The inline number paths of T1 S6 head 2: `Add`, `Sub`, `Mul`, `Div` and the 6 compares on 2
//! numbers that are not 2 int32 (in T0 the double arms of `binop_fast`, `relational_fast` and
//! `TestEqualStrict`), the int32 `Mul`, and `TestEqual`, `TestEqualStrict` with null or undefined
//! on the right.
//!
//! ```text
//!  T0 = the left operand
//!  2 int32?                       Add, Sub: the int32 operation of `templates/inline.rs`
//!                                 Mul: the int32 product; an overflow and -0 miss
//!                                 Div: miss (T0 records a quotient that is no int32)
//!  NUMBER (a cold block):
//!  T1 = IC word 2s+1 (the hints)  the NUMBER bit is set, else miss
//!  F0, F1 = the operands          an int32 converts, a double is unboxed, else miss
//!  F0 = F0 op F1
//!  acc = the Value of F0          as `Value::number`; go to the next instruction
//!                                 (a compare: the boolean, and the jump of `fused_jump`)
//!
//!  before the hint test of the 2 equality tests, acc null or undefined:
//!  the NULLISH bit                is set, else miss
//!  T0 null or undefined           `==`: true; `===`: whether it is the same one
//!  the RECEIVER bit               is set, else miss
//!  T0 a plain object              false; another value: miss
//!
//!  miss = family_number: the T0 body, which records
//! ```
//!
//! **No feedback write (H38 R11).** T0 records the NUMBER hint for such a pair at each
//! execution, and its record stores only a new bit (`profile::adds_bit`). So the inline path
//! runs when the bit is set already: then T0 writes nothing too. The first pair of doubles at a
//! site takes the miss, which sets the bit. Under the feedback `ics_only` no bit is ever set, so
//! there each pair of doubles takes the miss. An int32 product that fits has no record. The
//! same holds for the bits of a compare (`profile::nullish_pair_bits` for the null tests).
//!
//! GC: no cell, no call. The doubles are in FP registers only inside this template (H38 R2).

use ep9_bytecode::{Instruction, Opcode, decode_at};
use ep9_masm::Label;

use super::{Cold, Emitter};
use crate::classes::Miss;
use crate::ops::{Cc, F, FOp, NumberBits, R};
use crate::request::Refusal;

/// What a number block does with its 2 doubles.
#[derive(Clone, Copy, Debug)]
pub(super) enum NumberOp {
    /// `acc = F0 op F1`, then the next instruction.
    Arith { op: FOp, next: Label },
    /// `acc = F0 cc F1`, then the next instruction, or where the jump after it goes.
    Compare { cc: Cc },
}

impl Emitter<'_, '_> {
    /// True when 1 more site gets its inline path (a named or global load, a keyed access, the
    /// double path of a number operator): its IC word `cell` is in the reach of the data
    /// register, and the function is below its site cap. 1 count for every kind of site, in
    /// bytecode order.
    pub(super) fn take_site(&mut self, cell: Option<u32>) -> bool {
        let ic = self.req.layout.ic;
        let free = cell.is_some_and(|c| c <= ic.cell_max) && self.ic_sites < ic.sites_max;
        self.ic_sites += u32::from(free);
        free
    }

    /// The miss block of the binary operator or compare `insn`, T0 = its left operand, and the
    /// tests that the 2 operands are int32. Another pair goes to a number block, or to the miss
    /// when the site gets none.
    pub(super) fn number_pair(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
        op: NumberOp,
    ) -> Result<Label, Refusal> {
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        let tag = self.req.layout.values.int32_tag;
        let cell = Self::ic_words(insn)?.map(|(_, value)| value);
        let other = match cell {
            Some(cell) if self.take_site(Some(cell)) => {
                let label = self.new_label();
                self.cold.push(Cold::Number {
                    label,
                    off: insn.offset,
                    cell,
                    op,
                    miss,
                });
                label
            }
            _ => miss,
        };
        let s = self.slot(insn.operand(0));
        self.ops.ld_slot(R::T0, s)?;
        self.ops.is_int32_pair(R::T0, R::Acc, tag, other)?;
        Ok(miss)
    }

    /// `Add`, `Sub`, `Mul`, `Div`.
    pub(super) fn number_arith(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
        op: FOp,
    ) -> Result<(), Refusal> {
        let tag = self.req.layout.values.int32_tag;
        let next = self.label(insn.next_offset())?;
        let miss = self.number_pair(insn, miss, NumberOp::Arith { op, next })?;
        match op {
            FOp::Add => self.ops.add32_ovf(R::Acc, R::T0, R::Acc, tag, miss)?,
            FOp::Sub => self.ops.sub32_ovf(R::Acc, R::T0, R::Acc, tag, miss)?,
            FOp::Mul => self.ops.mul32(R::Acc, R::T0, R::Acc, tag, miss)?,
            FOp::Div => self.ops.jmp(miss)?,
        }
        Ok(())
    }

    /// The Value bits of a number that the code boxes.
    pub(super) fn number_bits(&self) -> NumberBits {
        let n = self.req.layout.number;
        NumberBits {
            tag: self.req.layout.values.int32_tag,
            offset: n.double_offset,
            nan: n.nan,
        }
    }

    /// The block of [`Cold::Number`]: the left operand is in T0, the right one is the
    /// accumulator.
    pub(super) fn number_block(
        &mut self,
        off: u32,
        cell: u32,
        op: NumberOp,
        miss: Label,
    ) -> Result<(), Refusal> {
        let n = self.req.layout.number;
        self.ops.ld_ic(R::T1, cell)?;
        match op {
            NumberOp::Arith { op, next } => {
                self.two_doubles(n.binary_hint, miss)?;
                self.ops.f_op(op, F::F0, F::F1)?;
                if self.req.tests.slot_bias != 0 {
                    self.ops.f_op(FOp::Add, F::F0, F::F0)?;
                }
                let bits = self.number_bits();
                self.ops.box_f(R::Acc, F::F0, bits, next)?;
            }
            NumberOp::Compare { cc } => {
                let insn = decode_at(self.req.bytecode, off).map_err(|_| Refusal::Bytecode(off))?;
                let (yes, no) = (self.new_label(), self.new_label());
                if cc == Cc::Eq {
                    self.eq_test(insn.opcode == Opcode::TestEqualStrict, yes, no, miss)?;
                }
                self.two_doubles(n.compare_hint, miss)?;
                self.ops.f_jcc(cc, F::F0, F::F1, yes)?;
                self.ops.jmp(no)?;
                self.bool_ways(&insn, yes, no)?;
            }
        }
        Ok(())
    }

    /// F0 and F1 = the doubles of T0 and the accumulator; `hint` is set in T1.
    fn two_doubles(&mut self, hint: u32, miss: Label) -> Result<(), Refusal> {
        let offset = self.req.layout.number.double_offset;
        self.ops.jz_bit(R::T1, hint.trailing_zeros(), miss)?;
        self.ops.num_to_f(F::F0, R::T0, offset, miss)?;
        self.ops.num_to_f(F::F1, R::Acc, offset, miss)?;
        Ok(())
    }

    /// Equality test (`==` or `===`) on non-int32 pairs, before `two_doubles`: handles nullish,
    /// JS objects (`16..=63`), symbols (`8`), booleans, and (for `strict`) type mismatches
    /// between cell / nullish / boolean / number, checking the exact `CompareHint` bit(s) that
    /// T0 records (H38 R11). Numbers fall through to `two_doubles` (which handles `NaN === NaN`
    /// -> `false` and `-0.0 === +0.0` -> `true`). Strings and BigInts miss to `family_number`.
    fn eq_test(&mut self, strict: bool, yes: Label, no: Label, miss: Label) -> Result<(), Refusal> {
        let (v, h, n) = (
            self.req.layout.values,
            self.req.layout.heap,
            self.req.layout.number,
        );
        let [
            rhs_null,
            rhs_not_null,
            both_null,
            null_other,
            neither_null,
            null_obj,
            other_false,
            same_bits,
            t0_not_cell,
            t0_not_obj,
            t0_other_cell,
            neither_cell,
            t0_bool,
            both_bool,
            t0_not_bool,
        ] = [0; 15].map(|_| self.new_label());
        let bit = |mask: u32| mask.trailing_zeros();

        // 1. Acc is null or undefined?
        self.ops.cmp_imm(R::Acc, v.null)?;
        self.ops.jcc(Cc::Eq, rhs_null)?;
        self.ops.cmp_imm(R::Acc, v.undefined)?;
        self.ops.jcc(Cc::Ne, rhs_not_null)?;
        self.ops.bind(rhs_null)?;
        self.ops.cmp_imm(R::T0, v.null)?;
        self.ops.jcc(Cc::Eq, both_null)?;
        self.ops.cmp_imm(R::T0, v.undefined)?;
        self.ops.jcc(Cc::Ne, null_other)?;
        self.ops.bind(both_null)?;
        self.ops.jz_bit(R::T1, bit(n.nullish_hint), miss)?;
        self.ops.jmp(if strict { same_bits } else { yes })?;

        // One side is null/undefined, the other side (now in T0; T0 is scratch on miss) is not.
        self.ops.bind(null_other)?;
        self.ops.is_cell(R::T0, v.not_cell_mask, other_false)?;
        self.ops.kind_outside(
            R::T0,
            h.kind_off,
            h.kind_object,
            h.kind_object_last,
            other_false,
        )?;
        self.ops.bind(null_obj)?;
        self.ops.jz_bit(R::T1, bit(n.nullish_hint), miss)?;
        self.ops.jz_bit(R::T1, bit(n.receiver_hint), miss)?;
        self.ops.jmp(no)?;

        // 2. T0 is null or undefined (we know Acc is neither)? Reuse `null_other` with T0 = Acc.
        self.ops.bind(rhs_not_null)?;
        let lhs_null = self.new_label();
        self.ops.cmp_imm(R::T0, v.null)?;
        self.ops.jcc(Cc::Eq, lhs_null)?;
        self.ops.cmp_imm(R::T0, v.undefined)?;
        self.ops.jcc(Cc::Ne, neither_null)?;
        self.ops.bind(lhs_null)?;
        self.ops.mov(R::T0, R::Acc)?;
        self.ops.jmp(null_other)?;

        // Shared tails: `other_false` (OTHER -> false) and `same_bits` (T0 == Acc ? yes : no).
        self.ops.bind(other_false)?;
        self.ops.jz_bit(R::T1, bit(n.other_hint), miss)?;
        self.ops.jmp(no)?;

        self.ops.bind(same_bits)?;
        self.ops.cmp(R::T0, R::Acc)?;
        self.ops.jcc(Cc::Eq, yes)?;
        self.ops.jmp(no)?;

        // 3. Neither is null or undefined. Check cells.
        self.ops.bind(neither_null)?;
        let mismatch = if strict { other_false } else { miss };
        self.ops.is_cell(R::T0, v.not_cell_mask, t0_not_cell)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, mismatch)?;
        self.ops.kind_outside(
            R::T0,
            h.kind_off,
            h.kind_object,
            h.kind_object_last,
            t0_not_obj,
        )?;
        self.ops.kind_outside(
            R::Acc,
            h.kind_off,
            h.kind_object,
            h.kind_object_last,
            mismatch,
        )?;
        self.ops.jz_bit(R::T1, bit(n.receiver_hint), miss)?;
        self.ops.jmp(same_bits)?;

        self.ops.bind(t0_not_obj)?;
        self.ops
            .is_kind(R::T0, h.kind_off, h.kind_symbol, t0_other_cell)?;
        self.ops
            .is_kind(R::Acc, h.kind_off, h.kind_symbol, mismatch)?;
        self.ops.jz_bit(R::T1, bit(n.symbol_hint), miss)?;
        self.ops.jmp(same_bits)?;

        self.ops.bind(t0_other_cell)?;
        if strict {
            let not_obj = self.new_label();
            self.ops.kind_outside(
                R::Acc,
                h.kind_off,
                h.kind_object,
                h.kind_object_last,
                not_obj,
            )?;
            self.ops.jmp(other_false)?;
            self.ops.bind(not_obj)?;
            self.ops.is_kind(R::Acc, h.kind_off, h.kind_symbol, miss)?;
            self.ops.jmp(other_false)?;
        } else {
            self.ops.jmp(miss)?;
        }

        // 4. T0 is not a cell (and not null/undefined).
        self.ops.bind(t0_not_cell)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, neither_cell)?;
        self.ops.jmp(mismatch)?;

        // 5. Neither is cell nor nullish -> Boolean or Number (or Hole -> two_doubles misses).
        self.ops.bind(neither_cell)?;
        self.ops.cmp_imm(R::T0, v.true_)?;
        self.ops.jcc(Cc::Eq, t0_bool)?;
        self.ops.cmp_imm(R::T0, v.false_)?;
        self.ops.jcc(Cc::Ne, t0_not_bool)?;
        self.ops.bind(t0_bool)?;
        self.ops.cmp_imm(R::Acc, v.true_)?;
        self.ops.jcc(Cc::Eq, both_bool)?;
        self.ops.cmp_imm(R::Acc, v.false_)?;
        self.ops.jcc(Cc::Ne, mismatch)?;
        self.ops.bind(both_bool)?;
        self.ops.jz_bit(R::T1, bit(n.boolean_hint), miss)?;
        self.ops.jmp(same_bits)?;

        self.ops.bind(t0_not_bool)?;
        self.ops.cmp_imm(R::Acc, v.true_)?;
        self.ops.jcc(Cc::Eq, mismatch)?;
        self.ops.cmp_imm(R::Acc, v.false_)?;
        self.ops.jcc(Cc::Eq, mismatch)?;
        Ok(())
    }
}

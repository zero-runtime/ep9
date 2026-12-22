//! The inline number paths of T1 S6 head 2: `Add`, `Sub`, `Mul`, `Div` and the 6 compares on 2
//! numbers that are not 2 int32 (in T0 the double arms of `binop_fast`, `relational_fast` and
//! `TestEqualStrict`), the int32 `Mul`, `MulSmi` and `Negate` (a product with a constant), and the
//! other pairs of `TestEqual` and `TestEqualStrict` that T0 answers with no call.
//!
//! ```text
//!  T0 = the left operand
//!  2 int32?                       Add, Sub: the int32 operation of `templates/inline.rs`
//!                                 Mul: the int32 product; an overflow and -0 miss
//!                                 Div: miss (T0 records a quotient that is no int32)
//!  NUMBER (a cold block of the site, or the shared routine of the operator):
//!  T1 = IC word 2s+1 (the hints)  the NUMBER bit is set, else miss
//!  F0, F1 = the operands          an int32 converts, a double is unboxed, else miss
//!  F0 = F0 op F1
//!  acc = the Value of F0          as `Value::number`; go to the next instruction
//!                                 (a compare: the boolean, and the jump of `fused_jump`)
//!
//!  before the hint test of the 2 equality tests (`Emitter::eq_test`): strings, objects, symbols,
//!  null or undefined, booleans, a mix, each one with its own hint bit
//!  `x == null` and so on (`Emitter::null_test`): an object is the case in line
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
//! **Its own block or the shared one** (T1-SHARE). The first arithmetic and relational sites
//! of a function have their own block (`templates/shared.rs`, `own_sites`), so a small hot loop of
//! doubles pays no call; the sites after them, and each equality test (its block is the largest),
//! call the routine of the operator.
//!
//! GC: no cell, no call. The doubles are in FP registers only inside this template (H38 R2).

use ep9_bytecode::{Instruction, Opcode, decode_at};
use ep9_masm::Label;

use super::shared::{Near, Own};
use super::{Cold, Emitter};
use crate::classes::Miss;
use crate::ops::{Base, Cc, F, FOp, NumberBits, R};
use crate::request::Refusal;

/// What a number block does with its 2 doubles.
#[derive(Clone, Copy, Debug)]
pub(super) enum NumberOp {
    /// `acc = F0 op F1`, then the next instruction.
    Arith { op: FOp, next: Label },
    /// `acc = F0 cc F1`, then the next instruction, or where the jump after it goes.
    Compare { cc: Cc },
}

/// The left operand of a number operator.
#[derive(Clone, Copy, Debug)]
pub(super) enum Lhs {
    /// A frame slot.
    Slot(i64),
    /// An int32.
    Int32(i32),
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
    /// tests that the 2 operands are int32. Another pair goes to a number block, to the shared
    /// routine, or to the miss when the IC word is out of reach.
    pub(super) fn number_pair(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
        lhs: Lhs,
        op: NumberOp,
    ) -> Result<Label, Refusal> {
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.new_label();
        let tag = self.req.layout.values.int32_tag;
        let (near, next) = match op {
            NumberOp::Arith { op, next } => (Near::Arith(op), next),
            NumberOp::Compare { cc } => {
                let strict = insn.opcode == Opcode::TestEqualStrict;
                (
                    Near::Compare { cc, strict },
                    self.label(insn.next_offset())?,
                )
            }
        };
        let equality = matches!(near, Near::Compare { cc: Cc::Eq, .. });
        let own = !equality && self.own_site(Own::Number);
        let other = match self.hint_word(insn)? {
            Some(cell) if own && self.take_site(Some(cell)) => {
                self.miss_at(miss, entry, insn)?;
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
            Some(cell) => {
                let label =
                    self.near_stub(insn.offset, None, Some((R::T1, cell)), near, next, None);
                self.miss_at(miss, entry, insn)?;
                label
            }
            None => {
                self.miss_at(miss, entry, insn)?;
                miss
            }
        };
        match lhs {
            Lhs::Slot(s) => {
                self.ops.ld_slot(R::T0, s)?;
                self.ops.is_int32_pair(R::T0, R::Acc, tag, other)?;
            }
            Lhs::Int32(n) => {
                self.ops.mov_imm(R::T0, tag | u64::from(n as u32))?;
                self.ops.is_int32(R::Acc, tag, other)?;
            }
        }
        Ok(miss)
    }

    /// `MulSmi n, slot`, and `Negate slot` with `n` = -1: the product of the int32 `n` and the
    /// accumulator. For -1 it is `-x` for every number, and the int32 path misses for each result
    /// that is no int32 (the -0 of 0, and 2^31). The hint of a double operand is the one of the
    /// binary operators (`profile::NUMBER_OPERAND`).
    pub(super) fn product(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
        n: i32,
    ) -> Result<(), Refusal> {
        let tag = self.req.layout.values.int32_tag;
        let next = self.label(insn.next_offset())?;
        let op = NumberOp::Arith { op: FOp::Mul, next };
        let miss = self.number_pair(insn, miss, Lhs::Int32(n), op)?;
        Ok(self.ops.mul32(R::Acc, R::T0, R::Acc, tag, miss)?)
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
        let lhs = Lhs::Slot(self.slot(insn.operand(0)));
        let miss = self.number_pair(insn, miss, lhs, NumberOp::Arith { op, next })?;
        match op {
            FOp::Add => self.ops.add32_ovf(R::Acc, R::T0, R::Acc, tag, miss)?,
            FOp::Sub => self.ops.sub32_ovf(R::Acc, R::T0, R::Acc, tag, miss)?,
            FOp::Mul => self.ops.mul32(R::Acc, R::T0, R::Acc, tag, miss)?,
            FOp::Div => self.ops.jmp(miss)?,
        }
        Ok(())
    }

    /// `x == null`, `x === undefined` and so on: an equality test right after the load of null or
    /// undefined into the accumulator. An object is the common left operand, so the body tests for
    /// it and not for 2 int32: false, with the hints of T0 (NULLISH and RECEIVER) set. Each other
    /// pair, and another accumulator (a jump to the test), goes to the shared routine. False, and
    /// no code, for every other test.
    pub(super) fn null_test(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<bool, Refusal> {
        let (v, h, n) = (
            self.req.layout.values,
            self.req.layout.heap,
            self.req.layout.number,
        );
        let null = match self.last {
            Some(Opcode::LdaNull) => v.null,
            Some(Opcode::LdaUndefined) => v.undefined,
            _ => return Ok(false),
        };
        let Some(cell) = self.hint_word(insn)? else {
            return Ok(false);
        };
        let strict = insn.opcode == Opcode::TestEqualStrict;
        let near = Near::Compare { cc: Cc::Eq, strict };
        let next = self.label(insn.next_offset())?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.new_label();
        let other = self.near_stub(insn.offset, None, Some((R::T1, cell)), near, next, None);
        self.miss_at(miss, entry, insn)?;
        let s = self.slot(insn.operand(0));
        self.ops.ld_slot(R::T0, s)?;
        self.ops.cmp_imm(R::Acc, null)?;
        self.ops.jcc(Cc::Ne, other)?;
        self.ops.is_cell(R::T0, v.not_cell_mask, other)?;
        self.ops
            .kind_outside(R::T0, h.kind_off, h.kind_object, h.kind_object_last, other)?;
        self.ops.ld_ic(R::T1, cell)?;
        for hint in [n.nullish_hint, n.receiver_hint] {
            self.ops.jz_bit(R::T1, hint.trailing_zeros(), miss)?;
        }
        self.ops.mov_imm(R::Acc, v.false_)?;
        if let Some((_, no)) = self.fused_jump(insn)? {
            self.ops.jmp(no)?;
        }
        Ok(true)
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
                self.arith(op, next)?;
            }
            NumberOp::Compare { cc } => {
                let insn = decode_at(self.req.bytecode, off).map_err(|_| Refusal::Bytecode(off))?;
                let (yes, no) = (self.new_label(), self.new_label());
                self.two_doubles(n.compare_hint, miss)?;
                self.ops.f_jcc(cc, F::F0, F::F1, yes)?;
                self.ops.jmp(no)?;
                self.bool_ways(&insn, yes, no)?;
            }
        }
        Ok(())
    }

    /// acc = the Value of F0 `op` F1, then the jump to `next`.
    pub(super) fn arith(&mut self, op: FOp, next: Label) -> Result<(), Refusal> {
        self.ops.f_op(op, F::F0, F::F1)?;
        if self.req.tests.slot_bias != 0 {
            self.ops.f_op(FOp::Add, F::F0, F::F0)?;
        }
        let bits = self.number_bits();
        Ok(self.ops.box_f(R::Acc, F::F0, bits, next)?)
    }

    /// F0 and F1 = the doubles of T0 and the accumulator; `hint` is set in T1.
    pub(super) fn two_doubles(&mut self, hint: u32, miss: Label) -> Result<(), Refusal> {
        let offset = self.req.layout.number.double_offset;
        self.ops.jz_bit(R::T1, hint.trailing_zeros(), miss)?;
        self.ops.num_to_f(F::F0, R::T0, offset, miss)?;
        self.ops.num_to_f(F::F1, R::Acc, offset, miss)?;
        Ok(())
    }

    /// An equality test (`==`, or `===` for `strict`) of 2 values that are not 2 int32, before
    /// [`Emitter::two_doubles`]: T0 and the accumulator are the values, T1 has the hints. It goes
    /// on after it for 2 numbers (`NaN === NaN` is false, `-0 === 0` is true) and for a pair that
    /// the double test then misses (the hole).
    ///
    /// ```text
    ///  the pair                               the hint bit      the result
    ///  2 strings: the same cell               ATOM or STRING    true
    ///             2 atoms                     ATOM              false (an atom is unique)
    ///             another length              STRING            false
    ///             else                        -                 miss (the text compare)
    ///  2 objects, 2 symbols, 2 booleans       its class         the same bits
    ///  null or undefined, on both sides       NULLISH           `==`: true; `===`: the same bits
    ///  null or undefined, and an object       both classes      false
    ///  null or undefined, and another value   OTHER             false
    ///  another mix (`===`)                    OTHER             false; a BigInt pair misses
    ///  another mix (`==`)                     -                 miss (it converts)
    /// ```
    pub(super) fn eq_test(
        &mut self,
        strict: bool,
        yes: Label,
        no: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        let (v, h, n, w) = (
            self.req.layout.values,
            self.req.layout.heap,
            self.req.layout.number,
            self.req.layout.shared.string,
        );
        let last = self.req.layout.length.kind_last;
        let length = i64::from(self.req.layout.length.string_length);
        let object = [h.kind_object, h.kind_object_last];
        let bit = |mask: u32| mask.trailing_zeros();
        let [immediate, no_string, no_object, no_symbol, text] = [0; 5].map(|_| self.new_label());
        let [
            same_bits,
            other_false,
            null_rhs,
            null_lhs,
            null_other,
            booleans,
            both_bool,
            end,
        ] = [0; 8].map(|_| self.new_label());
        // Another class on the 2 sides: `===` is false, `==` converts.
        let mixed = if strict { other_false } else { miss };

        self.ops.is_cell(R::T0, v.not_cell_mask, immediate)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, immediate)?;
        // 2 cells.
        self.ops.is_string(R::T0, h.kind_off, last, no_string)?;
        self.ops.is_string(R::Acc, h.kind_off, last, mixed)?;
        for r in [(R::T2, R::T0), (R::T3, R::Acc)] {
            self.ops.ld(r.0, Base::R(r.1), i64::from(w.flags_word))?;
        }
        self.ops.jz_bit(R::T2, w.atom_bit, text)?;
        self.ops.jz_bit(R::T3, w.atom_bit, text)?;
        self.ops.jz_bit(R::T1, bit(w.atom_hint), miss)?;
        self.ops.jmp(same_bits)?;
        self.ops.bind(text)?;
        self.ops.jz_bit(R::T1, bit(w.string_hint), miss)?;
        self.ops.cmp(R::T0, R::Acc)?;
        self.ops.jcc(Cc::Eq, yes)?;
        self.ops.ld(R::T2, Base::R(R::T0), length)?;
        self.ops.ld(R::T3, Base::R(R::Acc), length)?;
        self.ops.cmp32(R::T2, R::T3)?;
        self.ops.jcc(Cc::Ne, no)?;
        self.ops.jmp(miss)?;

        self.ops.bind(no_string)?;
        self.ops
            .kind_outside(R::T0, h.kind_off, object[0], object[1], no_object)?;
        self.ops
            .kind_outside(R::Acc, h.kind_off, object[0], object[1], mixed)?;
        self.ops.jz_bit(R::T1, bit(n.receiver_hint), miss)?;
        self.ops.bind(same_bits)?;
        self.ops.cmp(R::T0, R::Acc)?;
        self.ops.jcc(Cc::Eq, yes)?;
        self.ops.jmp(no)?;

        self.ops.bind(no_object)?;
        self.ops
            .is_kind(R::T0, h.kind_off, h.kind_symbol, no_symbol)?;
        self.ops.is_kind(R::Acc, h.kind_off, h.kind_symbol, mixed)?;
        self.ops.jz_bit(R::T1, bit(n.symbol_hint), miss)?;
        self.ops.jmp(same_bits)?;

        // T0 is a BigInt: 2 of them compare by their value.
        self.ops.bind(no_symbol)?;
        self.ops.is_kind(R::Acc, h.kind_off, h.kind_bigint, mixed)?;
        self.ops.jmp(miss)?;

        self.ops.bind(other_false)?;
        self.ops.jz_bit(R::T1, bit(n.other_hint), miss)?;
        self.ops.jmp(no)?;

        // A side is no cell. null or undefined first.
        self.ops.bind(immediate)?;
        for null in [v.null, v.undefined] {
            self.ops.cmp_imm(R::Acc, null)?;
            self.ops.jcc(Cc::Eq, null_rhs)?;
        }
        for null in [v.null, v.undefined] {
            self.ops.cmp_imm(R::T0, null)?;
            self.ops.jcc(Cc::Eq, null_lhs)?;
        }
        // No null and no undefined, and a side is no cell: a cell on the other side is a mix.
        self.ops.is_cell(R::T0, v.not_cell_mask, booleans)?;
        self.ops.jmp(mixed)?;
        self.ops.bind(booleans)?;
        let (acc_immediate, t0_bool) = (self.new_label(), self.new_label());
        self.ops.is_cell(R::Acc, v.not_cell_mask, acc_immediate)?;
        self.ops.jmp(mixed)?;
        self.ops.bind(acc_immediate)?;
        for value in [v.true_, v.false_] {
            self.ops.cmp_imm(R::T0, value)?;
            self.ops.jcc(Cc::Eq, t0_bool)?;
        }
        for value in [v.true_, v.false_] {
            self.ops.cmp_imm(R::Acc, value)?;
            self.ops.jcc(Cc::Eq, mixed)?;
        }
        self.ops.jmp(end)?;
        self.ops.bind(t0_bool)?;
        for value in [v.true_, v.false_] {
            self.ops.cmp_imm(R::Acc, value)?;
            self.ops.jcc(Cc::Eq, both_bool)?;
        }
        self.ops.jmp(mixed)?;
        self.ops.bind(both_bool)?;
        self.ops.jz_bit(R::T1, bit(n.boolean_hint), miss)?;
        self.ops.jmp(same_bits)?;

        // The accumulator is null or undefined. The other side goes on in T0.
        let both_null = self.new_label();
        self.ops.bind(null_rhs)?;
        for null in [v.null, v.undefined] {
            self.ops.cmp_imm(R::T0, null)?;
            self.ops.jcc(Cc::Eq, both_null)?;
        }
        self.ops.jmp(null_other)?;
        self.ops.bind(both_null)?;
        self.ops.jz_bit(R::T1, bit(n.nullish_hint), miss)?;
        self.ops.jmp(if strict { same_bits } else { yes })?;
        self.ops.bind(null_lhs)?;
        self.ops.mov(R::T0, R::Acc)?;
        self.ops.bind(null_other)?;
        self.ops.is_cell(R::T0, v.not_cell_mask, other_false)?;
        self.ops
            .kind_outside(R::T0, h.kind_off, object[0], object[1], other_false)?;
        self.ops.jz_bit(R::T1, bit(n.nullish_hint), miss)?;
        self.ops.jz_bit(R::T1, bit(n.receiver_hint), miss)?;
        self.ops.jmp(no)?;
        Ok(self.ops.bind(end)?)
    }
}

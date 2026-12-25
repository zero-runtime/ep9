//! The inline number paths of T1 S6 head 2: `Add`, `Sub`, `Mul`, `Div` and the 6 compares on 2
//! numbers that are not 2 int32 (in T0 the double arms of `binop_fast`, `relational_fast` and
//! `TestEqualStrict`), the int32 `Mul`, `MulSmi` and `Negate` (a product with a constant), the
//! other pairs of `TestEqual` and `TestEqualStrict` that T0 answers with no call, and the results of
//! 2 int32 that are no int32.
//!
//! ```text
//!  T0 = the left operand
//!  2 int32?                       Add, Sub: the int32 operation of `templates/inline.rs`
//!                                 Mul: the int32 product
//!                                 Div: the quotient of the 2 doubles, when it is an int32
//!                                 an overflow, -0, a fraction: OVERFLOW
//!  OVERFLOW (a cold block of the site, or the shared routine of the operator, `Emitter::wide_pair`):
//!  T1 = IC word 2s+1 (the hints)  the INT32_OVERFLOW bit is set, else miss (T0 records it)
//!  acc = the Value of the result  2 int32 are exact as doubles, and the result is rounded 1 time
//!  NUMBER (a cold block of the site, or the shared routine of the operator):
//!  T1 = IC word 2s+1 (the hints)  the NUMBER bit is set, else miss
//!  F0, F1 = the operands          an int32 converts, a double is unboxed, else miss
//!  F0 = F0 op F1
//!  acc = the Value of F0          as `Value::number`; go to the next instruction
//!                                 (a compare: the boolean, and the jump of `fused_jump`)
//!
//!  before the hint test of the 2 equality tests (`Emitter::eq_test`): strings, objects, symbols,
//!  null or undefined, booleans, a mix, each one with its own hint bit; 2 objects, 2 atoms and 2
//!  symbols in a block of the site (`Emitter::same_block`)
//!  `x == null` and so on (`Emitter::null_test`): an object is the case in line
//!
//!  miss = family_number: the T0 body, which records
//! ```
//!
//! **No feedback write (H38 R11).** T0 records the NUMBER hint for such a pair at each
//! execution, and its record stores only a new bit (`profile::adds_bit`). So the inline path
//! runs when the bit is set already: then T0 writes nothing too. The first pair of doubles at a
//! site takes the miss, which sets the bit. Under the feedback `ics_only` no bit is ever set, so
//! there each pair of doubles takes the miss. An int32 result has no record. The same holds for
//! the bits of a compare (`profile::nullish_pair_bits` for the null tests).
//!
//! **1 operand** (`Emitter::wide`). `AddSmi`, `SubSmi`, `Inc`, `Dec`, `>>> n`, `>>>`, `ToNumeric` and
//! `ToNumber` have the int32 operation in line and a cold block for the rest:
//!
//! ```text
//!  x + n, x - n, ++, --   the routine of Add with n on the left (x - 0 is x + -0)
//!  x >>> 0, x >>> y       2^31 and up: the bits as a u32, with the INT32_OVERFLOW bit
//!  x >>> n                a double: the ToInt32 of the shared routine, then the shift
//!  +x, x++ (ToNumeric)    a double stays, with the NUMBER bit
//! ```
//!
//! **Its own block or the shared one** (T1-SHARE). The first arithmetic and relational sites
//! of a function have their own block (`templates/shared.rs`, `own_sites`), so a small hot loop of
//! doubles pays no call; the sites after them call the routine of the operator. A division there has
//! no int32 path in line either (`Emitter::quotient`): the routine has the whole of it. An equality
//! test has a block of its own for the pairs that need no more than the compare of the 2 cells, and
//! calls the routine for each other pair (its tests are the largest).
//!
//! GC: no cell, no call. The doubles are in FP registers only inside this template (H38 R2).

use ep9_bytecode::{Instruction, Opcode, decode_at};
use ep9_masm::Label;

use super::shared::{Near, Own};
use super::{Cold, Emitter};
use crate::classes::Miss;
use crate::ops::{Base, Bit, Cc, F, FOp, NumberBits, R, ShiftOp};
use crate::request::Refusal;

/// What a number block does with its 2 doubles.
#[derive(Clone, Copy, Debug)]
pub(super) enum NumberOp {
    /// `acc = F0 op F1`, then the next instruction. A block of the site is entered at `go` with the 2
    /// doubles, or for `Div` with the quotient in F0.
    Arith { op: FOp, next: Label, go: Label },
    /// `acc = F0 cc F1`, then the next instruction, or where the jump after it goes.
    Compare { cc: Cc },
}

/// What a cold block of `Cold::Wide` does for an operand or a result that is no int32.
#[derive(Clone, Copy, Debug)]
pub(super) enum Wide {
    /// `acc = acc + x`: the shared routine of `Add` with T0 = the second field, the Value of `x`.
    Plus(i32, u64),
    /// `acc` = the u32 in the low half of the register, which is no int32.
    Unsigned(R),
    /// `acc = acc >>> n` for a double.
    Shift(u32),
    /// `acc` stays, a double.
    Number,
    /// 2 int32 whose result is no int32, at a site with a number block of its own: the 2 doubles, then
    /// the label in that block.
    Pair(Label),
    /// 2 int32 whose quotient, in F0, is no int32: the label that has its Value made.
    Quotient(Label),
    /// `acc = acc / n` for a double; the label is bound after the division.
    Divide(i32, Label),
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
    /// routine, or to the miss when the IC word is out of reach. Gives the way of 2 int32 whose
    /// result is no int32: the number block with a hint of its own, or the shared routine too.
    pub(super) fn number_pair(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
        lhs: Lhs,
        op: NumberOp,
    ) -> Result<Label, Refusal> {
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.new_label();
        let mut over = miss;
        let tag = self.req.layout.values.int32_tag;
        let (near, next) = match op {
            NumberOp::Arith { op, next, .. } => (Near::Arith(op), next),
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
        let constant = self.constant_here(insn);
        let start;
        let other = match self.hint_word(insn)? {
            Some(cell) if own && self.take_site(Some(cell)) => {
                self.miss_at(miss, entry, insn)?;
                start = self.constant_block(insn, constant);
                let label = self.new_label();
                self.cold.push(Cold::Number {
                    label,
                    off: insn.offset,
                    cell,
                    op,
                    miss,
                });
                if let NumberOp::Arith { go, .. } = op {
                    over = self.new_label();
                    self.cold.push(Cold::Wide {
                        label: over,
                        off: insn.offset,
                        cell,
                        op: Wide::Pair(go),
                        next,
                        miss,
                    });
                }
                label
            }
            Some(cell) => {
                start = self.constant_block(insn, constant);
                let label =
                    self.near_stub(insn.offset, None, Some((R::T1, cell)), near, next, None);
                self.miss_at(miss, entry, insn)?;
                if let NumberOp::Arith { .. } = op {
                    over = label;
                }
                // The own block of the first equality tests; a constant int32 is no cell.
                let cells = equality && !self.facts.int32;
                self.same_sites += u32::from(cells);
                if cells && self.same_sites <= self.req.layout.shared.own_sites {
                    let other = label;
                    let label = self.new_label();
                    self.cold.push(Cold::Same {
                        label,
                        off: insn.offset,
                        cell,
                        other,
                        miss,
                    });
                    label
                } else {
                    label
                }
            }
            None => {
                start = self.constant_block(insn, constant);
                self.miss_at(miss, entry, insn)?;
                miss
            }
        };
        match lhs {
            // The load of the constant loaded T0 in its place.
            Lhs::Slot(_) if constant.is_some() => {
                self.ops.is_int32(R::T0, tag, start.unwrap_or(other))?;
            }
            Lhs::Slot(s) => {
                self.ops.ld_slot(R::T0, s)?;
                if self.facts.int32 {
                    self.ops.is_int32(R::T0, tag, other)?;
                } else {
                    self.ops.is_int32_pair(R::T0, R::Acc, tag, other)?;
                }
            }
            Lhs::Int32(n) => {
                self.ops.mov_imm(R::T0, tag | u64::from(n as u32))?;
                self.ops.is_int32(R::Acc, tag, other)?;
            }
        }
        Ok(over)
    }

    /// `LdaSmi n` or `LdaZero` right before a compare that jumps, where nothing else reads the constant:
    /// the text of this instruction is then the load of the left operand of the compare, which has the
    /// constant as an immediate. Another left operand gets the constant first
    /// ([`Emitter::constant_block`]). False, and no code, for another place.
    pub(super) fn constant_operand(&mut self, insn: &Instruction<'_>) -> Result<bool, Refusal> {
        use Opcode as O;
        let at = insn.next_offset();
        let test = decode_at(self.req.bytecode, at).map_err(|_| Refusal::Bytecode(at))?;
        let compare = matches!(
            test.opcode,
            O::TestLessThan
                | O::TestGreaterThan
                | O::TestLessThanOrEqual
                | O::TestGreaterThanOrEqual
                | O::TestEqual
                | O::TestEqualStrict
        );
        let leave = self.req.tests.leave_at == Some(at);
        if !compare || leave || self.is_join(at) || !self.unread_jump(&test)? {
            return Ok(false);
        }
        let n = match insn.opcode {
            O::LdaZero => 0,
            _ => insn.operand(0) as i32,
        };
        self.constant = Some((at, n));
        let s = self.slot(test.operand(0));
        self.ops.ld_slot(R::T0, s)?;
        Ok(true)
    }

    /// The constant that [`Emitter::constant_operand`] left for the compare `insn`.
    pub(super) fn constant_here(&self, insn: &Instruction<'_>) -> Option<i32> {
        let (at, n) = self.constant?;
        (at == insn.offset).then_some(n)
    }

    /// With a constant that is not in the accumulator: the block that loads it, and falls into the cold
    /// block that the caller pushes next ([`Cold::Constant`]).
    fn constant_block(&mut self, insn: &Instruction<'_>, n: Option<i32>) -> Option<Label> {
        let value = self.req.layout.values.int32_tag | u64::from(n? as u32);
        let label = self.new_label();
        self.cold.push(Cold::Constant {
            label,
            off: insn.offset,
            value,
        });
        Some(label)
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
        let go = self.new_label();
        let op = NumberOp::Arith {
            op: FOp::Mul,
            next,
            go,
        };
        let over = self.number_pair(insn, miss, Lhs::Int32(n), op)?;
        Ok(self.ops.mul32(R::Acc, R::T0, R::Acc, tag, over)?)
    }

    /// `Add`, `Sub`, `Mul`.
    pub(super) fn number_arith(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
        op: FOp,
    ) -> Result<(), Refusal> {
        let tag = self.req.layout.values.int32_tag;
        let next = self.label(insn.next_offset())?;
        let lhs = Lhs::Slot(self.slot(insn.operand(0)));
        let go = self.new_label();
        let over = self.number_pair(insn, miss, lhs, NumberOp::Arith { op, next, go })?;
        match op {
            FOp::Add => self.ops.add32_ovf(R::Acc, R::T0, R::Acc, tag, over)?,
            FOp::Sub => self.ops.sub32_ovf(R::Acc, R::T0, R::Acc, tag, over)?,
            FOp::Mul => self.ops.mul32(R::Acc, R::T0, R::Acc, tag, over)?,
            // It comes from [`Emitter::quotient`].
            FOp::Div => return Err(Refusal::Bytecode(insn.offset)),
        }
        Ok(())
    }

    /// `Div object, slot` and `DivSmi n, slot`: T0 / acc, and acc / n. The first number sites of a
    /// function ([`Emitter::own_site`]) have the int32 path in line and a block for each other pair; the
    /// others call the routine of the operator, which has all of it: a division takes longer than the
    /// call, and the site is about 4 times smaller.
    pub(super) fn quotient(&mut self, insn: &Instruction<'_>, miss: Miss) -> Result<(), Refusal> {
        let tag = self.req.layout.values.int32_tag;
        let by = (insn.opcode == Opcode::DivSmi).then(|| insn.operand(0) as i32);
        let next = self.label(insn.next_offset())?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        let own = self.own_site(Own::Number);
        let cell = self.hint_word(insn)?;
        let own = own && self.take_site(cell);
        match by {
            Some(n) => self.ops.mov_imm(R::T0, tag | u64::from(n as u32))?,
            None => {
                let s = self.slot(insn.operand(0));
                self.ops.ld_slot(R::T0, s)?;
            }
        }
        if let (Some(cell), false) = (cell, own) {
            self.ops.ld_ic(R::T1, cell)?;
            let to = self.near(Near::Divide { by: by.is_some() });
            self.ops.near_call(to)?;
            return Ok(self.ops.jcc(Cc::Ne, miss)?);
        }
        let (mut other, mut over) = (miss, miss);
        if let Some(cell) = cell {
            let go = self.new_label();
            (other, over) = (self.new_label(), self.new_label());
            let off = insn.offset;
            self.cold.push(match by {
                Some(n) => Cold::Wide {
                    label: other,
                    off,
                    cell,
                    op: Wide::Divide(n, go),
                    next,
                    miss,
                },
                None => Cold::Number {
                    label: other,
                    off,
                    cell,
                    op: NumberOp::Arith {
                        op: FOp::Div,
                        next,
                        go,
                    },
                    miss,
                },
            });
            self.cold.push(Cold::Wide {
                label: over,
                off,
                cell,
                op: Wide::Quotient(go),
                next,
                miss,
            });
        }
        let (a, b) = if by.is_some() {
            self.ops.is_int32(R::Acc, tag, other)?;
            (R::Acc, R::T0)
        } else {
            if self.facts.int32 {
                self.ops.is_int32(R::T0, tag, other)?;
            } else {
                self.ops.is_int32_pair(R::T0, R::Acc, tag, other)?;
            }
            (R::T0, R::Acc)
        };
        Ok(self.ops.div32(R::Acc, a, b, tag, over)?)
    }

    /// `Mod` and `ModSmi` on 2 int32: the remainder has the sign of the left operand, so for one that
    /// is not negative it is an int32 (no -0), and T0 records nothing (`ops::fast_binop`). A negative
    /// left operand, a zero on the right and a double go to the miss.
    pub(super) fn remainder(&mut self, insn: &Instruction<'_>, miss: Miss) -> Result<(), Refusal> {
        let tag = self.req.layout.values.int32_tag;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        if insn.opcode == Opcode::Mod {
            let s = self.slot(insn.operand(0));
            self.ops.ld_slot(R::T0, s)?;
            self.ops.is_int32_pair(R::T0, R::Acc, tag, miss)?;
            self.ops.cmp32_imm(R::T0, 0)?;
            self.ops.jcc(Cc::Lt, miss)?;
            self.ops.jz32(R::Acc, miss)?;
            return Ok(self.ops.rem32(R::Acc, R::T0, R::Acc, tag)?);
        }
        // The sign of the right operand has no effect. `Emitter::class_here`: it is not 0.
        let by = (insn.operand(0) as i32).unsigned_abs();
        self.ops.is_int32(R::Acc, tag, miss)?;
        self.ops.cmp32_imm(R::Acc, 0)?;
        self.ops.jcc(Cc::Lt, miss)?;
        if by.is_power_of_two() {
            let mask = (by - 1) as i32;
            return Ok(self.ops.bit32_imm(Bit::And, R::Acc, R::Acc, mask, tag)?);
        }
        self.ops.mov_imm(R::T1, tag | u64::from(by))?;
        Ok(self.ops.rem32(R::Acc, R::Acc, R::T1, tag)?)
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
        // The load before the test is the one way to it, but for a jump.
        if self.is_join(insn.offset) {
            self.ops.cmp_imm(R::Acc, null)?;
            self.ops.jcc(Cc::Ne, other)?;
        }
        self.ops.is_cell(R::T0, v.not_cell_mask, other)?;
        self.ops
            .kind_outside(R::T0, h.kind_off, h.kind_object, h.kind_object_last, other)?;
        self.ops.ld_ic(R::T1, cell)?;
        for hint in [n.nullish_hint, n.receiver_hint] {
            self.ops.jz_bit(R::T1, hint.trailing_zeros(), miss)?;
        }
        self.always_false(insn, false)?;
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

    /// The block of [`Cold::Same`]: T0 and the accumulator are the values. 2 objects, 2 atoms and 2
    /// symbols, with the hint of their pair set, are equal when they are the same cell
    /// ([`Emitter::eq_test`]), and 2 strings of another length are not equal; each other pair goes to
    /// `other`.
    pub(super) fn same_block(
        &mut self,
        off: u32,
        cell: u32,
        other: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, w) = (l.values, l.heap, l.shared.string);
        let object = [h.kind_object, h.kind_object_last];
        let [no_object, no_string, same, text] = [0; 4].map(|_| self.new_label());
        let insn = decode_at(self.req.bytecode, off).map_err(|_| Refusal::Bytecode(off))?;
        let ways = self.ways(&insn, false)?;
        self.ops.is_cell(R::T0, v.not_cell_mask, other)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, other)?;
        self.ops.ld_ic(R::T1, cell)?;
        self.ops
            .kind_outside(R::T0, h.kind_off, object[0], object[1], no_object)?;
        self.ops
            .kind_outside(R::Acc, h.kind_off, object[0], object[1], other)?;
        self.ops
            .jz_bit(R::T1, l.number.receiver_hint.trailing_zeros(), miss)?;
        self.ops.bind(same)?;
        self.ops.cmp(R::T0, R::Acc)?;
        self.ops.jcc(Cc::Eq, ways.yes)?;
        self.end_ways(ways, false)?;
        self.ops.bind(no_object)?;
        for (r, flags, no) in [(R::T0, R::T2, no_string), (R::Acc, R::T3, other)] {
            self.ops.is_string(r, h.kind_off, l.length.kind_last, no)?;
            self.ops.ld(flags, Base::R(r), i64::from(w.flags_word))?;
        }
        for flags in [R::T2, R::T3] {
            self.ops.jz_bit(flags, w.atom_bit, text)?;
        }
        self.ops.jz_bit(R::T1, w.atom_hint.trailing_zeros(), miss)?;
        self.ops.jmp(same)?;
        self.ops.bind(no_string)?;
        for r in [R::T0, R::Acc] {
            self.ops.is_kind(r, h.kind_off, h.kind_symbol, other)?;
        }
        self.ops
            .jz_bit(R::T1, l.number.symbol_hint.trailing_zeros(), miss)?;
        self.ops.jmp(same)?;
        self.ops.bind(text)?;
        self.ops
            .jz_bit(R::T1, w.string_hint.trailing_zeros(), miss)?;
        self.ops.cmp(R::T0, R::Acc)?;
        self.ops.jcc(Cc::Eq, ways.yes)?;
        for (r, length) in [(R::T0, R::T2), (R::Acc, R::T3)] {
            let at = i64::from(l.length.string_length);
            self.ops.ld(length, Base::R(r), at)?;
        }
        self.ops.cmp32(R::T2, R::T3)?;
        self.ops.jcc(Cc::Ne, ways.no)?;
        Ok(self.ops.jmp(miss)?)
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
            NumberOp::Arith { op, next, go } => {
                self.two_doubles(n.binary_hint, miss)?;
                self.arith(op, Some(go), next)?;
            }
            NumberOp::Compare { cc } => {
                let insn = decode_at(self.req.bytecode, off).map_err(|_| Refusal::Bytecode(off))?;
                let ways = self.ways(&insn, false)?;
                self.two_doubles(n.compare_hint, miss)?;
                self.ops.f_jcc(cc, F::F0, F::F1, ways.yes)?;
                self.end_ways(ways, false)?;
            }
        }
        Ok(())
    }

    /// acc = the Value of F0 `op` F1, then the jump to `next`. `go` is bound where a block with the 2
    /// doubles comes in, or for `Div` one with the quotient in F0.
    pub(super) fn arith(&mut self, op: FOp, go: Option<Label>, next: Label) -> Result<(), Refusal> {
        let quotient = op == FOp::Div;
        if let Some(go) = go.filter(|_| !quotient) {
            self.ops.bind(go)?;
        }
        self.ops.f_op(op, F::F0, F::F1)?;
        if let Some(go) = go.filter(|_| quotient) {
            self.ops.bind(go)?;
        }
        if self.req.tests.slot_bias != 0 {
            self.ops.f_op(FOp::Add, F::F0, F::F0)?;
        }
        let bits = self.number_bits();
        Ok(self.ops.box_num(R::Acc, F::F0, bits, next)?)
    }

    /// The first part of the shared routine of `op`: 2 int32 whose result is no int32. T1 has the
    /// hints, and the hint of such a pair is another one than that of 2 numbers. Goes to `go` with the
    /// 2 doubles, and goes on after it for another pair.
    pub(super) fn wide_pair(&mut self, go: Label, miss: Label) -> Result<(), Refusal> {
        let tag = self.req.layout.values.int32_tag;
        let other = self.new_label();
        self.ops.is_int32_pair(R::T0, R::Acc, tag, other)?;
        self.wide_doubles(go, miss)?;
        Ok(self.ops.bind(other)?)
    }

    /// F0, F1 = the int32 in T0 and in the accumulator, when T1 has the hint of a result that is no
    /// int32; then the jump to `go`, which has the operation. An int32 has at most 32 bits, so the sum
    /// is exact, and the product is rounded 1 time.
    fn wide_doubles(&mut self, go: Label, miss: Label) -> Result<(), Refusal> {
        let overflow = self.req.layout.number.overflow_hint;
        self.ops.jz_bit(R::T1, overflow.trailing_zeros(), miss)?;
        self.ops.int_to_f(F::F0, R::T0, false)?;
        self.ops.int_to_f(F::F1, R::Acc, false)?;
        Ok(self.ops.jmp(go)?)
    }

    /// The operators with 1 operand in the accumulator whose operand or result can be another
    /// number: the int32 path of T0, and a cold block for the rest (`Cold::Wide`). And the back edge:
    /// 1 budget unit, then the loop head or the poll. False, and no code, for another opcode, and when
    /// the IC word is out of reach.
    pub(super) fn wide(&mut self, insn: &Instruction<'_>, miss: Miss) -> Result<bool, Refusal> {
        use Opcode as O;
        let (v, n) = (self.req.layout.values, self.req.layout.number);
        let tag = v.int32_tag;
        let plus = |x: i32| Wide::Plus(x, tag | u64::from(x as u32));
        let op = match insn.opcode {
            O::Inc => plus(1),
            O::Dec => plus(-1),
            O::AddSmi => plus(insn.operand(0) as i32),
            // `x - 0` is `x + -0`: 0 would give 0 for -0.
            O::SubSmi if insn.operand(0) == 0 => {
                Wide::Plus(0, (-0.0f64).to_bits().wrapping_add(n.double_offset))
            }
            O::SubSmi => {
                let x = (insn.operand(0) as i32).checked_neg();
                plus(x.ok_or(Refusal::Bytecode(insn.offset))?)
            }
            O::ShiftRightLogicalSmi => Wide::Shift(insn.operand(0) as u32 & 31),
            O::ShiftRightLogical => Wide::Unsigned(R::T0),
            O::ToNumeric | O::ToNumber => Wide::Number,
            O::JumpLoop => {
                let target = insn.jump_target().ok_or(Refusal::Bytecode(insn.offset))?;
                let slot = Self::slot_operand(insn)?;
                let (head, poll) = (self.label(target)?, self.new_label());
                self.ops
                    .budget_loop(self.req.layout.cx_budget, head, poll)?;
                self.cold.push(Cold::Poll {
                    label: poll,
                    off: insn.offset,
                    slot,
                    target,
                });
                return Ok(true);
            }
            _ => return Ok(false),
        };
        let Some(cell) = self.hint_word(insn)? else {
            return Ok(false);
        };
        let next = self.label(insn.next_offset())?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        let block = |e: &mut Self, op: Wide| {
            let label = e.new_label();
            e.cold.push(Cold::Wide {
                label,
                off: insn.offset,
                cell,
                op,
                next,
                miss,
            });
            label
        };
        match op {
            Wide::Plus(x, _) => {
                self.near(Near::Arith(FOp::Add));
                let other = block(self, op);
                self.ops.is_int32(R::Acc, tag, other)?;
                self.ops.add32_imm_ovf(R::Acc, R::Acc, x, tag, other)?;
            }
            Wide::Shift(by) => {
                self.near(Near::Int32 { pair: false });
                let other = block(self, op);
                self.ops.is_int32(R::Acc, tag, other)?;
                // Only a shift by 0 has a result that is no int32.
                let over = if by == 0 {
                    block(self, Wide::Unsigned(R::Acc))
                } else {
                    miss
                };
                self.ops.shr32_imm(R::Acc, R::Acc, by, tag, over)?;
            }
            Wide::Unsigned(_) => {
                let s = self.slot(insn.operand(0));
                self.ops.ld_slot(R::T0, s)?;
                self.ops.is_int32_pair(R::T0, R::Acc, tag, miss)?;
                let over = block(self, op);
                self.ops
                    .shift32(ShiftOp::RightLogical, R::Acc, R::T0, R::Acc, tag, over)?;
            }
            Wide::Number => {
                let other = block(self, op);
                self.ops.is_int32(R::Acc, tag, other)?;
            }
            // They come from another template.
            Wide::Pair(_) | Wide::Quotient(_) | Wide::Divide(..) => {
                return Err(Refusal::Bytecode(insn.offset));
            }
        }
        Ok(true)
    }

    /// The block of [`Cold::Wide`]. Nothing changes before the last miss.
    pub(super) fn wide_block(
        &mut self,
        cell: u32,
        op: Wide,
        next: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        let (tag, n) = (self.req.layout.values.int32_tag, self.req.layout.number);
        self.ops.ld_ic(R::T1, cell)?;
        match op {
            Wide::Plus(_, x) => {
                self.ops.mov_imm(R::T0, x)?;
                let to = self.near(Near::Arith(FOp::Add));
                self.ops.near_call(to)?;
                self.ops.jcc(Cc::Eq, next)?;
                self.ops.jmp(miss)?;
            }
            Wide::Unsigned(r) => {
                self.ops
                    .jz_bit(R::T1, n.overflow_hint.trailing_zeros(), miss)?;
                self.unsigned(r, next)?;
            }
            Wide::Shift(by) => {
                let to = self.near(Near::Int32 { pair: false });
                self.ops.near_call(to)?;
                self.ops.jcc(Cc::Ne, miss)?;
                // The operand is converted, so no miss from here on. The hint of a double operand
                // is the one that the routine tested, for each result.
                let over = self.new_label();
                self.ops.shr32_imm(R::Acc, R::Acc, by, tag, over)?;
                self.ops.jmp(next)?;
                self.ops.bind(over)?;
                if by == 0 {
                    self.unsigned(R::Acc, next)?;
                }
            }
            Wide::Number => {
                self.ops
                    .jz_bit(R::T1, n.binary_hint.trailing_zeros(), miss)?;
                self.ops.is_no_number(R::Acc, n.double_offset, next)?;
                self.ops.jmp(miss)?;
            }
            Wide::Pair(go) => self.wide_doubles(go, miss)?,
            Wide::Quotient(go) => {
                self.ops
                    .jz_bit(R::T1, n.overflow_hint.trailing_zeros(), miss)?;
                self.ops.jmp(go)?;
            }
            // A division by a constant: the double of `n` needs no conversion.
            Wide::Divide(by, go) => {
                self.ops
                    .jz_bit(R::T1, n.binary_hint.trailing_zeros(), miss)?;
                self.ops.num_to_f(F::F0, R::Acc, n.double_offset, miss)?;
                self.ops.mov_imm(R::T0, f64::from(by).to_bits())?;
                self.ops.raw_to_f(F::F1, R::T0)?;
                self.arith(FOp::Div, Some(go), next)?;
            }
        }
        Ok(())
    }

    /// acc = the Value of the u32 in `r`, which is no int32; then the jump to `next`.
    fn unsigned(&mut self, r: R, next: Label) -> Result<(), Refusal> {
        self.ops.int_to_f(F::F0, r, true)?;
        let offset = self.req.layout.number.double_offset;
        self.ops.box_wide(R::Acc, F::F0, offset)?;
        Ok(self.ops.jmp(next)?)
    }

    /// F0 and F1 = the doubles of T0 and the accumulator; `hint` is set in T1.
    pub(super) fn two_doubles(&mut self, hint: u32, miss: Label) -> Result<(), Refusal> {
        let offset = self.req.layout.number.double_offset;
        self.ops.jz_bit(R::T1, hint.trailing_zeros(), miss)?;
        Ok(self.ops.pair_to_f(R::T0, R::Acc, offset, miss)?)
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

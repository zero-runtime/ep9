//! The inline number paths of T1 S6 head 2: `Add`, `Sub`, `Mul` and `Div` on 2 numbers that are
//! not 2 int32 (in T0 the double arm of `binop_fast`), and the int32 `Mul`.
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
//!
//!  miss = family_number: the T0 body, which records
//! ```
//!
//! **No feedback write (H38 R11).** T0 records the NUMBER hint for such a pair at each
//! execution, and its record stores only a new bit (`profile::adds_bit`). So the inline path
//! runs when the bit is set already: then T0 writes nothing too. The first pair of doubles at a
//! site takes the miss, which sets the bit. Under the feedback `ics_only` no bit is ever set, so
//! there each pair of doubles takes the miss. An int32 product that fits has no record.
//!
//! GC: no cell, no call. The doubles are in FP registers only inside this template (H38 R2).

use ep9_bytecode::Instruction;
use ep9_masm::Label;

use super::{Cold, Emitter};
use crate::classes::Miss;
use crate::ops::{F, FOp, NumberBits, R};
use crate::request::Refusal;

/// What a number block does with its 2 doubles.
#[derive(Clone, Copy, Debug)]
pub(super) enum NumberOp {
    /// `acc = F0 op F1`, then the next instruction.
    Arith { op: FOp, next: Label },
}

impl Emitter<'_, '_> {
    /// True when `insn` gets 1 more inline path with an IC word: the word is in the reach of the
    /// data register and the function is below its site cap.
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
        self.ops.is_int32(R::T0, tag, other)?;
        self.ops.is_int32(R::Acc, tag, other)?;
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
        cell: u32,
        op: NumberOp,
        miss: Label,
    ) -> Result<(), Refusal> {
        let n = self.req.layout.number;
        let hint = match op {
            NumberOp::Arith { .. } => n.binary_hint,
        };
        debug_assert!(hint.is_power_of_two());
        self.ops.ld_ic(R::T1, cell)?;
        self.ops.jz_bit(R::T1, hint.trailing_zeros(), miss)?;
        self.ops.num_to_f(F::F0, R::T0, n.double_offset, miss)?;
        self.ops.num_to_f(F::F1, R::Acc, n.double_offset, miss)?;
        match op {
            NumberOp::Arith { op, next } => {
                self.ops.f_op(op, F::F0, F::F1)?;
                if self.req.tests.slot_bias != 0 {
                    self.ops.f_op(FOp::Add, F::F0, F::F0)?;
                }
                let bits = self.number_bits();
                self.ops.box_f(R::Acc, F::F0, bits, next)?;
            }
        }
        Ok(())
    }
}

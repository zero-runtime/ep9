//! The control seams of form N (H38 D2; the S4 design, section 5).
//!
//! | Seam | Opcodes | Code |
//! |---|---|---|
//! | return | `Return` | the accumulator stays; jump to the shared epilogue (`leave_record`) |
//! | throw | `Throw` | `throw(off, acc)` (always 0), then `acc = unwind_frame(off)`, then the leave seam |
//! | throw, step form | `ReThrow` | `step1` (its result is always 0), then the step result 0 block |
//! | call | the `Call*` opcodes of `call_any` | `record_call(off, slot)`, then `call_any(off, undefined)`; 0 goes to the throw seam |
//! | construct | `Construct` | `construct(off, acc)`, then the step result rule (`Emitter::step_call`) |
//!
//! The resume seam has no form N code. The enter seam is `Emitter::enter_seam`.

use ep9_bytecode::{Instruction, Opcode};

use super::{Cold, Emitter};
use crate::classes::Seam;
use crate::ops::{Arg, Cc, R};
use crate::request::Refusal;

impl Emitter<'_, '_> {
    pub(super) fn seam(&mut self, insn: &Instruction<'_>, seam: Seam) -> Result<(), Refusal> {
        let rt = self.req.layout.rt;
        let off = insn.offset;
        match seam {
            Seam::Return => {
                let epilogue = self.epilogue;
                self.ops.jmp(epilogue)?;
            }
            Seam::Throw if insn.opcode == Opcode::ReThrow => self.step_call(rt.step1, insn)?,
            Seam::Throw => {
                self.call(rt.throw, off, Arg::R(R::Acc))?;
                self.throw_seam(off)?;
            }
            Seam::Call { record } => {
                let throw = self.new_label();
                let operand = if record {
                    let slot = Self::slot_operand(insn)?;
                    self.call(rt.record_call, off, Arg::Imm(u64::from(slot)))?;
                    self.ops.cmp_imm(R::Acc, 0)?;
                    self.ops.jcc(Cc::Eq, throw)?;
                    // A `Call*` opcode reads no accumulator (its operand is new.target only
                    // for `Construct`); the record result is not a Value of the function.
                    Arg::Imm(self.req.layout.values.undefined)
                } else {
                    Arg::R(R::Acc)
                };
                self.call(rt.call_any, off, operand)?;
                self.ops.cmp_imm(R::Acc, 0)?;
                self.ops.jcc(Cc::Eq, throw)?;
                self.cold.push(Cold::Throw { label: throw, off });
            }
            Seam::Construct => self.step_call(rt.construct, insn)?,
        }
        Ok(())
    }
}

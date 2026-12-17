//! The control seams of forms N and T (H38 D2; the S4 design, section 5).
//!
//! | Seam | Opcodes | Form N | Form T |
//! |---|---|---|---|
//! | return | `Return` | the accumulator stays; jump to the shared epilogue (`leave_record`) | `Emitter::return_t`: the jump to the frame's return pc with its caller fp |
//! | throw | `Throw` | `throw(off, acc)` (always 0), then `acc = unwind_frame(off)`, then the leave seam | the same with `unwind(off)` (the full walk) |
//! | throw, step form | `ReThrow` | `step1` (its result is always 0), then the step result 0 block | the same |
//! | call | the `Call*` opcodes of `call_any` | `record_call(off, slot)`, then `call_any(off, undefined)`; 0 goes to the throw seam | `call_push(off, P)` (it records): not 0 is the accumulator; 0 is the `Resume` block |
//! | construct | `Construct` | `construct(off, acc)`, then the step result rule (`Emitter::step_call`) | `Cx.out_acc = acc` (new.target), then as the call |
//!
//! The resume seam of form T is the pad P of a `Resume` block. The enter seam is
//! `Emitter::enter_seam`.

use ep9_bytecode::{Instruction, Opcode};

use super::{Cold, Emitter};
use crate::classes::Seam;
use crate::ops::{Arg, Base, Cc, R};
use crate::request::Refusal;

impl Emitter<'_, '_> {
    pub(super) fn seam(&mut self, insn: &Instruction<'_>, seam: Seam) -> Result<(), Refusal> {
        let rt = self.req.layout.rt;
        let off = insn.offset;
        if self.threaded() {
            match seam {
                Seam::Return => return Ok(self.return_t()?),
                Seam::Call { .. } => return self.call_t(insn, false),
                Seam::Construct => return self.call_t(insn, true),
                // The throw seams differ only in their walk (`Emitter::throw_seam`).
                Seam::Throw => {}
            }
        }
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

    /// The call and construct seams of form T: `call_push(off, P)` with P the pad of a cold
    /// `Resume` block (a construct passes new.target in `Cx.out_acc`). Not 0: the call ran to
    /// its end and the result is the accumulator at the next instruction. 0: the `Resume` block
    /// (a callee frame was pushed, or a throw found its handler).
    fn call_t(&mut self, insn: &Instruction<'_>, construct: bool) -> Result<(), Refusal> {
        let l = self.req.layout;
        let off = insn.offset;
        if construct {
            self.ops.st(R::Acc, Base::Cx, i64::from(l.cx_out_acc))?;
        }
        let pad = self.new_label();
        self.ops.addr(R::T0, pad)?;
        self.call(l.rt.call_push, off, Arg::R(R::T0))?;
        let zero = self.new_label();
        self.ops.cmp_imm(R::Acc, 0)?;
        self.ops.jcc(Cc::Eq, zero)?;
        let next = insn.next_offset();
        self.label(next)?;
        self.cold.push(Cold::Resume {
            label: zero,
            off,
            pad,
            next,
        });
        Ok(())
    }
}

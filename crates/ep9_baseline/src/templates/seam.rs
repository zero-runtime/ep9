//! The control seams of forms N and T (H38 D2; the S4 design, section 5).
//!
//! | Seam | Opcodes | Form N | Form T |
//! |---|---|---|---|
//! | return | `Return` | the accumulator stays; jump to the shared epilogue (`leave_record`) | the return exit (`Emitter::return_exit`): the jump to the frame's return pc with its caller fp, direct when the caller is form T code |
//! | throw | `Throw` | `throw(off, acc)` (always 0), then `acc = unwind_frame(off)`, then the leave seam | the same with `unwind(off)` (the full walk) |
//! | throw, step form | `ReThrow` | `step1` (its result is always 0), then the step result 0 block | the same |
//! | call | the `Call*` opcodes of `call_any` | `record_call(off, slot)`, then `call_any(off, undefined)`; 0 goes to the throw seam | the direct call (`Emitter::call_direct`); its slow way is `call_push(off, P)` (it records): not 0 is the accumulator; 0 is a pushed frame or a handler |
//! | construct | `Construct` | `construct(off, acc)`, then the step result rule (`Emitter::step_call`) | `Cx.out_acc = acc` (new.target), then as the call: the direct construct (`templates/construct.rs`), whose slow way is `call_push` |
//!
//! The resume seam of form T is the pad P of `Emitter::resume_point`. The enter seam is
//! `Emitter::enter_seam`.

use ep9_bytecode::{Instruction, Opcode};

use ep9_masm::Label;

use super::{Cold, Emitter};
use crate::classes::Seam;
use crate::ops::{Arg, Base, Cc, OpResult, R};
use crate::request::Refusal;

impl Emitter<'_, '_> {
    pub(super) fn seam(&mut self, insn: &Instruction<'_>, seam: Seam) -> Result<(), Refusal> {
        let rt = self.req.layout.rt;
        let off = insn.offset;
        if self.threaded() {
            match seam {
                Seam::Return => return Ok(self.return_t(insn)?),
                Seam::Call { .. } => {
                    return match self.direct_site(insn) {
                        Some((word, args)) => self.call_direct(insn, word, &args),
                        None => self.call_t(insn, false),
                    };
                }
                Seam::Construct => {
                    return match self.construct_site(insn) {
                        Some((word, args)) => self.construct_direct(insn, word, &args),
                        None => self.call_t(insn, true),
                    };
                }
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
        self.push_call(off, pad)?;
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

    /// `acc = call_push(off, P)` with P the pad of a way back (`Emitter::resume_point`).
    pub(super) fn push_call(&mut self, off: u32, pad: Label) -> OpResult {
        self.ops.addr(R::T0, pad)?;
        self.call(self.req.layout.rt.call_push, off, Arg::R(R::T0))
    }

    /// The direct call of `insn`: the site word of entry 23 (`CallFrameFacts`) and the frame slots
    /// of the arguments. `None`: another opcode, or an operand that the word has no room for.
    fn direct_site(&self, insn: &Instruction<'_>) -> Option<(u64, Vec<i64>)> {
        let f = self.req.layout.call_frame;
        let registers = u16::try_from(self.req.register_count).ok()?;
        let reg = |i: usize| self.slot(insn.operand(i));
        // The registers of the list operand 1 (its count is operand 2) from place `from`,
        // checked before collecting (a verified list can hold up to 2^24 locals).
        let list = |from: i64| -> Option<Vec<i64>> {
            u8::try_from((insn.operand(2) - from).max(0)).ok()?;
            Some(
                (from..insn.operand(2))
                    .map(|k| insn.operand(1) + k)
                    .collect(),
            )
        };
        let (receiver, args) = match insn.opcode {
            Opcode::CallUndefinedReceiver => (None, list(0)?),
            Opcode::CallUndefinedReceiver0 => (None, vec![]),
            Opcode::CallUndefinedReceiver1 => (None, vec![reg(1)]),
            Opcode::CallUndefinedReceiver2 => (None, vec![reg(1), reg(2)]),
            Opcode::CallProperty | Opcode::CallAnyReceiver if insn.operand(2) > 0 => {
                (Some(reg(1)), list(1)?)
            }
            Opcode::CallProperty0 => (Some(reg(1)), vec![]),
            Opcode::CallProperty1 => (Some(reg(1)), vec![reg(2)]),
            Opcode::CallProperty2 => (Some(reg(1)), vec![reg(2), reg(3)]),
            _ => return None,
        };
        let field = |slot: i64| i16::try_from(slot).ok().map(|s| s as u16);
        let receiver = match receiver {
            Some(slot) => field(slot + i64::from(f.receiver_bias))?,
            None => 0,
        };
        let word = u64::from(field(reg(0))?) << f.callee
            | u64::from(receiver) << f.receiver
            | u64::from(args.len() as u8) << f.argc
            | u64::from(registers) << f.registers;
        Some((word, args))
    }

    /// The direct call of form T (T1 S6 head 3): the leaf `call_frame(off, word)` pushes the
    /// frame of a callee with form T code and gives its code start. The text writes the arguments
    /// and the return pc R into the new frame, and jumps to the direct entry DE with the native
    /// record as it is. The callee returns to the direct pad of R, or through the marker. For a
    /// callee that runs in T0 the leaf gives `CallFrameFacts::t0`: the same stores, then the leave
    /// (`Emitter::to_t0`).
    ///
    /// ```text
    ///   acc = call_frame(off, word) ; acc == 0 -> slow (`Cold::Slow`: `call_push`, as `call_t`)
    ///   T1 = Cx.out_fp ; T1[argument i] = the argument register i ; T1[return pc] = R
    ///   acc == t0 -> to_t0 ; fp = T1 ; jump acc + DE
    ///   R: marker ; P: pad, record ; DP: pad, data register ; the next instruction
    /// ```
    ///
    /// Nothing between the leaf and the jumps reads a frame: the new frame is whole at each.
    fn call_direct(
        &mut self,
        insn: &Instruction<'_>,
        word: u64,
        args: &[i64],
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let off = insn.offset;
        let [slow, marker, pad] = [(); 3].map(|()| self.new_label());
        self.call(l.rt.call_frame, off, Arg::Imm(word))?;
        self.ops.jz(R::Acc, slow)?;
        self.ops.ld(R::T1, Base::Cx, i64::from(l.cx_out_fp))?;
        for (i, &arg) in (0..).zip(args) {
            self.ops.ld_slot(R::T0, arg)?;
            // Parameter register i is the operand -2 - i of the callee.
            self.ops.st(R::T0, Base::R(R::T1), 8 * self.slot(-2 - i))?;
        }
        self.ops.addr(R::T0, marker)?;
        self.ops.untag_native(R::T0, l.native_word_offset)?;
        self.ops
            .st(R::T0, Base::R(R::T1), i64::from(l.fp_return_pc))?;
        self.ops.cmp_imm(R::Acc, l.call_frame.t0)?;
        let to_t0 = self.to_t0.unwrap_or_else(|| self.new_label());
        self.to_t0 = Some(to_t0);
        self.ops.jcc(Cc::Eq, to_t0)?;
        self.ops.set_fp(R::T1)?;
        let de = self.ops.direct_entry_off(l.cx_native_limit);
        self.ops.jmp_at(R::Acc, de)?;
        // The text after the jump is the way back: no jump from DP to the next instruction.
        self.ops.bind(marker)?;
        self.resume_point(pad)?;
        let next = insn.next_offset();
        self.label(next)?;
        self.cold.push(Cold::Slow {
            label: slow,
            off,
            pad,
            next,
        });
        Ok(())
    }
}

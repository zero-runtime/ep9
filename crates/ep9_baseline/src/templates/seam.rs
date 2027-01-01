//! The control seams of forms N and T (H38 D2; the S4 design, section 5).
//!
//! | Seam | Opcodes | Form N | Form T |
//! |---|---|---|---|
//! | return | `Return` | the accumulator stays; jump to the shared epilogue (`leave_record`) | the return exit (`Emitter::return_exit`): the jump to the frame's return pc with its caller fp, direct when the caller is form T code |
//! | throw | `Throw` | `throw(off, acc)` (always 0), then `acc = unwind_frame(off)`, then the leave seam | the same with `unwind(off)` (the full walk) |
//! | throw, step form | `ReThrow` | `step1` (its result is always 0), then the step result 0 block | the same |
//! | call | the `Call*` opcodes of `call_any` | `record_call(off, slot)`, then `call_any(off, undefined)`; 0 goes to the throw seam | `call_site`, which makes the call and gives the address where the text goes on (`Emitter::call_site`); a call with a spread, or with more than 255 arguments: `call_push(off, P)` (it records): not 0 is the accumulator; 0 is a pushed frame or a handler |
//! | construct | `Construct` | `construct(off, acc)`, then the step result rule (`Emitter::step_call`) | the direct construct (`templates/construct.rs`); one with too many arguments: `Cx.out_acc = acc` (new.target), then `call_push` |
//!
//! The resume seam of form T is `Emitter::resume_point`, or the text right after a call that a callee
//! returns to. The enter seam is `Emitter::enter_seam`.

use ep9_bytecode::{Instruction, Opcode};

use ep9_masm::Label;

use super::shared::{CALL_COUNTS, Near};
use super::{Cold, Emitter, SITE_OFFSETS};
use crate::classes::Seam;
use crate::ops::{Arg, Base, Cc, OpResult, R};
use crate::request::Refusal;
use crate::translate::CallSite;

impl Emitter<'_, '_> {
    pub(super) fn seam(&mut self, insn: &Instruction<'_>, seam: Seam) -> Result<(), Refusal> {
        let rt = self.req.layout.rt;
        let off = insn.offset;
        if self.threaded() {
            match seam {
                Seam::Return => return Ok(self.return_t(insn)?),
                Seam::Call { .. } => {
                    return match self.direct_site(insn) {
                        Some(site) => self.call_site(insn, &site),
                        None => self.call_t(insn, false),
                    };
                }
                Seam::Construct => {
                    return match self.construct_site(insn) {
                        Some(site) => self.construct_direct(insn, &site),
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

    /// The seams of form T for the calls and constructs with no direct way: `call_push(off, P)` with P
    /// right behind the marker of a cold `Resume` block (a construct passes new.target in `Cx.out_acc`). Not 0: the
    /// call ran to its end and the result is the accumulator at the next instruction. 0: a callee frame
    /// was pushed, or a throw found its handler (`Emitter::pushed`).
    fn call_t(&mut self, insn: &Instruction<'_>, construct: bool) -> Result<(), Refusal> {
        let l = self.req.layout;
        let off = insn.offset;
        if construct {
            self.ops.st(R::Acc, Base::Cx, i64::from(l.cx_out_acc))?;
        }
        let pad = self.new_label();
        self.push_call(off, pad)?;
        self.ops.cmp_imm(R::Acc, 0)?;
        let pushed = self.pushed();
        self.ops.jcc(Cc::Eq, pushed)?;
        let next = insn.next_offset();
        self.label(next)?;
        self.cold.push(Cold::Resume { off, pad, next });
        Ok(())
    }

    /// `acc = call_push(off, P)` with P right behind the marker of a way back.
    pub(super) fn push_call(&mut self, off: u32, pad: Label) -> OpResult {
        self.ops.addr(R::T0, pad)?;
        self.call(self.req.layout.rt.call_push, off, Arg::R(R::T0))
    }

    /// The frame slots of the call `insn`. `None`: another opcode, more arguments than entry
    /// `call_site` takes, or an offset that needs the byte of the marker (`Ops::call_site`).
    fn direct_site(&self, insn: &Instruction<'_>) -> Option<Site> {
        if insn.offset >= SITE_OFFSETS {
            return None;
        }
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
        Some(Site {
            callee: reg(0),
            receiver,
            args,
        })
    }

    /// The call of form T: the text writes the arguments where they lie in the frame of a callee with
    /// no missing argument, right above the registers of this frame, and the routine of its argument count
    /// (`Near::Call`) makes the call: it does what entry `call_site` does.
    ///
    /// ```text
    ///   T1 = fp + 8 * (registers + argc + 1 + header) ; T1[argument i] = the argument register i
    ///   T3 = the callee ; acc = the receiver, if there is one
    ///   call the routine with off --> the direct entry DE of the callee, or the leave to T0
    ///   the return address: the result of the call is in acc ; the next instruction
    /// ```
    ///
    /// The return pc R of the frame of the callee comes from the return address, and the return exit of a
    /// callee comes back with a `ret`: so the CPU knows its target. The words above the top frame are no roots
    /// and nobody reads them: a call that takes another way leaves them there.
    fn call_site(&mut self, insn: &Instruction<'_>, site: &Site) -> Result<(), Refusal> {
        let l = self.req.layout;
        let off = insn.offset;
        let argc = site.args.len() as i64;
        let place = i64::from(self.req.register_count) + argc + 1 + i64::from(l.header_words);
        self.ops.lea_slot(R::T1, place)?;
        self.site_args(&site.args)?;
        self.ops.ld_slot(R::T3, site.callee)?;
        if let Some(slot) = site.receiver {
            self.ops.ld_slot(R::Acc, slot)?;
        }
        let receiver = site.receiver.is_some();
        let argc = argc as u32;
        // A routine of its own knows the count.
        let (count, limit) = match u8::try_from(argc) {
            Ok(n) if argc < CALL_COUNTS => (Some(n), None),
            _ => (None, Some(self.limit(argc))),
        };
        let to = Near::Call { count, receiver };
        self.site_call(to, off, limit, l.rt.call_site)?;
        self.label(insn.next_offset())?;
        Ok(())
    }

    /// The arguments in the registers `args` go to their place in the frame T1 of a callee. Changes T0 and T2.
    pub(super) fn site_args(&mut self, args: &[i64]) -> OpResult {
        // Parameter register i is the operand -2 - i of the callee, 1 slot lower for each one.
        for (i, pair) in (0..).step_by(2).zip(args.chunks(2)) {
            match *pair {
                [a, b] => {
                    if b == a + 1 {
                        self.ops.ld_pair(R::T0, R::T2, Base::Fp, 8 * a)?;
                    } else {
                        self.ops.ld_slot(R::T0, a)?;
                        self.ops.ld_slot(R::T2, b)?;
                    }
                    let low = 8 * self.slot(-3 - i);
                    self.ops.st_pair(R::T2, R::T0, Base::R(R::T1), low)?;
                }
                [a] => {
                    self.ops.ld_slot(R::T0, a)?;
                    self.ops.st(R::T0, Base::R(R::T1), 8 * self.slot(-2 - i))?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The call of the routine `to` of a site for the instruction at `off`, and its way back. The routine does
    /// what `entry` does.
    pub(super) fn site_call(
        &mut self,
        to: Near,
        off: u32,
        limit: Option<u32>,
        entry: u32,
    ) -> Result<(), Refusal> {
        let to = self.near(to);
        let vector = self.site_vector();
        let ret = self.ops.call_site(to, off, limit, vector)?;
        self.calls.push(CallSite { ret, off, entry });
        Ok(self.data_rest()?)
    }

    /// The limit operand of entry `call_site` for `argc` arguments.
    pub(super) fn limit(&self, argc: u32) -> u32 {
        let facts = self.req.layout.call_site;
        argc << facts.argc_shift | facts.low_bits
    }
}

/// The frame slots of a call ([`Emitter::direct_site`]).
struct Site {
    callee: i64,
    /// `None`: undefined.
    receiver: Option<i64>,
    args: Vec<i64>,
}

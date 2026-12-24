//! The direct construct of form T: `Construct` with the 2 frames that entry 25 `construct_frame`
//! pushes (H14, "`[[Construct]]` from JS").
//!
//! ```text
//!   Cx.out_acc = acc (new.target)
//!   acc = construct_frame(off, word) ; acc == 0 -> slow (`Cold::Slow`: `call_push`, as `call_t`)
//!   T1 = Cx.out_fp ; T1[argument i] = the argument register i
//!   stub frame[return pc] = R          the stub frame starts right above the registers of this frame
//!   acc == t0 -> to_t0 ; fp = T1 ; jump acc + DE
//!   R: marker ; P: pad, record ; DP: pad, data register ; the next instruction
//! ```
//!
//! The constructor returns to the construct stub. The return exit of its text
//! (`Emitter::return_exit`) or T0 (`interp::construct_return`) takes the result if it is an object,
//! else the receiver in the stub frame, and goes on at the return pc of the stub frame.

use ep9_bytecode::{Instruction, Opcode};

use super::{Cold, Emitter};
use crate::classes::Miss;
use crate::ops::{Arg, Base, Cc, R};
use crate::request::Refusal;

impl Emitter<'_, '_> {
    /// The site word of entry 25 (`CallFrameFacts` and `ConstructFacts`) and the frame slots of the
    /// arguments. `None`: another opcode, or an operand that the word has no room for.
    pub(super) fn construct_site(&self, insn: &Instruction<'_>) -> Option<(u64, Vec<i64>)> {
        if insn.opcode != Opcode::Construct {
            return None;
        }
        let l = self.req.layout;
        let registers = u16::try_from(self.req.register_count).ok()?;
        // Checked before collecting (a verified list can hold up to 2^24 locals).
        let argc = u8::try_from(insn.operand(2)).ok()?;
        let callee = i16::try_from(self.slot(insn.operand(0))).ok()?;
        let slot = u16::try_from(insn.operand(3)).ok()?;
        let word = u64::from(callee as u16) << l.call_frame.callee
            | u64::from(slot) << l.construct.slot
            | u64::from(argc) << l.call_frame.argc
            | u64::from(registers) << l.call_frame.registers;
        let args = (0..i64::from(argc)).map(|k| insn.operand(1) + k).collect();
        Some((word, args))
    }

    /// The direct construct of `insn` (module docs). Nothing between the entry and the jumps reads a
    /// frame: the new frames are whole at each.
    pub(super) fn construct_direct(
        &mut self,
        insn: &Instruction<'_>,
        word: u64,
        args: &[i64],
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let off = insn.offset;
        let [slow, marker, pad] = [(); 3].map(|()| self.new_label());
        self.ops.st(R::Acc, Base::Cx, i64::from(l.cx_out_acc))?;
        self.call(l.rt.construct_frame, off, Arg::Imm(word))?;
        self.ops.jz(R::Acc, slow)?;
        self.ops.ld(R::T1, Base::Cx, i64::from(l.cx_out_fp))?;
        for (i, &arg) in (0..).zip(args) {
            self.ops.ld_slot(R::T0, arg)?;
            // Parameter register i is the operand -2 - i of the callee.
            self.ops.st(R::T0, Base::R(R::T1), 8 * self.slot(-2 - i))?;
        }
        self.ops.addr(R::T0, marker)?;
        self.ops.untag_native(R::T0, l.native_word_offset)?;
        let stub = 8 * i64::from(self.req.register_count + l.construct.stub);
        self.ops
            .st(R::T0, Base::Fp, stub + i64::from(l.fp_return_pc))?;
        self.ops.cmp_imm(R::Acc, l.call_frame.t0)?;
        let to_t0 = self.to_t0.unwrap_or_else(|| self.new_label());
        self.to_t0 = Some(to_t0);
        self.ops.jcc(Cc::Eq, to_t0)?;
        self.ops.set_fp(R::T1)?;
        let de = self.ops.direct_entry_off(l.cx_native_limit);
        self.ops.jmp_at(R::Acc, de)?;
        // The text after the jump is the way back, as in `Emitter::call_direct`.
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

    /// The opcodes around a `super(...)`: the constructor of the parent and the 2 tests of `this`, which
    /// throw in the step. (`ThrowIfNotSuperConstructor` is a step: its test is in the FunctionInfo.)
    ///
    /// ```text
    ///  GetSuperConstructor dst            dst = the prototype of the function in the accumulator
    ///  ThrowSuperAlreadyCalledIfNotHole   `this` (the accumulator) is the hole
    ///  ThrowSuperNotCalledIfHole          `this` is not the hole
    /// ```
    pub(super) fn super_step(&mut self, insn: &Instruction<'_>, miss: Miss) -> Result<(), Refusal> {
        let l = self.req.layout;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        match insn.opcode {
            Opcode::GetSuperConstructor => {
                let dst = self.slot(insn.operand(0));
                self.ops.is_cell(R::Acc, l.values.not_cell_mask, miss)?;
                self.ops
                    .is_kind(R::Acc, l.heap.kind_off, l.construct.kind_function, miss)?;
                self.ops.shape_of(R::T0, R::Acc, l.shared.shape_cage)?;
                let proto = i64::from(l.shared.instance.shape_proto);
                self.ops.ld(R::T0, Base::R(R::T0), proto)?;
                self.ops.st_slot(R::T0, dst)?;
            }
            op => {
                let bad = if op == Opcode::ThrowSuperNotCalledIfHole {
                    Cc::Eq
                } else {
                    Cc::Ne
                };
                self.ops.cmp_imm(R::Acc, l.values.hole)?;
                self.ops.jcc(bad, miss)?;
            }
        }
        Ok(())
    }
}

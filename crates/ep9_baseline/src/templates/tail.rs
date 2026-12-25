//! The shared tail of a step result 0 (T1 S6 head 3b): 1 per function, at the end of its text,
//! only if a site jumps to it.
//!
//! ```text
//!  site   the table call; result not 0: go on
//!         a static jump target: the test of `Emitter::zero`, in the site
//!         off register = the bytecode offset; jump to TAIL
//!  TAIL   acc = Cx.out_acc
//!         form T: 0 (a throw with no handler in this frame) -> acc = unwind(off register)
//!                 the leave seam: the jump to the state in Cx.out_pc and Cx.out_fp
//!         form N: acc = run_t0(off register, acc), then the return seam
//! ```
//!
//! The table call of the site stays in the site, so its return address has its bytecode offset
//! in the site table (H38 R9). The calls of the tail get the offset from the register; the
//! translation lists each jump to the tail with the offset that it sets
//! (`Translation::tail_jumps`).
//!
//! **The frame of a getter, a setter or a class field initializer** (form T, `access_push`). The site
//! jumps to a second shared tail, with the place where it goes on:
//!
//! ```text
//!  site   the table call; result not 0: go on
//!         T0 = K; off register = the bytecode offset; jump to PUSHED
//!  PUSHED Cx.out_acc is not the mark of a pushed frame -> TAIL
//!         frame[registers] = K (a native word; the new frame starts above it)
//!         the return pc of the new frame = R; the jump to its code, or the leave to T0
//!         R: the way back of a call; T0 = frame[registers]; jump to T0
//!  K      a getter: the accumulator is the value of the load
//!         a setter: the accumulator = the last slot below the new frame, the value of the store
//!         the initializer: the accumulator = undefined
//! ```
//!
//! So 1 way back serves every site, and a site has a few instructions of its own.

use ep9_bytecode::{Instruction, Opcode};

use ep9_masm::Label;

use super::{After, Cold, Emitter};
use crate::ops::{Arg, Base, Cc, Ops, R};
use crate::request::{Refusal, flags};
use crate::translate::{CallSite, OFF_IN_REGISTER};

impl Emitter<'_, '_> {
    /// Goes to the tail for the instruction at `off`.
    pub(super) fn jump_to_tail(&mut self, off: u32) -> Result<(), Refusal> {
        let tail = match self.tail {
            Some(l) => l,
            None => *self.tail.insert(self.ops.asm().new_label()),
        };
        self.jump_with_off(off, tail)
    }

    /// The label of a shared tail, made at the first use.
    pub(super) fn shared_label(label: &mut Option<Label>, ops: &mut dyn Ops) -> Label {
        *label.get_or_insert_with(|| ops.asm().new_label())
    }

    /// Goes to the shared tail `to` with `off` in the offset register.
    pub(super) fn jump_with_off(&mut self, off: u32, to: Label) -> Result<(), Refusal> {
        self.ops.set_off(off)?;
        self.tail_jumps.push((self.ops.asm().offset(), off));
        Ok(self.ops.jmp(to)?)
    }

    /// The label of the shared tail of the misses that call `entry`.
    pub(super) fn miss_tail(&mut self, entry: u32) -> Label {
        if let Some(&(_, l)) = self.miss_tails.iter().find(|t| t.0 == entry) {
            return l;
        }
        let l = self.ops.asm().new_label();
        self.miss_tails.push((entry, l));
        l
    }

    /// The shared tails of the misses. The block of a miss calls its tail with the offset in the register
    /// and the accumulator; the tail comes back with the result, or goes to the tail of a result 0:
    ///
    /// ```text
    ///  site    off register = the bytecode offset; the call of MISS; jump to the next instruction
    ///  MISS    keep the return address and the offset; acc = entry(off, acc)
    ///          0: drop the return address, jump to TAIL; else return
    /// ```
    pub(super) fn miss_tails(&mut self) -> Result<(), Refusal> {
        let mut zero = None;
        for (entry, label) in std::mem::take(&mut self.miss_tails) {
            self.ops.bind(label)?;
            self.site(0)?;
            self.ops.near_pad()?;
            self.ops.near_keep()?;
            self.call_off(entry, Arg::R(R::Acc))?;
            self.ops.near_kept()?;
            let first = zero.is_none();
            let zero = *zero.get_or_insert_with(|| self.ops.asm().new_label());
            self.ops.jz(R::Acc, zero)?;
            self.ops.near_ret(true)?;
            if first {
                let tail = Self::shared_label(&mut self.tail, &mut *self.ops);
                self.ops.bind(zero)?;
                self.ops.near_drop()?;
                self.ops.jmp(tail)?;
            }
        }
        Ok(())
    }

    /// The shared leave, if a site jumps to it ([`Cold::Leave`]): the frame goes on in T0 at the
    /// instruction whose offset is in the register, with the accumulator.
    pub(super) fn leave_tail(&mut self) -> Result<(), Refusal> {
        let Some(label) = self.leave_tail else {
            return Ok(());
        };
        let l = self.req.layout;
        self.ops.bind(label)?;
        self.site(0)?;
        self.ops.mov_fp(R::T1)?;
        self.ops.st(R::T1, Base::Cx, i64::from(l.cx_out_fp))?;
        self.code_of(R::T0)?;
        self.ops.add_off(R::T0)?;
        self.ops.st(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
        if !self.threaded() {
            self.call_off(l.rt.run_t0, Arg::R(R::Acc))?;
        }
        // T0 and T1 are the state of form T.
        let epilogue = self.epilogue;
        Ok(self.ops.jmp(epilogue)?)
    }

    /// The tail, if a site jumps to it.
    pub(super) fn tail(&mut self) -> Result<(), Refusal> {
        let Some(label) = self.tail else {
            return Ok(());
        };
        let l = self.req.layout;
        self.ops.bind(label)?;
        self.site(0)?;
        self.ops.ld(R::Acc, Base::Cx, i64::from(l.cx_out_acc))?;
        if self.threaded() {
            let state = self.new_label();
            self.ops.jnz(R::Acc, state)?;
            self.call_off(l.rt.unwind, Arg::None)?;
            self.ops.bind(state)?;
            // The leave of form T passes no offset.
            self.leave(0)?;
        } else {
            self.call_off(l.rt.run_t0, Arg::R(R::Acc))?;
            let epilogue = self.epilogue;
            self.ops.jmp(epilogue)?;
        }
        Ok(())
    }

    /// The code after a result 0 of `access_push` for the instruction at `off`: the jump to the shared
    /// tail, and K, where the site goes on after the call.
    pub(super) fn after_push(&mut self, off: u32, after: After) -> Result<(), Refusal> {
        let l = self.req.layout;
        let tail = match self.push_tail {
            Some(l) => l,
            None => *self.push_tail.insert(self.ops.asm().new_label()),
        };
        let go_on = self.new_label();
        self.ops.addr(R::T0, go_on)?;
        self.ops.set_off(off)?;
        self.tail_jumps.push((self.ops.asm().offset(), off));
        self.ops.jmp(tail)?;
        self.ops.bind(go_on)?;
        self.ops.pad_jc()?;
        let to = match after {
            After::Load(to) => to,
            After::Store(to) => {
                let kept = i64::from(self.req.register_count) + i64::from(l.access.slots) - 1;
                self.ops.ld_slot(R::Acc, kept)?;
                to
            }
            After::Runtime(to) => {
                self.ops.mov_imm(R::Acc, l.values.undefined)?;
                to
            }
        };
        Ok(self.ops.jmp(to)?)
    }

    /// The shared tail of the sites of `access_push`, if one jumps to it.
    pub(super) fn push_tail(&mut self) -> Result<(), Refusal> {
        let Some(label) = self.push_tail else {
            return Ok(());
        };
        let l = self.req.layout;
        let tail = match self.tail {
            Some(l) => l,
            None => *self.tail.insert(self.ops.asm().new_label()),
        };
        let place = i64::from(self.req.register_count);
        let [marker, pad] = [0; 2].map(|_| self.new_label());
        self.ops.bind(label)?;
        self.site(0)?;
        self.ops.ld(R::Acc, Base::Cx, i64::from(l.cx_out_acc))?;
        self.ops.cmp_imm(R::Acc, l.access.pushed)?;
        self.ops.jcc(Cc::Ne, tail)?;
        self.ops.untag_native(R::T0, l.native_word_offset)?;
        self.ops.st_slot(R::T0, place)?;
        self.ops.ld(R::T1, Base::Cx, i64::from(l.cx_out_fp))?;
        self.ops.addr(R::T0, marker)?;
        self.ops.untag_native(R::T0, l.native_word_offset)?;
        self.ops
            .st(R::T0, Base::R(R::T1), i64::from(l.fp_return_pc))?;
        self.ops.mov_imm(R::Acc, l.values.undefined)?;
        self.leave_or_enter()?;
        self.ops.bind(marker)?;
        self.resume_point(pad)?;
        self.ops.ld_slot(R::T0, place)?;
        self.ops.untag_native(R::T0, l.native_word_offset)?;
        Ok(self.ops.jmp_at(R::T0, 0)?)
    }

    /// Form T: the `CallRuntime` of the class field initializer in its one-byte form.
    pub(super) fn is_initializer_call(&self, insn: &Instruction<'_>) -> bool {
        self.threaded()
            && insn.opcode == Opcode::CallRuntime
            && insn.operand(0) == i64::from(self.req.layout.access.initializer)
    }

    /// [`Emitter::is_initializer_call`]: `access_push`, which pushes the frame of the initializer. The
    /// receiver of a base class that has properties already came with its constant fields (`ep9_vm`
    /// `construct_ic`, FIRST-FIELDS): then there is nothing to do, and the text sees it.
    pub(super) fn initializer_call(&mut self, insn: &Instruction<'_>) -> Result<(), Refusal> {
        let l = self.req.layout;
        let off = insn.offset;
        if self.req.flags & (flags::CLASS_CONSTRUCTOR | flags::DERIVED) == flags::CLASS_CONSTRUCTOR
        {
            let next = self.label(insn.next_offset())?;
            let field = l.shared.last_field;
            let bits = field.count_mask.count_ones();
            debug_assert_eq!(field.count_mask, (1 << bits) - 1);
            self.ops.ld(R::T0, Base::Fp, i64::from(l.fp_receiver))?;
            self.ops.shape_of(R::T1, R::T0, l.shared.shape_cage)?;
            self.ops
                .ld(R::T1, Base::R(R::T1), i64::from(field.counts))?;
            self.ops.bits32(R::T1, R::T1, 0, bits)?;
            self.ops.mov_imm(R::Acc, l.values.undefined)?;
            self.ops.jnz(R::T1, next)?;
        }
        self.call(self.req.layout.rt.access_push, off, Arg::R(R::Acc))?;
        let zero = self.new_label();
        self.ops.jz(R::Acc, zero)?;
        let after = After::Runtime(self.label(insn.next_offset())?);
        self.cold.push(Cold::Pushed {
            label: zero,
            off,
            after,
        });
        Ok(())
    }

    /// A table call with the bytecode offset in its register.
    fn call_off(&mut self, entry: u32, arg: Arg) -> Result<(), Refusal> {
        let ret = self.ops.call_rt_off(entry, arg)?;
        self.calls.push(CallSite {
            ret,
            off: OFF_IN_REGISTER,
            entry,
        });
        Ok(())
    }
}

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
//! **A frame that goes on in T0** leaves through a shared tail too ([`Emitter::leave_tail`]).
//!
//! **A getter, a setter and a class field initializer** (form T). The site jumps to a second shared tail,
//! with the place K where it goes on. A named access comes there with the case that its routine found
//! (`templates/shared.rs`), so the entry has nothing to look for:
//!
//! ```text
//!  site    T1 = the case (a handler cell) of the receiver T2, or 0: a plain miss
//!          a case: T0 = K; off register = the bytecode offset; jump to ACCESS (acc = the value of a store)
//!  MISS    acc = access_push(off, acc), in the site; a value: go on
//!          0: T0 = K; off register = the bytecode offset; jump to PUSH
//!  ACCESS  frame[registers] = K (a native word); frame[registers + 1] = acc
//!          acc = access_frame(off, acc, T1, T2)
//!            a frame of form T code   its return pc = R; the jump to the code
//!            a value                  VALUE
//!            0                        PUSHED, with the offset in its frame slot
//!  R:      the way back of a call
//!  VALUE   T0 = frame[registers]; jump to T0
//!  PUSH    frame[registers] = K; on to PUSHED
//!  PUSHED  Cx.out_acc is not the mark of a pushed frame -> TAIL
//!          the return pc of the new frame = R; the jump to its code, or the leave to T0
//!  K       a getter: the accumulator is the value of the load
//!          a setter: the accumulator = frame[registers + 1], the value of the store
//!          the initializer: the accumulator = undefined
//! ```
//!
//! The new frame starts above the 2 words. `access_frame` keeps both, and the offset, when it runs JS from
//! Rust and when it gives 0. A plain miss (a receiver in dictionary mode, a proxy, too many shapes) keeps
//! no word, so it calls `access_push` in the site, as the site of an initializer does: through ACCESS it
//! would take 30 instructions more.

use ep9_bytecode::{Instruction, Opcode};
use ep9_masm::Label;

use super::{After, Cold, Emitter};
use crate::ops::{Arg, Base, Cc, OpResult, Ops, R};
use crate::request::{Refusal, flags};
use crate::translate::{CallSite, OFF_IN_REGISTER};

impl Emitter<'_, '_> {
    /// Goes to the tail for the instruction at `off`.
    pub(super) fn jump_to_tail(&mut self, off: u32) -> Result<(), Refusal> {
        let tail = Self::shared_label(&mut self.tail, &mut *self.ops);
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

    /// The block of [`Cold::Access`].
    pub(super) fn access_block(
        &mut self,
        miss: Option<Label>,
        call: Label,
        off: u32,
        after: After,
    ) -> Result<(), Refusal> {
        let (After::Load(to) | After::Store(to) | After::Runtime(to)) = after;
        let place = self.new_label();
        let miss = miss.unwrap_or_else(|| self.new_label());
        // First, for the block of the other cases runs on into this one (`Emitter::near_cases_block`).
        self.ops.bind(call)?;
        self.ops.jz(R::T1, miss)?;
        let tail = Self::shared_label(&mut self.access_tail, &mut *self.ops);
        self.jump_to_accessor(off, place, tail)?;
        self.ops.bind(miss)?;
        self.call(self.req.layout.rt.access_push, off, Arg::R(R::Acc))?;
        self.ops.jnz(R::Acc, to)?;
        self.push_block(off, place, after)
    }

    /// `access_push` gave 0 at the instruction at `off`: the jump to PUSH, and K = `place`.
    pub(super) fn push_block(
        &mut self,
        off: u32,
        place: Label,
        after: After,
    ) -> Result<(), Refusal> {
        let tail = Self::shared_label(&mut self.push_tail, &mut *self.ops);
        self.jump_to_accessor(off, place, tail)?;
        self.go_on(place, after)
    }

    /// The jump of the site at `off` to the shared tail `tail`, with K = `place` in T0.
    fn jump_to_accessor(&mut self, off: u32, place: Label, tail: Label) -> Result<(), Refusal> {
        self.ops.addr(R::T0, place)?;
        self.jump_with_off(off, tail)
    }

    /// K = `place`, where a site goes on.
    fn go_on(&mut self, place: Label, after: After) -> Result<(), Refusal> {
        let l = self.req.layout;
        self.ops.bind(place)?;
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

    /// The shared tail of the accessors (ACCESS, PUSH and the way back), if a site jumps to it.
    pub(super) fn accessor_tail(&mut self) -> Result<(), Refusal> {
        if self.access_tail.is_none() && self.push_tail.is_none() {
            return Ok(());
        }
        let l = self.req.layout;
        let place = i64::from(self.req.register_count);
        let kept = place + i64::from(l.access.slots) - 1;
        let [marker, pad, value, pushed] = [0; 4].map(|_| self.new_label());
        self.site(0)?;
        if let Some(access) = self.access_tail {
            let other = self.new_label();
            self.ops.bind(access)?;
            self.ops.untag_native(R::T0, l.native_word_offset)?;
            self.ops.st_slot(R::T0, place)?;
            self.ops.st_slot(R::Acc, kept)?;
            let entry = l.rt.access_frame;
            let ret = self.ops.call_rt_case(entry)?;
            self.tail_call(ret, entry);
            self.ops.cmp_imm(R::Acc, l.access.entered)?;
            self.ops.jcc(Cc::Ne, other)?;
            self.ops.ld(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
            self.return_to(marker)?;
            self.ops.set_fp(R::T1)?;
            self.frame_info()?;
            self.ops.mov_imm(R::Acc, l.values.undefined)?;
            let de = self.ops.direct_entry_off(l.cx_native_limit);
            self.ops.jmp_at(R::T0, de)?;

            self.ops.bind(other)?;
            self.ops.jnz(R::Acc, value)?;
            self.ops.set_off_slot(i64::from(l.access.offset_slot))?;
            self.ops.jmp(pushed)?;
        }
        self.ops.bind(marker)?;
        self.resume_point(pad)?;
        self.ops.bind(value)?;
        self.ops.ld_slot(R::T0, place)?;
        self.ops.untag_native(R::T0, l.native_word_offset)?;
        self.ops.jmp_at(R::T0, 0)?;

        if let Some(push) = self.push_tail {
            self.ops.bind(push)?;
            self.ops.untag_native(R::T0, l.native_word_offset)?;
            self.ops.st_slot(R::T0, place)?;
        }
        self.ops.bind(pushed)?;
        let tail = Self::shared_label(&mut self.tail, &mut *self.ops);
        self.ops.ld(R::Acc, Base::Cx, i64::from(l.cx_out_acc))?;
        self.ops.cmp_imm(R::Acc, l.access.pushed)?;
        self.ops.jcc(Cc::Ne, tail)?;
        self.return_to(marker)?;
        self.ops.mov_imm(R::Acc, l.values.undefined)?;
        Ok(self.leave_or_enter()?)
    }

    /// T1 = the pushed frame `Cx.out_fp`, and its return pc = the resume marker `marker`. Changes T2.
    fn return_to(&mut self, marker: Label) -> OpResult {
        let l = self.req.layout;
        self.ops.ld(R::T1, Base::Cx, i64::from(l.cx_out_fp))?;
        self.ops.addr(R::T2, marker)?;
        self.ops.untag_native(R::T2, l.native_word_offset)?;
        self.ops
            .st(R::T2, Base::R(R::T1), i64::from(l.fp_return_pc))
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
        self.tail_call(ret, entry);
        Ok(())
    }

    /// Notes a table call of a shared tail.
    fn tail_call(&mut self, ret: u32, entry: u32) {
        self.calls.push(CallSite {
            ret,
            off: OFF_IN_REGISTER,
            entry,
        });
    }
}

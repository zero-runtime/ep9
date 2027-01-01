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
//! **A getter, a setter and a class field initializer** (form T) are calls of the site: a named access comes to
//! its cold block with the case that its routine found (`templates/shared.rs`), and the routine
//! `Near::Access` does the rest, as `Near::Call` at a call: it goes on in the callee, whose return comes back
//! behind the call, or it comes back with the value.
//!
//! ```text
//!  CALL    T1 = the case (a handler cell) of the receiver T2, or 0: a plain miss ; acc = the value of a store
//!          T0 = the place of the frame of a getter (a setter)
//!          call Near::Access with the bytecode offset ; the way back: the data register
//!          a store: acc = its value again, frame[registers + 1]
//!          on to the end of the access
//!  MISS    T1 = 0 ; on to CALL
//! ```

use ep9_bytecode::{Instruction, Opcode};
use ep9_masm::Label;

use super::shared::Near;
use super::{After, Emitter, SITE_OFFSETS};
use crate::ops::{Arg, Base, Ops, R};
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

    /// The shared leave, if a site jumps to it (`Cold::Leave`): the frame goes on in T0 at the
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

    /// The block of `Cold::Access`.
    pub(super) fn access_block(
        &mut self,
        miss: Option<Label>,
        call: Label,
        off: u32,
        after: After,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (After::Load(to) | After::Store(to)) = after;
        let set = matches!(after, After::Store(_));
        let kept = i64::from(self.req.register_count) + i64::from(l.access.slots) - 1;
        // First, for the block of the other cases runs on into this one (`Emitter::near_cases_block`).
        self.ops.bind(call)?;
        // The argument of a setter lies right above the slot of the kept value. A getter has no slot below its
        // frame: a GC reads each one.
        let below = if set {
            kept + 2
        } else {
            i64::from(self.req.register_count)
        };
        let place = below + 1 + i64::from(l.header_words);
        self.ops.lea_slot(R::T0, place)?;
        let entry = self.req.layout.rt.access_site;
        self.site_call(Near::Access { set }, off, None, entry)?;
        if set {
            self.ops.ld_slot(R::Acc, kept)?;
        }
        self.ops.jmp(to)?;
        if let Some(miss) = miss {
            self.ops.bind(miss)?;
            self.ops.mov_imm(R::T1, 0)?;
            self.ops.jmp(call)?;
        }
        Ok(())
    }

    /// Form T: the `CallRuntime` of the class field initializer in its one-byte form.
    pub(super) fn is_initializer_call(&self, insn: &Instruction<'_>) -> bool {
        self.threaded()
            && insn.opcode == Opcode::CallRuntime
            && insn.offset < SITE_OFFSETS
            && insn.operand(0) == i64::from(self.req.layout.access.initializer)
    }

    /// [`Emitter::is_initializer_call`]: entry `access_site` with no case: it calls the initializer. The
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
        self.ops.mov_imm(R::T1, 0)?;
        let entry = l.rt.access_site;
        self.site_call(Near::Access { set: false }, off, None, entry)?;
        Ok(self.ops.mov_imm(R::Acc, l.values.undefined)?)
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

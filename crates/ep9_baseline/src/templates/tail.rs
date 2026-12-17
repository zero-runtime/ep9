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

use super::Emitter;
use crate::ops::{Arg, Base, R};
use crate::request::Refusal;
use crate::translate::{CallSite, OFF_IN_REGISTER};

impl Emitter<'_, '_> {
    /// Goes to the tail for the instruction at `off`.
    pub(super) fn jump_to_tail(&mut self, off: u32) -> Result<(), Refusal> {
        let l = self.req.layout;
        self.ops.ld(R::Acc, Base::Cx, i64::from(l.cx_out_acc))?;
        if self.threaded() {
            let state = self.new_label();
            self.ops.jnz(R::Acc, state)?;
            self.throw_seam(off)?;
            self.ops.bind(state)?;
        }
        Ok(self.leave(off)?)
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

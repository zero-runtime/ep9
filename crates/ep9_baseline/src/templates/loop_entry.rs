//! The entries at loop headers: where a frame of T0 that runs a loop goes on in T1 text (H38 D5; plan 13,
//! T12 and note (10) of 11A).
//!
//! A function that is entered once and loops has no other way into its text. Its frame is the same in both
//! tiers (H38 D1), so nothing moves: T0 gives the marker R of the entry as its next pc, as it does when a
//! call of form T returns to its text.
//!
//! ```text
//!  T0     JumpLoop, a poll --> the tier manager: R of the header, and the frame shows what the text needs
//!         table[0xFB] --> `resume_site`: the native record, the FunctionInfo, a return to the place behind R
//!  R      marker 0xFB                                      aarch64  4 bytes   x86-64  1
//!                                                          (it loads the data register)   5: a `nop`
//!         the jump to the label of the header                        4                5
//! ```
//!
//! R is the way back of a call that T0 returns to ([`Emitter::resume_point`]). So T0 needs no new stub byte and no
//! new handler, and the unwinder has the same rows. No frame ever has this R as its return pc.
//!
//! **Which loops.** Each target of a `JumpLoop`, in JIT text of form T. Text of form N is entered by a call
//! from Rust only, and unit text is entered through the dispatch slot only (H29, OSR into AOT code is
//! reserved): there the frame stays in T0.
//!
//! **What holds at the header.** Every register is in its slot (a jump is an instruction boundary, D1). The
//! accumulator holds no value that an instruction reads: the poll of T1 text gives another one there too. The
//! facts of `templates/block.rs` are in [`crate::LoopEntry::needs`].
//!
//! The entries are the last part of the text, so on unix they lie with the cold blocks. A loop that never
//! gets a frame from T0 pays the bytes above and nothing else.

use super::Emitter;
use crate::request::{DataReg, Refusal};
use crate::translate::LoopEntry;

impl Emitter<'_, '_> {
    /// The entry of each loop.
    pub(super) fn loop_entries(&mut self) -> Result<(), Refusal> {
        if !self.threaded() || self.req.data != DataReg::Vector {
            return Ok(());
        }
        for (off, needs) in self.loop_needs() {
            let at = self.ops.asm().offset();
            self.site(off)?;
            let pad = self.new_label();
            self.resume_point(pad)?;
            let head = self.label(off)?;
            self.ops.jmp(head)?;
            self.loops.push(LoopEntry { off, at, needs });
        }
        Ok(())
    }
}

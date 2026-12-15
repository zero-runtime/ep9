//! Class F and class S (the S4 design, section 4): 1 table call with the accumulator, then the
//! step result rule (`Emitter::step_call`).
//!
//! | Class | Entry | Result not 0 | Result 0 |
//! |---|---|---|---|
//! | F | `family_number` (18) or `family_access` (19) | the accumulator at the next instruction | the state in `Cx.out_*`: a jump to the static target in this frame, else the leave seam |
//! | S | `step1` (14) | the same | the same |
//!
//! A class S instruction may push a frame (a call that `call_any` does not take) or find a
//! handler in this frame: both are a result 0 that leaves for T0 at that state, and T0 runs
//! the rest of the frame (the worst case of S4b; the share report counts the leaves).

use ep9_bytecode::Instruction;

use super::{Cold, Emitter};
use crate::ops::{Arg, Cc, R};
use crate::request::Refusal;

impl Emitter<'_, '_> {
    /// A step entry call with the accumulator, then the step result rule: not 0 goes on
    /// at the next instruction, 0 goes to a cold `Zero` block.
    pub(super) fn step_call(&mut self, entry: u32, insn: &Instruction<'_>) -> Result<(), Refusal> {
        self.call(entry, insn.offset, Arg::R(R::Acc))?;
        let zero = self.new_label();
        self.ops.cmp_imm(R::Acc, 0)?;
        self.ops.jcc(Cc::Eq, zero)?;
        self.cold.push(Cold::Zero {
            label: zero,
            off: insn.offset,
            jump: insn.jump_target(),
        });
        Ok(())
    }
}

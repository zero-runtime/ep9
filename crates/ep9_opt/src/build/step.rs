//! The generic form: one instruction in T0.
//!
//! ```text
//!  Step(entry, writes) [acc]      entry = effects::step_entry(op) ; writes = effects::writes(insn)
//!    for r in writes: env.r = SlotLoad(r)
//!    acc = the Step ; none if the opcode clobbers it ; the old value if the opcode does not write it
//!  StepBranch(entry) [acc]        for a conditional jump: the next instruction, then the target
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | S1 | The input is the accumulator as a `Tagged` value, if it is live before the instruction |
//! | S2 | No value from before a step is thrown away: a homed value reloads from its slot, another one from a native slot. Memory facts die ([`Op::writes`](crate::ir::Op::writes)) |
//! | S3 | A register that the instruction writes and that nothing reads after it gets no value |

use super::{Builder, Done};
use crate::effects::{self, Fallback};
use crate::ir::{NodeId, Op};
use crate::request::Refusal;

/// Builds the instruction of `b`.
pub fn build(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    let x = b.cfg.insns[b.at];
    let bad = Refusal::Bytecode(x.offset);
    let insn = b.insn()?;
    let writes = effects::writes(&insn);
    let op = match x.fallback {
        Fallback::Step(entry) => Op::Step { entry, writes },
        Fallback::Branch(entry) => Op::StepBranch { entry },
        _ => return Err(bad),
    };
    let n = b.safepoint(op)?;
    b.memo.step();
    if matches!(op, Op::StepBranch { .. }) {
        b.ended = true;
        b.link(0)?;
        b.link(1)?;
        return Ok(Done::Typed);
    }
    for r in writes.iter() {
        // A step never ends the function, so there is a next instruction.
        if b.cfg.insns.len() > b.at + 1 && b.cfg.is_live(b.at + 1, r) {
            let v = b.g.push(b.block, x.offset, Op::SlotLoad(r), &[]);
            b.set(r, v)?;
        } else {
            b.env.clear(b.cfg, r);
        }
    }
    if effects::clobbers_acc(x.opcode) {
        b.env.acc = None;
    } else if effects::writes_acc(x.opcode) {
        b.env.acc = Some(n);
    }
    Ok(Done::Typed)
}

impl Builder<'_> {
    /// A hot safepoint of the instruction: its input is the accumulator, if it is live (rule S1).
    pub(super) fn safepoint(&mut self, op: Op) -> Result<NodeId, Refusal> {
        let acc = if self.cfg.acc_is_live(self.at) {
            let v = self.acc()?;
            Some(self.tagged(v))
        } else {
            None
        };
        let state = self.state()?;
        let (block, bc) = (self.block, self.bc());
        Ok(self.g.push_safepoint(block, bc, op, acc.as_slice(), state))
    }
}

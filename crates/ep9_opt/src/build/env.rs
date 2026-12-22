//! What each register holds at one point of the builder: the T0 frame as SSA values.
//!
//! ```text
//!  Star r0        env.set(r0, env.acc)            no node
//!  a guard        env.state(&cfg, i)              the FrameState before instruction i: the live
//!                                                 registers only
//!  a step         writes: env.set(r, SlotLoad r)  acc: the Step node
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | E1 | A register with no value is a register that nothing reads: [`Env::state`] is `Refusal::Bytecode` when a live register has none, because verified bytecode writes before it reads or reads the `undefined` that the VM put there |
//! | E2 | At the entry a parameter is its `Param`, and a local is the `undefined` constant |
//! | E3 | At a merge a register that is live and not the same on every edge gets a phi. At a loop header each live register that the loop writes gets one, before the body is built |

use ep9_bytecode::Register;

use crate::cfg::Cfg;
use crate::ir::{FrameState, NodeId};
use crate::request::Refusal;

/// The values of the frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Env {
    /// The accumulator; `None` when it has no defined value.
    pub acc: Option<NodeId>,
    /// By the dense index of [`Cfg::index`], without the accumulator.
    regs: Vec<Option<NodeId>>,
}

impl Env {
    /// A frame of `cfg` with no value.
    pub fn new(cfg: &Cfg) -> Env {
        Env {
            acc: None,
            regs: vec![None; cfg.acc()],
        }
    }

    /// The value of `r`.
    pub fn get(&self, cfg: &Cfg, r: Register) -> Option<NodeId> {
        self.regs.get(cfg.index(r)?).copied().flatten()
    }

    /// `r` = `v`. False for a register that the function does not have.
    pub fn set(&mut self, cfg: &Cfg, r: Register, v: NodeId) -> bool {
        match cfg.index(r).and_then(|x| self.regs.get_mut(x)) {
            Some(slot) => {
                *slot = Some(v);
                true
            }
            None => false,
        }
    }

    /// Takes the value of `r` away: nothing reads the register before the next write.
    pub fn clear(&mut self, cfg: &Cfg, r: Register) {
        if let Some(slot) = cfg.index(r).and_then(|x| self.regs.get_mut(x)) {
            *slot = None;
        }
    }

    /// The value at the dense index `x` of [`Cfg::index`]; the last one is the accumulator.
    pub fn at(&self, x: usize) -> Option<NodeId> {
        match self.regs.get(x) {
            Some(v) => *v,
            None => self.acc,
        }
    }

    /// Writes the value at the dense index `x`.
    pub fn put(&mut self, x: usize, v: Option<NodeId>) {
        match self.regs.get_mut(x) {
            Some(slot) => *slot = v,
            None => self.acc = v,
        }
    }

    /// The frame state before instruction `i`: exactly the registers that are live there (rule F1 of
    /// the states).
    pub fn state(&self, cfg: &Cfg, i: usize) -> Result<FrameState, Refusal> {
        let bc = cfg.insns[i].offset;
        let bad = Refusal::Bytecode(bc);
        let mut regs = Vec::new();
        for r in cfg.live_before(i) {
            regs.push((r, self.get(cfg, r).ok_or(bad)?));
        }
        let acc = if cfg.acc_is_live(i) {
            Some(self.acc.ok_or(bad)?)
        } else {
            None
        };
        Ok(FrameState::new(bc, acc, regs))
    }
}

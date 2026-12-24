//! The generator steps: `SuspendGenerator`, `ResumeGenerator` and `GeneratorGetResumeMode`.
//!
//! A generator function, an async function and an async generator run the same 3 steps, and each
//! `yield` or `await` has one of each. So a site is short, and the work is 1 time per function:
//!
//! ```text
//!  suspend site   T3 = the suspend id; near_call SUSPEND n; Ne: a miss -> step1; the return seam
//!  SUSPEND n      T0 = the generator, T1 = its REGS cell, and every test; a miss changes nothing
//!                 the registers n-1 .. 0 into the REGS cell (a smaller n enters further down)
//!                 the parameters, the context, the state; an async function gives its promise
//!  resume site    near_call RESUME n; Ne: a miss -> step1; the next instruction
//!  RESUME n       T0 and T1 as above, and every test; a miss changes nothing
//!                 the registers n-1 .. 0 from the REGS cell, whose slots get undefined
//!                 acc = the sent value; its slot and the parameters get undefined
//! ```
//!
//! The tests are those of the T0 bodies (`ep9_vm::generator`, `fast_suspend` and `fast_resume`):
//! a GENERATOR cell of the closure of the frame that has a REGS cell. The maker of the generator sized
//! that cell for the function: the input, the parameters, every register. The verifier checked that
//! the list lies in the registers. So no length is tested. A suspend also needs the state "executing",
//! and it misses when the barrier would log one of the 2 cells: `step1` logs it. No GC point comes
//! between the barrier test and the last store.
//!
//! A list above [`LIST_MAX`] keeps the step form: T0 copies a long list faster than this text.

use ep9_bytecode::{Instruction, Opcode, RuntimeId};
use ep9_masm::Label;

use super::Emitter;
use crate::ops::{Base, Cc, R};
use crate::request::{Refusal, flags};

/// The longest register list with inline text (`ep9_vm::generator::HOT_LIST`).
const LIST_MAX: i64 = 64;

/// What the 2 routines need of a site.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Saved {
    /// The frame slot of the generator.
    generator: i64,
    /// The frame slot of the first register of the list.
    first: i64,
    /// The registers in the list.
    count: i64,
}

/// The routines that the sites of a function go to.
#[derive(Debug, Default)]
pub(super) struct Generators {
    suspend: Vec<(Saved, Label)>,
    resume: Vec<(Saved, Label)>,
}

impl Emitter<'_, '_> {
    /// True if the register list of `insn` (`SuspendGenerator` or `ResumeGenerator`) is short enough
    /// for the routines.
    pub(super) fn generator_inline(&self, insn: &Instruction<'_>) -> bool {
        // The miss of a last instruction has no place to go on.
        (0..=LIST_MAX).contains(&insn.operand(2))
            && (insn.next_offset() as usize) < self.req.bytecode.len()
    }

    /// True for `CallRuntime GeneratorGetResumeMode(g)`.
    pub(super) fn is_resume_mode(insn: &Instruction<'_>) -> bool {
        insn.opcode == Opcode::CallRuntime
            && insn.operand(0) == RuntimeId::GeneratorGetResumeMode as i64
            && insn.operand(2) == 1
    }

    fn saved(&self, insn: &Instruction<'_>) -> Saved {
        Saved {
            generator: self.slot(insn.operand(0)),
            first: self.slot(insn.operand(1)),
            count: insn.operand(2),
        }
    }

    /// `SuspendGenerator generator, registers, count, id`.
    pub(super) fn suspend_generator(&mut self, insn: &Instruction<'_>) -> Result<(), Refusal> {
        let id = i32::try_from(insn.operand(3)).map_err(|_| Refusal::Bytecode(insn.offset))?;
        let saved = self.saved(insn);
        let to = match self.generators.suspend.iter().find(|s| s.0 == saved) {
            Some(s) => s.1,
            None => {
                let l = self.new_label();
                self.generators.suspend.push((saved, l));
                l
            }
        };
        let id = self.req.layout.values.int32_tag | u64::from(id as u32);
        // `step1` pops the frame, or it gives the internal error of a frame with no such generator.
        let miss = self.miss(self.req.layout.rt.step1, insn)?;
        self.ops.mov_imm(R::T3, id)?;
        self.ops.near_call(to)?;
        self.ops.jcc(Cc::Ne, miss)?;
        let exit = if self.threaded() {
            self.ret_exit
        } else {
            self.epilogue
        };
        Ok(self.ops.jmp(exit)?)
    }

    /// `ResumeGenerator generator, registers, count`.
    pub(super) fn resume_generator(&mut self, insn: &Instruction<'_>) -> Result<(), Refusal> {
        let saved = self.saved(insn);
        let to = match self.generators.resume.iter().find(|s| s.0 == saved) {
            Some(s) => s.1,
            None => {
                let l = self.new_label();
                self.generators.resume.push((saved, l));
                l
            }
        };
        let miss = self.miss(self.req.layout.rt.step1, insn)?;
        self.ops.near_call(to)?;
        Ok(self.ops.jcc(Cc::Ne, miss)?)
    }

    /// `CallRuntime GeneratorGetResumeMode, generator`: a field of the generator.
    pub(super) fn resume_mode(&mut self, insn: &Instruction<'_>) -> Result<(), Refusal> {
        let l = self.req.layout;
        let miss = self.miss(l.rt.step1, insn)?;
        self.ops.ld_slot(R::T0, self.slot(insn.operand(1)))?;
        self.ops.is_cell(R::T0, l.values.not_cell_mask, miss)?;
        self.ops
            .is_kind(R::T0, l.heap.kind_off, l.generator.kind, miss)?;
        Ok(self.ops.ld(
            R::Acc,
            Base::R(R::T0),
            i64::from(l.generator.resume_mode_off),
        )?)
    }

    /// T0 = the generator of `s` and T1 = its REGS cell, or `miss`. T2 has no meaning after it.
    fn own_regs(&mut self, s: Saved, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let g = l.generator;
        self.ops.ld_slot(R::T0, s.generator)?;
        self.ops.is_cell(R::T0, l.values.not_cell_mask, miss)?;
        self.ops.is_kind(R::T0, l.heap.kind_off, g.kind, miss)?;
        self.ops
            .ld(R::T1, Base::R(R::T0), i64::from(g.function_off))?;
        self.ops.ld(R::T2, Base::Fp, i64::from(l.fp_callee))?;
        self.ops.cmp(R::T1, R::T2)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld(R::T1, Base::R(R::T0), i64::from(g.regs_off))?;
        // Undefined once the generator is closed.
        Ok(self.ops.is_cell(R::T1, l.values.not_cell_mask, miss)?)
    }

    /// The offset in the REGS cell of the value `i`: 0 is the input, then the parameters, then the
    /// registers.
    fn saved_off(&self, i: i64) -> i64 {
        i64::from(self.req.layout.generator.regs_data) + 8 * i
    }

    /// The routines of the generator steps that the body of this function has used.
    pub(super) fn generator_routines(&mut self) -> Result<(), Refusal> {
        let Generators {
            mut suspend,
            mut resume,
        } = std::mem::take(&mut self.generators);
        if suspend.is_empty() && resume.is_empty() {
            return Ok(());
        }
        // No call, so no site needs a row of its own (`Emitter::routines`).
        self.site(0)?;
        // The longest list of a register place first: its text falls into the copies.
        suspend.sort_by_key(|a| core::cmp::Reverse(a.0));
        resume.sort_by_key(|a| core::cmp::Reverse(a.0));
        let same = |a: &(Saved, Label), b: &(Saved, Label)| {
            (a.0.generator, a.0.first) == (b.0.generator, b.0.first)
        };
        for sites in suspend.chunk_by(same) {
            self.suspend_routine(sites)?;
        }
        for sites in resume.chunk_by(same) {
            self.resume_routine(sites)?;
        }
        Ok(())
    }

    /// `n - 1 .. 0`: `copy` of each register of the longest list of `sites`, with `check` and the way
    /// into the copies for each other list.
    fn copies(
        &mut self,
        sites: &[(Saved, Label)],
        mut check: impl FnMut(&mut Self, Saved) -> Result<(), Refusal>,
        mut copy: impl FnMut(&mut Self, Saved, i64) -> Result<(), Refusal>,
    ) -> Result<(), Refusal> {
        let mut into = Vec::with_capacity(sites.len());
        for &(s, label) in sites {
            into.push((s.count, self.new_label(), label));
        }
        // The other lists come before the longest one, which goes on with no jump.
        for i in (0..sites.len()).rev() {
            let (_, to, label) = into[i];
            self.ops.bind(label)?;
            self.ops.near_pad()?;
            check(self, sites[i].0)?;
            if i > 0 {
                self.ops.jmp(to)?;
            }
        }
        let mut next = into.iter().peekable();
        for k in (0..sites[0].0.count).rev() {
            if let Some(&(_, to, _)) = next.next_if(|e| e.0 == k + 1) {
                self.ops.bind(to)?;
            }
            copy(self, sites[0].0, k)?;
        }
        for &(_, to, _) in next {
            self.ops.bind(to)?;
        }
        Ok(())
    }

    fn suspend_routine(&mut self, sites: &[(Saved, Label)]) -> Result<(), Refusal> {
        let l = self.req.layout;
        let g = l.generator;
        let params = i64::from(self.req.parameter_count);
        let (done, miss) = (self.new_label(), self.new_label());
        self.copies(
            sites,
            |e, s| {
                e.own_regs(s, miss)?;
                e.ops.ld(R::T2, Base::R(R::T0), i64::from(g.state_off))?;
                e.ops.cmp_imm(R::T2, g.executing)?;
                e.ops.jcc(Cc::Ne, miss)?;
                e.barrier(R::T0, miss)?;
                e.barrier(R::T1, miss)
            },
            |e, s, k| {
                e.ops.ld_slot(R::T2, s.first + k)?;
                let to = e.saved_off(1 + params + k);
                Ok(e.ops.st(R::T2, Base::R(R::T1), to)?)
            },
        )?;
        for p in 0..params {
            self.ops.ld_slot(R::T2, self.slot(-2 - p))?;
            let to = self.saved_off(1 + p);
            self.ops.st(R::T2, Base::R(R::T1), to)?;
        }
        self.ops.ld(R::T2, Base::Fp, i64::from(l.heap.fp_context))?;
        self.ops
            .st(R::T2, Base::R(R::T0), i64::from(g.context_off))?;
        self.ops.st(R::T3, Base::R(R::T0), i64::from(g.state_off))?;
        // The caller of an async function gets its promise. A module body with an `await` has no
        // flag of its own, so the mode says it.
        if self.req.flags & (flags::GENERATOR | flags::ASYNC_GENERATOR) == 0 {
            self.ops.ld(R::T2, Base::R(R::T0), i64::from(g.mode_off))?;
            self.ops.cmp_imm(R::T2, g.async_function)?;
            self.ops.jcc(Cc::Ne, done)?;
            self.ops
                .ld(R::Acc, Base::R(R::T0), i64::from(g.async_off))?;
        }
        self.returns(done, miss)
    }

    fn resume_routine(&mut self, sites: &[(Saved, Label)]) -> Result<(), Refusal> {
        let undefined = self.req.layout.values.undefined;
        let params = i64::from(self.req.parameter_count);
        let (done, miss) = (self.new_label(), self.new_label());
        self.copies(
            sites,
            |e, s| {
                e.own_regs(s, miss)?;
                Ok(e.ops.mov_imm(R::T2, undefined)?)
            },
            |e, s, k| {
                let from = e.saved_off(1 + params + k);
                e.ops.ld(R::T3, Base::R(R::T1), from)?;
                e.ops.st(R::T2, Base::R(R::T1), from)?;
                Ok(e.ops.st_slot(R::T3, s.first + k)?)
            },
        )?;
        self.ops.ld(R::Acc, Base::R(R::T1), self.saved_off(0))?;
        for i in 0..=params {
            self.ops.st(R::T2, Base::R(R::T1), self.saved_off(i))?;
        }
        self.returns(done, miss)
    }
}

//! The functions of a unit by their number: the checks of a callee, its context, its feedback.
//!
//! ```text
//!  the FunctionInfos of a unit:   [ 0 | 1 | .. | own | .. | F | .. ]     1 array, by function id
//!  the frame:                     the word of `own`
//!  CheckTarget F   the Value is a FUNCTION cell ; its word is that of `own` + (F - own) * size
//!  a word of the feedback of F    the vector word of that FunctionInfo ; the word
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | C1 | The text has the distance of two FunctionInfos and no address, so it is good for a unit too. Two closures of one function pass the same check: what differs between them is the context, which comes from the cell itself ([`Op::FunctionContext`](crate::ir::Op::FunctionContext)) |
//! | C2 | The FunctionInfo word of the frame and the one of a FUNCTION cell have one form. So the distance of 2 words is the distance of 2 addresses |
//! | C3 | A function that has no vector yet has a Value that is no cell in its vector word. A check that needs an entry of it leaves |

use ep9_masm::Label;

use crate::ir::{Direct, NodeId, Site, Who};
use crate::mach::{Gp, Mach, Place, Src, Src64};
use crate::request::Refusal;

use super::{Lower, near};

impl<M: Mach> Lower<'_, M> {
    /// The bytes from the FunctionInfo of the frame to the one of `function` (rule C1).
    fn distance(&self, function: u32) -> Result<i32, Refusal> {
        self.between(self.req.function, function)
    }

    /// The same from the one of `own`.
    fn between(&self, own: u32, function: u32) -> Result<i32, Refusal> {
        let by = i64::from(function) - i64::from(own);
        i32::try_from(by * i64::from(self.l.function.size)).map_err(|_| Refusal::Emit)
    }

    /// To `to` if the Value `a` is a function `function` (`when`), or if it is none.
    fn target(
        &mut self,
        a: Gp,
        cell: bool,
        (t, u): (Gp, Gp),
        function: u32,
        when: bool,
        to: Label,
    ) -> Result<(), Refusal> {
        let by = self.distance(function)?;
        let o = self.l.object;
        let no = if when { self.m.new_label() } else { to };
        if !cell {
            self.m.check_cell(a, no)?;
        }
        self.m
            .br_byte(near(a, o.kind)?, o.function_kind, false, no)?;
        self.m.load64(t, Place::Frame(self.l.frame.function_info))?;
        self.m.add_signed(t, by)?;
        self.m.load64(u, near(a, o.function_info)?)?;
        self.m.br_eq64(u, Src64::Reg(t), when, to)?;
        if when {
            self.m.bind(no)?;
        }
        Ok(())
    }

    /// True if input 0 of `n` is a cell for certain.
    fn is_cell(&self, n: NodeId) -> bool {
        let v = self.g.node(n).ins.first();
        v.is_some_and(|v| self.g.node(*v).ty.is(crate::ir::Ty::CELL))
    }

    pub(super) fn check_target(&mut self, n: NodeId, function: u32) -> Result<(), Refusal> {
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        let temps = self.temps(n)?;
        let cell = self.is_cell(n);
        if self.distance(function)? == 0 {
            let slow = self.m.new_label();
            let back = self.m.new_label();
            self.m.load64(temps.0, Place::Frame(self.l.frame.callee))?;
            self.m.br_eq64(a, Src64::Reg(temps.0), false, slow)?;
            self.m.bind(back)?;
            self.cold.push(super::Cold::SelfTarget {
                label: slow,
                back,
                n,
                cell,
            });
        } else {
            self.target(a, cell, temps, function, false, exit)?;
        }
        Ok(self.m.mov(dst, a)?)
    }

    /// The branch on an [`Op::IsTarget`](crate::ir::Op::IsTarget).
    pub(super) fn br_target(
        &mut self,
        n: NodeId,
        function: u32,
        when: bool,
        to: Label,
    ) -> Result<(), Refusal> {
        let a = self.gp(n, 0)?;
        let temps = self.temps(n)?;
        self.target(a, self.is_cell(n), temps, function, when, to)
    }

    pub(super) fn function_context(&mut self, n: NodeId) -> Result<(), Refusal> {
        let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
        let at = near(a, self.l.object.function_context)?;
        Ok(self.m.load64(dst, at)?)
    }

    pub(super) fn const_of(&mut self, n: NodeId, i: u32) -> Result<(), Refusal> {
        let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
        let consts = self.l.function.consts;
        self.seams.word_of(&mut self.m, dst, a, consts)?;
        let at = i.checked_mul(8).ok_or(Refusal::Emit)?;
        Ok(self.m.load64(dst, near(dst, at)?)?)
    }

    // ---- the frames of bodies ----

    /// The offset of the instruction that `n` is for, in the function of its frame.
    pub(super) fn off(&self, n: NodeId) -> u32 {
        let inner = self.g.frame_of(n).filter(|s| s.inline.is_some());
        inner.map_or(self.g.node(n).bc, |s| s.bc)
    }

    /// The distance from the frame of the function to the one that the safepoint `n` runs in.
    pub(super) fn up(&self, n: NodeId) -> Result<i32, Refusal> {
        let inline = self.g.frame_of(n).and_then(|s| s.inline);
        let frame = inline.and_then(|i| self.g.inlines.get(i as usize));
        i32::try_from(frame.map_or(0, |f| 8 * f.base)).map_err(|_| Refusal::Emit)
    }

    /// The frames of the body of the safepoint `n` are whole, behind its sync, and the frame register names the
    /// innermost one. `used`: the registers that the call reads. A throw and a leave go out from there;
    /// [`Lower::leave_frames`] goes back.
    pub(super) fn enter_frames(&mut self, n: NodeId, used: &[Gp]) -> Result<(), Refusal> {
        let Some(frames) = self.passed.sync.frames(n) else {
            return Ok(());
        };
        let undefined = self.l.values.undefined;
        for &r in &frames.fills {
            let to = self.slot(r);
            self.m.store_imm(undefined, to)?;
        }
        let mut free = self
            .machine
            .gp
            .iter()
            .copied()
            .filter(|r| !used.contains(r));
        let (Some(t), Some(u)) = (free.next(), free.next()) else {
            return Err(Refusal::Emit);
        };
        for &i in &frames.headers {
            let f = &self.g.inlines[i as usize];
            let below = f.parent.map_or(0, |p| self.g.inlines[p as usize].base);
            self.seams.header(&mut self.m, f, below, [t, u])?;
        }
        let up = self.up(n)?;
        Ok(self.m.add_signed(self.machine.vm_fp, up)?)
    }

    /// The frame register names the frame of the function again.
    pub(super) fn leave_frames(&mut self, n: NodeId) -> Result<(), Refusal> {
        let up = self.up(n)?;
        Ok(self.m.add_signed(self.machine.vm_fp, -up)?)
    }

    /// Rule L11 of `build/call.rs`: the call `n` whose operands are in the frame, with the frame register on it.
    /// `registers`: those of that frame.
    pub(super) fn direct_call(
        &mut self,
        n: NodeId,
        site: &Site,
        d: &Direct,
        registers: u32,
    ) -> Result<(), Refusal> {
        let (f, o, i) = (self.l.frame, self.l.object, self.l.function);
        let [c, p, info, t, entry] = self.machine.call;
        let (slow, spent, back) = (self.m.new_label(), self.m.new_label(), self.m.new_label());
        let argc = site.args.len() as u32;
        let int = |v: u32| self.l.values.int32(v as i32);
        let undefined = self.l.values.undefined;
        self.m.load64(c, Place::Frame(f.slot(site.callee)))?;
        let mut self_call = false;
        let inline = self.g.frame_of(n).and_then(|s| s.inline);
        match d.who {
            Who::Cell(cell) => {
                self.m.heap_const(t, cell)?;
                self.m.br_eq64(c, Src64::Reg(t), false, slow)?;
                self.m.load64(info, near(c, o.function_info)?)?;
            }
            Who::Function(function) => {
                let own = inline.map_or(self.req.function, |i| self.g.inlines[i as usize].function);
                if own == function {
                    // Self-recursive direct call fast path: `c == fp[callee]` proves function kind
                    // and FunctionInfo in 2 instructions; any other closure falls back to `slow`.
                    self_call = true;
                    self.m.load64(t, Place::Frame(f.callee))?;
                    self.m.br_eq64(c, Src64::Reg(t), false, slow)?;
                    self.m.load64(info, Place::Frame(f.function_info))?;
                } else {
                    self.m.check_cell(c, slow)?;
                    let kind = near(c, o.kind)?;
                    self.m.br_byte(kind, o.function_kind, false, slow)?;
                    self.m.load64(info, near(c, o.function_info)?)?;
                    self.m.load64(t, Place::Frame(f.function_info))?;
                    self.m.add_signed(t, self.between(own, function)?)?;
                    self.m.br_eq64(info, Src64::Reg(t), false, slow)?;
                }
            }
        }
        let above = registers + argc.max(d.params) + 1 + f.header_words;
        self.m.mov(p, self.machine.vm_fp)?;
        self.m.add_imm(p, 8 * above)?;
        let word = |at: i32| Place::At(p, at);
        for (k, &a) in site.args.iter().enumerate() {
            let to = word(f.receiver - 8 * (k as i32 + 1));
            self.m.copy(to, Place::Frame(f.slot(a)))?;
        }
        let undef_stores =
            usize::from(argc < d.params) + usize::from(!d.global && site.this.is_none());
        if undef_stores > 0 {
            self.m.imm64(t, undefined)?;
        }
        for k in argc..d.params {
            let to = word(f.receiver - 8 * (k as i32 + 1));
            self.m.store64(t, to)?;
        }
        match site.this {
            _ if d.global => {
                let global = self.l.cx.global_this;
                self.m.copy(word(f.receiver), Place::Cx(global))?;
            }
            Some(r) => self.m.copy(word(f.receiver), Place::Frame(f.slot(r)))?,
            None => self.m.store64(t, word(f.receiver))?,
        }
        self.m.store64(c, word(f.callee))?;
        self.m.store_imm(int(argc), word(f.argc))?;
        self.m.store64(info, word(f.function_info))?;
        if undef_stores > 0 {
            self.m.store64(t, word(f.new_target))?;
        } else {
            self.m.store_imm(undefined, word(f.new_target))?;
        }
        // Only reuse `fp[context]` when no `PushContext`/`PopContext` could have changed it
        // (`inline` frames forbid PushContext/PopContext in `build/leaf.rs`; outermost frames need `fixed_ctx`).
        if self_call && (inline.is_some() || self.fixed_ctx) {
            self.m.load64(t, Place::Frame(f.context))?;
        } else {
            self.m.load64(t, near(c, o.function_context)?)?;
        }
        self.m.store64(t, word(f.context))?;
        self.m.store_imm(int(0), word(f.bytecode_offset))?;
        let off = self.off(n);
        self.m
            .store_imm(int(off), Place::Frame(f.bytecode_offset))?;
        // Code of form T, the end of the stack, the budget.
        self.seams.address(&mut self.m, info)?;
        self.m.load8(t, near(info, i.push)?)?;
        let bit = Src::Imm(i.push_t0.into());
        self.m.int32(crate::ir::Int32Op::And, t, t, bit, None)?;
        self.m.br_int32(crate::ir::Cond::Ne, t, Src::Imm(0), slow)?;
        self.m.mov(t, p)?;
        self.m.add_imm(t, 8 * d.registers)?;
        self.m.br_above(t, Place::Cx(self.l.cx.stack_limit), slow)?;
        self.m.load64(entry, near(info, i.slot_entry)?)?;
        self.m.budget_dec(self.l.cx.budget, spent)?;
        let vector = self.data.then_some(i.vector);
        self.seams.direct(&mut self.m, off, vector)?;
        self.m.bind(back)?;
        self.cold.push(super::Cold::Site {
            slow,
            spent,
            back,
            n,
        });
        Ok(())
    }

    /// The registers of `n` that the table call or the text of the site reads.
    pub(super) fn used(&self, n: NodeId) -> Result<Vec<Gp>, Refusal> {
        let ins = 0..self.g.node(n).ins.len();
        ins.map(|i| self.gp(n, i)).collect()
    }

    /// `t` = the FEEDBACK cell of the function `function` of the unit; to `exit` if it has none (rule C3).
    pub(super) fn vector_of(&mut self, t: Gp, function: u32, exit: Label) -> Result<(), Refusal> {
        let by = self.distance(function)?;
        self.seams.other_info(&mut self.m, t, by)?;
        self.m.load64(t, near(t, self.l.function.vector)?)?;
        Ok(self.m.check_cell(t, exit)?)
    }

    /// The word `word` of the FEEDBACK cell `t`.
    pub(super) fn ic_word(&self, t: Gp, word: u32) -> Result<Place, Refusal> {
        near(t, self.l.feedback.slots + 8 * word)
    }
}

//! The inline loads and tests of T1 S6 head 2 that read no feedback: the constant load, the
//! context loads, the boolean results and the truth test.
//!
//! | Opcodes | Inline path | Miss |
//! |---|---|---|
//! | `LdaConstant` | `acc = FunctionInfo.consts[k]`; the cold body of T0 gives the hole for a hole constant, which is the same word, so there is no test | none |
//! | `LdaCurrentContextSlot`, `LdaContextSlot` with depth 0 to 2, their `Immutable` and `Star` forms | each context a cell of kind CONTEXT, the index below its length; then `acc = slot i` (the hole too: the T0 body has no hole test) | leaves for T0 |
//! | `LogicalNot`, `TestNull` | a bit compare of the accumulator | none |
//! | `ToBooleanLogicalNot`, `ToBoolean` | the tests of `JumpIfToBooleanTrue` | none |
//! | `ThrowReferenceErrorIfHole` | `acc == hole` leaves for T0, which throws | none |
//! | `ToNumeric`, `ToNumber` | an int32 stays; a double: `templates/number.rs` | `step1` (it records or calls) |
//!
//! The T0 bodies of these paths record nothing (H38 R11): the opcodes have no feedback slot,
//! or (`ToNumeric`, `ToNumber`) T0 leaves the slot as it is for an int32.
//!
//! A context load or store has only the tests that no access before it did (`templates/block.rs`).
//!
//! A boolean result before a `JumpIfTrue` or `JumpIfFalse` jumps for it, as a compare does
//! (rules CB-1 to CB-3, `templates/inline.rs`): [`Emitter::ways`] for the tests that jump,
//! [`Emitter::bool_result`] for the flags. The accumulator gets the boolean only when an instruction
//! on one of the 2 ways can read it, and the plain jump is in a cold block when only the miss goes
//! there.

use ep9_bytecode::{Instruction, Opcode, TypeOfLiteral, decode_at};
use ep9_masm::Label;

use super::shared::{Near, Own};
use super::{Cold, Emitter};
use crate::classes::Miss;
use crate::ops::{Base, Cc, F, R};
use crate::request::Refusal;

/// A compare that jumps for the instruction after it.
#[derive(Clone, Copy, Debug)]
struct Fused {
    /// Where the jump goes on true.
    yes: Label,
    /// Where it goes on false.
    no: Label,
    /// Nothing reads the accumulator on the 2 ways.
    dead: bool,
    /// The way whose instruction comes right after the compare in the text: `yes` for true. `None`:
    /// neither (the plain jump comes there).
    falls: Option<bool>,
}

/// The 2 ways out of the tests of an instruction that gives a boolean ([`Emitter::ways`]).
#[derive(Clone, Copy, Debug)]
pub(super) struct Ways {
    /// The tests go here for true.
    pub(super) yes: Label,
    /// The tests go here for false.
    pub(super) no: Label,
    /// With a boolean to write at `yes` and `no`: where they go on.
    write: Option<(Label, Label)>,
    /// The instruction that comes right after the tests in the text.
    falls: Option<Label>,
}

/// The most steps up the context chain with an inline path (the text size).
const CONTEXT_DEPTH: i64 = 2;

impl Emitter<'_, '_> {
    /// The places of a context load or store: the register of its first context (`None`: the
    /// current context), the slot index, the depth, the `Star` register. `None`: neither.
    pub(super) fn context_operands(
        insn: &Instruction<'_>,
    ) -> Option<(Option<i64>, i64, i64, Option<i64>)> {
        use Opcode as O;
        let o = |i: usize| insn.operand(i);
        Some(match insn.opcode {
            O::LdaCurrentContextSlot | O::LdaImmutableCurrentContextSlot => (None, o(0), 0, None),
            O::LdaCurrentContextSlotStar => (None, o(0), 0, Some(o(1))),
            O::LdaContextSlot | O::LdaImmutableContextSlot => (Some(o(0)), o(1), o(2), None),
            O::LdaContextSlotStar => (Some(o(0)), o(1), o(2), Some(o(3))),
            O::StaCurrentContextSlot => (None, o(0), 0, None),
            O::StaContextSlot => (Some(o(0)), o(1), o(2), None),
            _ => return None,
        })
    }

    /// True if the context load or store `insn` has the inline form: a short chain, and an index
    /// whose byte offset fits a 32-bit displacement.
    pub(super) fn context_inline(insn: &Instruction<'_>) -> bool {
        Self::context_operands(insn)
            .is_some_and(|(_, i, depth, _)| depth <= CONTEXT_DEPTH && (0..(1 << 27)).contains(&i))
    }

    /// Walks the context chain for `insn` into `R::T0`, with the tests that the function has not done
    /// on every way to here (`templates/block.rs`): each context is a cell of kind CONTEXT, and the last
    /// one has the slots of this access and of the later ones. The front end makes no other code; a
    /// test that fails leaves for T0, which does this instruction (or throws) and the rest of the frame.
    fn context_walk_and_check(
        &mut self,
        insn: &Instruction<'_>,
        from: Option<i64>,
        i: i64,
        depth: i64,
    ) -> Result<(), Refusal> {
        let (v, h) = (self.req.layout.values, self.req.layout.heap);
        match from {
            Some(r) => {
                let s = self.slot(r);
                self.ops.ld_slot(R::T0, s)?;
            }
            None => self.ops.ld(R::T0, Base::Fp, i64::from(h.fp_context))?,
        }
        let proof = self.context_proof(insn, from, i, depth);
        let proof = proof.map(|p| (p, self.leave_block(insn)));
        for hop in 0..=depth {
            if hop != 0 {
                self.ops
                    .ld(R::T0, Base::R(R::T0), i64::from(h.context_previous))?;
            }
            if let Some((p, out)) = proof
                && hop > p.hops
            {
                self.ops.is_cell(R::T0, v.not_cell_mask, out)?;
                self.ops.is_kind(R::T0, h.kind_off, h.kind_context, out)?;
            }
        }
        let Some((p, out)) = proof else {
            return Ok(());
        };
        // The length is an int32 Value, 0 or more: each index of the proof is below it when the count
        // is not above it.
        self.ops
            .ld(R::T1, Base::R(R::T0), i64::from(h.context_length))?;
        self.ops.cmp32_imm(R::T1, p.slots as u32)?;
        self.ops.jcc(Cc::Lo, out)?;
        Ok(())
    }

    /// The context loads: the T0 `ctx_walk` and `ctx_load`.
    pub(super) fn context_load(&mut self, insn: &Instruction<'_>) -> Result<(), Refusal> {
        let h = self.req.layout.heap;
        let (from, i, depth, star) =
            Self::context_operands(insn).ok_or(Refusal::Bytecode(insn.offset))?;
        self.context_walk_and_check(insn, from, i, depth)?;
        let at = i64::from(h.context_slots) + 8 * i + i64::from(self.req.tests.slot_bias);
        self.ops.ld(R::Acc, Base::R(R::T0), at)?;
        if let Some(dst) = star {
            let dst = self.slot(dst);
            self.ops.st_slot(R::Acc, dst)?;
        }
        Ok(())
    }

    /// The context stores (`StaCurrentContextSlot`, `StaContextSlot`): the T0 `ctx_walk` and
    /// `ctx_store` (`object::context_set`), with the GC write barrier on the `CONTEXT` cell in
    /// `R::T0` whenever the accumulator holds a cell. Preserves `R::Acc`.
    pub(super) fn context_store(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, s) = (l.values, l.heap, l.store);
        let (from, i, depth, _) =
            Self::context_operands(insn).ok_or(Refusal::Bytecode(insn.offset))?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        self.context_walk_and_check(insn, from, i, depth)?;
        let write = self.new_label();
        self.ops.is_cell(R::Acc, v.not_cell_mask, write)?;
        if !self.req.tests.drop_barrier {
            self.ops.barrier(R::T0, s.heap_word, s.gc_state, miss)?;
        }
        self.ops.bind(write)?;
        let at = i64::from(h.context_slots) + 8 * i + i64::from(self.req.tests.slot_bias);
        self.ops.st(R::Acc, Base::R(R::T0), at)?;
        Ok(())
    }

    /// The module environment slot index for `LdaModuleVariable cell, depth`, or `None` if the
    /// cell is invalid, out of displacement range, or statically deeper than the inline walk.
    pub(super) fn module_cell_slot(&self, insn: &Instruction<'_>) -> Option<u32> {
        let cell = i32::try_from(insn.operand(0)).ok()?;
        let depth = insn.operand(1);
        if cell == 0 || !(0..=CONTEXT_DEPTH + 1).contains(&depth) {
            return None;
        }
        let n = cell.unsigned_abs() - 1;
        let slot = self
            .req
            .layout
            .module
            .env_cells
            .checked_add(n.checked_mul(2)?)?
            .checked_add(u32::from(cell < 0))?;
        (slot < (1 << 27)).then_some(slot)
    }

    /// `LdaModuleVariable cell, depth`: walks up to `CONTEXT_DEPTH + 1` context hops to the
    /// enclosing `MODULE` cell, loads its environment `CONTEXT`, reads box `slot` (an `ELEMENTS`
    /// cell of capacity >= 1), and loads element 0 (including the TDZ hole, checked by a
    /// following `ThrowReferenceErrorIfHole`).
    pub(super) fn module_load(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, m) = (l.values, l.heap, l.module);
        let slot = self
            .module_cell_slot(insn)
            .ok_or(Refusal::Bytecode(insn.offset))?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        let check_module = self.new_label();
        self.ops.ld(R::T0, Base::Fp, i64::from(h.fp_context))?;
        for _ in 0..=CONTEXT_DEPTH {
            self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
            self.ops
                .is_kind(R::T0, h.kind_off, h.kind_context, check_module)?;
            self.ops
                .ld(R::T0, Base::R(R::T0), i64::from(h.context_previous))?;
        }
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.bind(check_module)?;
        self.ops.is_kind(R::T0, h.kind_off, m.kind, miss)?;
        // T0 = module environment CONTEXT cell.
        self.ops
            .ld(R::T0, Base::R(R::T0), i64::from(m.environment))?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.is_kind(R::T0, h.kind_off, h.kind_context, miss)?;
        self.ops
            .ld(R::T1, Base::R(R::T0), i64::from(h.context_length))?;
        self.ops
            .cmp32_imm(R::T1, slot + 1 + self.req.tests.slot_bias / 8)?;
        self.ops.jcc(Cc::Lo, miss)?;
        let at =
            i64::from(h.context_slots) + 8 * i64::from(slot) + i64::from(self.req.tests.slot_bias);
        self.ops.ld(R::T0, Base::R(R::T0), at)?;
        // T0 = box (ELEMENTS cell of capacity >= 1).
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.is_kind(R::T0, h.kind_off, h.kind_elements, miss)?;
        self.ops
            .ld(R::T1, Base::R(R::T0), i64::from(h.elements_capacity))?;
        self.ops.cmp32_imm(R::T1, 1)?;
        self.ops.jcc(Cc::Lo, miss)?;
        self.ops
            .ld(R::Acc, Base::R(R::T0), i64::from(h.elements_data))?;
        Ok(())
    }

    /// `LdaConstant k`.
    pub(super) fn constant(&mut self, insn: &Instruction<'_>) -> Result<(), Refusal> {
        let l = self.req.layout;
        self.ops
            .ld(R::T0, Base::Fp, i64::from(l.fp_function_info))?;
        self.ops.untag_native(R::T0, l.native_word_offset)?;
        self.ops
            .ld(R::T0, Base::R(R::T0), i64::from(l.heap.fi_consts))?;
        let at = 8 * insn.operand(0) + i64::from(self.req.tests.slot_bias);
        self.ops.ld(R::Acc, Base::R(R::T0), at)?;
        Ok(())
    }

    /// `acc = cc` over the flags, and the jump of a `JumpIfTrue` or `JumpIfFalse` after `insn`.
    pub(super) fn bool_result(&mut self, insn: &Instruction<'_>, cc: Cc) -> Result<(), Refusal> {
        let v = self.req.layout.values;
        let Some(f) = self.fused(insn, true)? else {
            return Ok(self.ops.set_bool(R::Acc, cc, v.true_, v.false_)?);
        };
        self.jump_fused(f, cc)
    }

    /// The jump `f` over the flags: `cc` is true.
    fn jump_fused(&mut self, f: Fused, cc: Cc) -> Result<(), Refusal> {
        let v = self.req.layout.values;
        // The flags stay over both moves; the accumulator gets the boolean on both ways, as the 2
        // instructions give it, but where nothing reads it.
        let (yes, no) = ((v.true_, f.yes), (v.false_, f.no));
        // The way that jumps, on `cc`, and the other one.
        let (cc, far, near) = if f.falls == Some(true) {
            (cc.not(), no, yes)
        } else {
            (cc, yes, no)
        };
        if !f.dead {
            self.ops.mov_keep(R::Acc, far.0)?;
        }
        self.ops.jcc(cc, far.1)?;
        if !f.dead {
            self.ops.mov_keep(R::Acc, near.0)?;
        }
        if f.falls.is_none() {
            self.ops.jmp(near.1)?;
        }
        Ok(())
    }

    /// The jump that `insn` does for the `JumpIfTrue` or `JumpIfFalse` after it
    /// ([`Emitter::fused_jump`]). `body`: the text after `insn` is the next instruction, so the plain
    /// jump can go out of it (`templates/block.rs`).
    fn fused(&mut self, insn: &Instruction<'_>, body: bool) -> Result<Option<Fused>, Refusal> {
        self.fused_as(insn, body, [Opcode::JumpIfTrue, Opcode::JumpIfFalse], false)
    }

    /// [`Emitter::fused`] for the 2 jumps `on`, for true and for false. `dead`: only when nothing reads
    /// the accumulator.
    fn fused_as(
        &mut self,
        insn: &Instruction<'_>,
        body: bool,
        on: [Opcode; 2],
        dead: bool,
    ) -> Result<Option<Fused>, Refusal> {
        let at = insn.next_offset();
        let Some((yes, no)) = self.fused_jump(insn, on)? else {
            return Ok(None);
        };
        let jump = decode_at(self.req.bytecode, at).map_err(|_| Refusal::Bytecode(at))?;
        let target = jump.jump_target().ok_or(Refusal::Bytecode(at))?;
        let unread = self.acc_dead(target) && self.acc_dead(jump.next_offset());
        if dead && !unread {
            return Ok(None);
        }
        let moved = body && self.move_jump(at);
        Ok(Some(Fused {
            yes,
            no,
            dead: unread,
            falls: moved.then_some(jump.opcode == on[1]),
        }))
    }

    /// True if a `JumpIfTrue` or `JumpIfFalse` after the compare `insn` jumps in its text, and nothing
    /// reads the accumulator after it.
    pub(super) fn unread_jump(&mut self, insn: &Instruction<'_>) -> Result<bool, Refusal> {
        let on = [Opcode::JumpIfTrue, Opcode::JumpIfFalse];
        if self.fused_jump(insn, on)?.is_none() {
            return Ok(false);
        }
        let at = insn.next_offset();
        let jump = decode_at(self.req.bytecode, at).map_err(|_| Refusal::Bytecode(at))?;
        let target = jump.jump_target().ok_or(Refusal::Bytecode(at))?;
        Ok(self.acc_dead(target) && self.acc_dead(jump.next_offset()))
    }

    /// The labels for the tests of `insn`, which gives a boolean; [`Emitter::end_ways`] ends them.
    pub(super) fn ways(&mut self, insn: &Instruction<'_>, body: bool) -> Result<Ways, Refusal> {
        let next = self.label(insn.next_offset())?;
        let fused = self.fused(insn, body)?;
        let f = fused.unwrap_or(Fused {
            yes: next,
            no: next,
            dead: false,
            falls: Some(true),
        });
        let falls = f.falls.filter(|_| body);
        let falls = falls.map(|yes| if yes { f.yes } else { f.no });
        Ok(if f.dead {
            Ways {
                yes: f.yes,
                no: f.no,
                write: None,
                falls,
            }
        } else {
            Ways {
                yes: self.new_label(),
                no: self.new_label(),
                write: Some((f.yes, f.no)),
                falls,
            }
        })
    }

    /// The end of the tests, on the way `yes`: `acc = true` at `Ways::yes` and `acc = false` at
    /// `Ways::no` when something reads it, then the instruction where that way goes on.
    pub(super) fn end_ways(&mut self, w: Ways, yes: bool) -> Result<(), Refusal> {
        let v = self.req.layout.values;
        let Some((to_yes, to_no)) = w.write else {
            let to = if yes { w.yes } else { w.no };
            if w.falls != Some(to) {
                self.ops.jmp(to)?;
            }
            return Ok(());
        };
        let mut blocks = [(w.yes, v.true_, to_yes), (w.no, v.false_, to_no)];
        if !yes {
            blocks.reverse();
        }
        for (i, (at, value, to)) in blocks.into_iter().enumerate() {
            self.ops.bind(at)?;
            self.ops.mov_imm(R::Acc, value)?;
            if i == 0 || w.falls != Some(to) {
                self.ops.jmp(to)?;
            }
        }
        Ok(())
    }

    /// The end of an instruction whose result is false here. `write`: also where nothing reads it (an
    /// instruction with no text has no site).
    pub(super) fn always_false(
        &mut self,
        insn: &Instruction<'_>,
        write: bool,
    ) -> Result<(), Refusal> {
        let v = self.req.layout.values;
        let fused = self.fused(insn, true)?;
        if write || fused.is_none_or(|f| !f.dead) {
            self.ops.mov_imm(R::Acc, v.false_)?;
        }
        if let Some(f) = fused.filter(|f| f.falls != Some(false)) {
            self.ops.jmp(f.no)?;
        }
        Ok(())
    }

    /// ToBoolean of the accumulator (`conv::to_boolean`): goes to `yes` or `no`, with no miss, for T0
    /// records nothing here. Preserves `R::Acc`.
    ///
    /// ```text
    ///  the body           true: yes; false, undefined, null: no; an object: yes
    ///  a block (1)        an int32, at the first sites of a function
    ///  the 2 routines     a string, a symbol, a BigInt; an int32, a double (`templates/shared.rs`)
    /// ```
    ///
    /// An accumulator that is an int32 for sure (`templates/block.rs`) has 1 test and no block.
    pub(super) fn truthy(
        &mut self,
        insn: &Instruction<'_>,
        yes: Label,
        no: Label,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h) = (l.values, l.heap);
        // The 2 opcodes that write a boolean go on with the way `yes`, a jump with the next instruction.
        let next = self.label(insn.next_offset())?;
        let writes = matches!(insn.opcode, Opcode::ToBooleanLogicalNot | Opcode::ToBoolean);
        let falls = writes || next == yes;
        if self.facts.int32 {
            if falls {
                return Ok(self.ops.jz32(R::Acc, no)?);
            }
            self.ops.cmp32_imm(R::Acc, 0)?;
            self.ops.jcc(Cc::Ne, yes)?;
            return if next == no {
                Ok(())
            } else {
                Ok(self.ops.jmp(no)?)
            };
        }
        let (no_cell, no_object) = (self.new_label(), self.new_label());
        self.ops.cmp_imm(R::Acc, v.true_)?;
        self.ops.jcc(Cc::Eq, yes)?;
        // false, undefined and null are small numbers, and no other Value of JS code is below them: a
        // cell is an address, a number has high bits. So 1 compare finds the 3.
        let falsy = v.false_.max(v.undefined).max(v.null);
        self.ops.cmp_imm(R::Acc, falsy + 1)?;
        self.ops.jcc(Cc::Lo, no)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, no_cell)?;
        // The kinds of a string, a symbol and a BigInt are below those of the objects, and each other
        // cell is true too.
        if falls {
            self.ops
                .kind_below(R::Acc, h.kind_off, h.kind_object, no_object)?;
        } else {
            self.ops
                .kind_outside(R::Acc, h.kind_off, 0, h.kind_object - 1, yes)?;
            self.ops.jmp(no_object)?;
        }
        let own = self.own_site(Own::Truth);
        self.cold.push(Cold::Truth {
            no_cell,
            no_object,
            off: insn.offset,
            yes,
            no,
            own,
        });
        Ok(())
    }

    /// The block of [`Cold::Truth`]: the calls of the 2 routines, for a value that is no cell and for a
    /// string, a symbol or a BigInt. `own`: an int32 needs no call.
    pub(super) fn truth_block(
        &mut self,
        [no_cell, no_object]: [Label; 2],
        yes: Label,
        no: Label,
        own: bool,
    ) -> Result<(), Refusal> {
        self.ops.bind(no_cell)?;
        if own {
            let other = self.new_label();
            self.ops
                .is_int32(R::Acc, self.req.layout.values.int32_tag, other)?;
            self.ops.jz32(R::Acc, no)?;
            self.ops.jmp(yes)?;
            self.ops.bind(other)?;
        }
        for (at, cell) in [(None, false), (Some(no_object), true)] {
            if let Some(at) = at {
                self.ops.bind(at)?;
            }
            let to = self.near(Near::Truth { cell });
            self.ops.near_call(to)?;
            self.ops.jcc(Cc::Eq, yes)?;
            self.ops.jmp(no)?;
        }
        Ok(())
    }

    /// The body of [`Near::Truth`]: `yes` when ToBoolean of the accumulator is true, else `no`. `cell`:
    /// it is a cell of a kind below the objects; else it is no cell, no boolean, no undefined and no
    /// null.
    pub(super) fn truth_body(&mut self, cell: bool, yes: Label, no: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, n) = (l.values, l.heap, l.length);
        let other = self.new_label();
        if cell {
            // Each one has its length in the low half of a word: `0n` has no digits.
            self.ops.is_string(R::Acc, h.kind_off, n.kind_last, other)?;
            self.ops
                .ld(R::T0, Base::R(R::Acc), i64::from(n.string_length))?;
            self.ops.jz32(R::T0, no)?;
            self.ops.jmp(yes)?;
            self.ops.bind(other)?;
            self.ops.is_kind(R::Acc, h.kind_off, h.kind_bigint, yes)?;
            self.ops
                .ld(R::T0, Base::R(R::Acc), i64::from(n.bigint_length))?;
            self.ops.jz32(R::T0, no)?;
            return Ok(self.ops.jmp(yes)?);
        }
        self.ops.is_int32(R::Acc, v.int32_tag, other)?;
        self.ops.jz32(R::Acc, no)?;
        self.ops.jmp(yes)?;
        self.ops.bind(other)?;
        let number = self.new_label();
        self.ops
            .is_no_number(R::Acc, l.number.double_offset, number)?;
        // The hole.
        self.ops.jmp(yes)?;
        self.ops.bind(number)?;
        self.ops
            .num_to_f(F::F0, R::Acc, l.number.double_offset, no)?;
        self.ops.mov_imm(R::T0, 0)?;
        self.ops.raw_to_f(F::F1, R::T0)?;
        // NaN is on neither side of 0.
        self.ops.f_jcc(Cc::Lt, F::F0, F::F1, yes)?;
        self.ops.f_jcc(Cc::Gt, F::F0, F::F1, yes)?;
        Ok(self.ops.jmp(no)?)
    }

    /// `x & imm` right before a `JumpIfToBooleanTrue` or `JumpIfToBooleanFalse` that nothing but it
    /// reads: the jump over the flags of the bits, and no result. False, and no code, for another place.
    pub(super) fn mask_test(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<bool, Refusal> {
        let to_boolean = [Opcode::JumpIfToBooleanTrue, Opcode::JumpIfToBooleanFalse];
        let Some(f) = self.fused_as(insn, true, to_boolean, true)? else {
            return Ok(false);
        };
        self.int32_operands(miss, insn, false)?;
        self.ops.tst32_imm(R::Acc, insn.operand(0) as i32)?;
        self.jump_fused(f, Cc::Ne)?;
        Ok(true)
    }

    /// `TestTypeOf literal`: matches T0 `ops::TestTypeOf` for all 9 `TypeOfLiteral` values
    /// (with no miss, fusing with a following `JumpIfTrue` / `JumpIfFalse`).
    pub(super) fn test_type_of(&mut self, insn: &Instruction<'_>) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, n) = (l.values, l.heap, l.length);
        let lit = u8::try_from(insn.operand(0))
            .ok()
            .and_then(TypeOfLiteral::from_u8)
            .ok_or(Refusal::Bytecode(insn.offset))?;
        match lit {
            TypeOfLiteral::Undefined => {
                self.ops.cmp_imm(R::Acc, v.undefined)?;
                return self.bool_result(insn, Cc::Eq);
            }
            TypeOfLiteral::Other => return self.always_false(insn, true),
            _ => {}
        }
        let ways = self.ways(insn, true)?;
        let (yes, no) = (ways.yes, ways.no);
        let callables = [
            h.kind_function,
            h.kind_bound_function,
            h.kind_proxy_callable,
        ];
        let last = match lit {
            TypeOfLiteral::Number => {
                self.ops.is_no_number(R::Acc, l.number.double_offset, yes)?;
                false
            }
            TypeOfLiteral::String => {
                self.ops.is_cell(R::Acc, v.not_cell_mask, no)?;
                self.ops.is_string(R::Acc, h.kind_off, n.kind_last, no)?;
                true
            }
            TypeOfLiteral::Symbol => {
                self.ops.is_cell(R::Acc, v.not_cell_mask, no)?;
                self.ops.is_kind(R::Acc, h.kind_off, h.kind_symbol, no)?;
                true
            }
            TypeOfLiteral::Boolean => {
                self.ops.cmp_imm(R::Acc, v.true_)?;
                self.ops.jcc(Cc::Eq, yes)?;
                self.ops.cmp_imm(R::Acc, v.false_)?;
                self.ops.jcc(Cc::Eq, yes)?;
                false
            }
            TypeOfLiteral::BigInt => {
                self.ops.is_cell(R::Acc, v.not_cell_mask, no)?;
                self.ops.is_kind(R::Acc, h.kind_off, h.kind_bigint, no)?;
                true
            }
            TypeOfLiteral::Function => {
                self.ops.is_cell(R::Acc, v.not_cell_mask, no)?;
                for k in callables {
                    let next_k = self.new_label();
                    self.ops.is_kind(R::Acc, h.kind_off, k, next_k)?;
                    self.ops.jmp(yes)?;
                    self.ops.bind(next_k)?;
                }
                false
            }
            TypeOfLiteral::Object => {
                self.ops.cmp_imm(R::Acc, v.null)?;
                self.ops.jcc(Cc::Eq, yes)?;
                self.ops.is_cell(R::Acc, v.not_cell_mask, no)?;
                self.ops
                    .kind_outside(R::Acc, h.kind_off, h.kind_object, h.kind_object_last, no)?;
                for k in callables {
                    let next_k = self.new_label();
                    self.ops.is_kind(R::Acc, h.kind_off, k, next_k)?;
                    self.ops.jmp(no)?;
                    self.ops.bind(next_k)?;
                }
                true
            }
            TypeOfLiteral::Undefined | TypeOfLiteral::Other => unreachable!(),
        };
        self.end_ways(ways, last)
    }

    /// `ToObject dst` of an object: the object itself. Another value is the step.
    pub(super) fn object_check(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let (v, h) = (self.req.layout.values, self.req.layout.heap);
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        let dst = self.slot(insn.operand(0));
        self.ops.is_cell(R::Acc, v.not_cell_mask, miss)?;
        self.ops
            .kind_outside(R::Acc, h.kind_off, h.kind_object, h.kind_object_last, miss)?;
        Ok(self.ops.st_slot(R::Acc, dst)?)
    }

    /// The tests of the accumulator that give a boolean, and the hole check.
    pub(super) fn acc_test(&mut self, insn: &Instruction<'_>) -> Result<(), Refusal> {
        use Opcode as O;
        let v = self.req.layout.values;
        let word = match insn.opcode {
            O::LogicalNot => v.false_,
            O::TestNull => v.null,
            O::TestUndefined => v.undefined,
            O::ThrowReferenceErrorIfHole => {
                // T0 throws.
                let hole = self.leave_block(insn);
                self.ops.cmp_imm(R::Acc, v.hole)?;
                return Ok(self.ops.jcc(Cc::Eq, hole)?);
            }
            O::ToBoolean => {
                let ways = self.ways(insn, true)?;
                self.truthy(insn, ways.yes, ways.no)?;
                return self.end_ways(ways, true);
            }
            // `ToBooleanLogicalNot`.
            _ => {
                let ways = self.ways(insn, true)?;
                self.truthy(insn, ways.no, ways.yes)?;
                return self.end_ways(ways, false);
            }
        };
        self.ops.cmp_imm(R::Acc, word)?;
        self.bool_result(insn, Cc::Eq)
    }
}

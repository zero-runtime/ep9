//! Inline switch jump tables (`SwitchOnSmi` and `SwitchOnGeneratorState`).
//!
//! Both opcodes emit a direct-branch decision tree over the existing portable `Ops` (no raw
//! offset table in text and no `adr`+`br` jump stub, keeping `ep9_masm` R17 `check_text` and
//! `check_pads` happy):
//!
//! - `<= 6` cases: linear scan (`cmp32_imm` + `jcc(Eq, target)`)
//! - `7..=256` cases: balanced binary search tree (`cmp32_imm` + `jcc(Eq, target)` +
//!   `jcc(Gt, right_label)`)
//! - `> 256` entries, empty/missing constant, or any out-of-range target: `class_here` routes
//!   the instruction to `Class::Step` (`step1`).
//!
//! Neither template modifies `R::Acc`: `SwitchOnGeneratorState` preserves the accumulator on
//! every path (GV-7 / M2-P2-GEN-ACC), and `SwitchOnSmi` only reads it.

use ep9_bytecode::{Constant, Instruction, Opcode};
use ep9_masm::Label;

use super::Emitter;
use crate::classes::Miss;
use crate::ops::{Base, Cc, OpResult, R};
use crate::request::Refusal;

/// Largest jump table size that emits an inline decision tree; larger tables fall back to
/// `step1` (`Class::Step`).
pub(super) const SWITCH_INLINE_MAX: usize = 256;

/// Largest case slice handled by a linear scan before splitting into a binary search tree.
const LINEAR_MAX: usize = 6;

/// Number of entries in `table` reachable by a signed `i32` value `base + i` without `i32`
/// overflow.
fn smi_reachable(table_len: usize, base: i32) -> usize {
    // `i32::MAX - base + 1` fits in `u64` (1 ..= 2^32) for every `i32` `base`.
    let max_fit = (i64::from(i32::MAX) - i64::from(base) + 1).max(0) as u64;
    table_len.min(usize::try_from(max_fit).unwrap_or(usize::MAX))
}

impl Emitter<'_, '_> {
    /// Constant index of the `JumpTable` operand of `SwitchOnSmi` or `SwitchOnGeneratorState`.
    fn switch_table(&self, insn: &Instruction<'_>) -> Option<&[u32]> {
        let op_idx = match insn.opcode {
            Opcode::SwitchOnSmi => 0,
            Opcode::SwitchOnGeneratorState => 1,
            _ => return None,
        };
        let k = usize::try_from(insn.operand(op_idx)).ok()?;
        match self.req.constants.get(k)? {
            Constant::JumpTable(t) => Some(t),
            _ => None,
        }
    }

    /// True if `insn` (`SwitchOnSmi` or `SwitchOnGeneratorState`) can be emitted inline: its
    /// jump table constant is present, non-empty, within [`SWITCH_INLINE_MAX`], and every
    /// reachable entry resolves to a non-zero forward offset within `bytecode`.
    pub(super) fn switch_inline(&self, insn: &Instruction<'_>) -> bool {
        let Some(table) = self.switch_table(insn) else {
            return false;
        };
        if table.is_empty() || table.len() > SWITCH_INLINE_MAX {
            return false;
        }
        let len = match insn.opcode {
            Opcode::SwitchOnSmi => smi_reachable(table.len(), insn.operand(1) as i32),
            Opcode::SwitchOnGeneratorState => table.len(),
            _ => return false,
        };
        let code_len = self.req.bytecode.len();
        table[..len].iter().all(|&delta| {
            delta != 0
                && insn
                    .offset
                    .checked_add(delta)
                    .is_some_and(|t| (t as usize) < code_len)
        })
    }

    /// Inline `SwitchOnGeneratorState(gen_reg, k)`:
    ///
    /// ```text
    ///   T0 = slot(gen_reg)
    ///   T0 == undefined -> next (initial call fast path)
    ///   !is_cell(T0) || !is_kind(T0, KIND_GENERATOR) -> miss (step1)
    ///   T1 = [T0 + GEN_STATE]
    ///   !is_int32(T1) || (T1 as u32) >= table.len() -> miss (step1)
    ///   [T0 + GEN_STATE] = int32(GEN_STATE_EXECUTING)
    ///   dispatch T1 over 0..table.len() (exhaustive; final leaf is unconditional jmp)
    /// ```
    ///
    /// Never clobbers `R::Acc` (preserves GV-7 / M2-P2-GEN-ACC).
    pub(super) fn switch_on_generator_state(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let table = self
            .switch_table(insn)
            .ok_or(Refusal::Bytecode(insn.offset))?
            .to_vec();
        let mut cases = Vec::with_capacity(table.len());
        for (i, delta) in table.into_iter().enumerate() {
            let target_off = insn
                .offset
                .checked_add(delta)
                .ok_or(Refusal::Bytecode(insn.offset))?;
            let target = self.label(target_off)?;
            cases.push((i as i32, target));
        }
        let next = self.label(insn.next_offset())?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;

        let l = self.req.layout;
        let v = l.values;
        let g = l.generator;
        let gen_slot = self.slot(insn.operand(0));

        self.ops.ld_slot(R::T0, gen_slot)?;
        self.ops.cmp_imm(R::T0, v.undefined)?;
        self.ops.jcc(Cc::Eq, next)?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.is_kind(R::T0, l.heap.kind_off, g.kind, miss)?;
        self.ops.ld(R::T1, Base::R(R::T0), i64::from(g.state_off))?;
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        self.ops.cmp32_imm(R::T1, cases.len() as u32)?;
        self.ops.jcc(Cc::Hs, miss)?;
        // Immediate int32 Value: no GC write barrier is needed, and base is Base::R (not Data).
        self.ops.mov_imm(R::T2, g.executing)?;
        self.ops.st(R::T2, Base::R(R::T0), i64::from(g.state_off))?;

        self.emit_switch_tree(R::T1, &cases, None, false)?;
        Ok(())
    }

    /// Inline `SwitchOnSmi(k, base)`:
    ///
    /// ```text
    ///   !is_int32(Acc) -> next
    ///   dispatch (Acc as i32) over reachable keys `base + i` (i < min(table.len(), max_fit))
    ///   miss -> next
    /// ```
    ///
    /// Never modifies `R::Acc`. Entries whose target equals `insn.next_offset()` are dropped
    /// since falling through to `next` is identical (if all entries are dropped, a single
    /// `jmp(next)` keeps the site table PC strictly rising).
    pub(super) fn switch_on_smi(&mut self, insn: &Instruction<'_>) -> Result<(), Refusal> {
        let table = self
            .switch_table(insn)
            .ok_or(Refusal::Bytecode(insn.offset))?
            .to_vec();
        let base = insn.operand(1) as i32;
        let reachable = smi_reachable(table.len(), base);
        let next_off = insn.next_offset();
        let mut cases = Vec::with_capacity(reachable);
        for (i, delta) in table.into_iter().take(reachable).enumerate() {
            let target_off = insn
                .offset
                .checked_add(delta)
                .ok_or(Refusal::Bytecode(insn.offset))?;
            if target_off == next_off {
                continue;
            }
            let target = self.label(target_off)?;
            let key = (i64::from(base) + i as i64) as i32;
            cases.push((key, target));
        }
        let next = self.label(next_off)?;
        if cases.is_empty() {
            // Keep the site table PC strictly rising before the next instruction.
            self.ops.jmp(next)?;
            return Ok(());
        }
        self.ops
            .is_int32(R::Acc, self.req.layout.values.int32_tag, next)?;
        self.emit_switch_tree(R::Acc, &cases, Some(next), true)?;
        Ok(())
    }

    /// Emits a decision tree matching the low 32 bits of `reg` against `cases`, which must be
    /// non-empty and sorted strictly ascending in signed `i32` order.
    ///
    /// - `miss == None`: `reg` is already proven to match one of `cases` (exhaustive), so the
    ///   last entry in each leaf is an unconditional `jmp`.
    /// - `miss == Some(fallthrough)`: unmatched values jump to `fallthrough` (omitted when
    ///   `falls_through` is true because `fallthrough` is the immediately following bytecode
    ///   instruction).
    fn emit_switch_tree(
        &mut self,
        reg: R,
        cases: &[(i32, Label)],
        miss: Option<Label>,
        falls_through: bool,
    ) -> OpResult {
        debug_assert!(!cases.is_empty());
        if cases.len() <= LINEAR_MAX {
            match miss {
                None => {
                    let (last, init) = cases.split_last().expect("non-empty cases");
                    for &(key, target) in init {
                        self.ops.cmp32_imm(reg, key as u32)?;
                        self.ops.jcc(Cc::Eq, target)?;
                    }
                    self.ops.jmp(last.1)?;
                }
                Some(fallthrough) => {
                    for &(key, target) in cases {
                        self.ops.cmp32_imm(reg, key as u32)?;
                        self.ops.jcc(Cc::Eq, target)?;
                    }
                    if !falls_through {
                        self.ops.jmp(fallthrough)?;
                    }
                }
            }
            return Ok(());
        }
        let mid = cases.len() / 2;
        let (pivot_key, pivot_target) = cases[mid];
        let left = &cases[..mid];
        let right = &cases[mid + 1..];
        let right_label = self.new_label();
        self.ops.cmp32_imm(reg, pivot_key as u32)?;
        self.ops.jcc(Cc::Eq, pivot_target)?;
        self.ops.jcc(Cc::Gt, right_label)?;
        self.emit_switch_tree(reg, left, miss, false)?;
        self.ops.bind(right_label)?;
        self.emit_switch_tree(reg, right, miss, falls_through)
    }
}

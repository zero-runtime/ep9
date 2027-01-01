//! The direct construct of form T: a `Construct` is a call of the site, whose routine (`Near::Construct`)
//! writes 2 frames (H14, "`[[Construct]]` from JS") and goes on in the constructor.
//!
//! ```text
//!   T1 = fp + 8 * (registers + stub + argc + 1 + header) ; T1[argument i] = the argument register i
//!   T3 = the callee ; T0 = the word index of the Call slot ; acc = new.target
//!   call the routine with off and argc --> the direct entry DE of the constructor, or the leave to T0
//!   the return address: the object is in acc ; the next instruction
//! ```
//!
//! The frame of the construct stub lies right above the registers of this frame, and its return pc is the
//! marker R of the site. The constructor returns to the construct stub. The return exit of its text
//! (`Emitter::return_exit`) or T0 (`interp::construct_return`) takes the result if it is an object,
//! else the receiver in the stub frame, and goes on at the return pc of the stub frame.

use ep9_bytecode::{Instruction, Opcode};

use super::shared::Near;
use super::{Emitter, SITE_OFFSETS};
use crate::classes::Miss;
use crate::ops::{Base, Cc, R};
use crate::request::Refusal;

/// A direct construct ([`Emitter::construct_site`]).
pub(super) struct ConstructSite {
    /// The frame slot of the callee.
    callee: i64,
    /// The frame slots of the arguments.
    args: Vec<i64>,
    /// The Call slot in the vector.
    slot: u32,
}

impl Emitter<'_, '_> {
    /// The operands of the direct construct `insn`. `None`: another opcode, or more arguments than the slots
    /// above the top frame take.
    pub(super) fn construct_site(&self, insn: &Instruction<'_>) -> Option<ConstructSite> {
        if insn.opcode != Opcode::Construct || insn.offset >= SITE_OFFSETS {
            return None;
        }
        // Checked before collecting (a verified list can hold up to 2^24 locals).
        let above = i64::from(self.req.layout.construct.stub);
        u8::try_from(insn.operand(2) + above).ok()?;
        Some(ConstructSite {
            callee: self.slot(insn.operand(0)),
            args: (0..insn.operand(2)).map(|k| insn.operand(1) + k).collect(),
            slot: u32::try_from(insn.operand(3)).ok()?,
        })
    }

    /// The direct construct of `insn` (module docs).
    pub(super) fn construct_direct(
        &mut self,
        insn: &Instruction<'_>,
        site: &ConstructSite,
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let argc = site.args.len() as u32;
        let above = self.req.register_count + l.construct.stub + argc + 1 + l.header_words;
        self.ops.lea_slot(R::T1, i64::from(above))?;
        self.site_args(&site.args)?;
        self.ops.ld_slot(R::T3, site.callee)?;
        // 2 words for each slot.
        self.ops.mov_imm(R::T0, 2 * u64::from(site.slot))?;
        let entry = l.rt.construct_site;
        self.site_call(Near::Construct, insn.offset, Some(argc), entry)?;
        self.label(insn.next_offset())?;
        Ok(())
    }

    /// The opcodes around a `super(...)`: the constructor of the parent and the 2 tests of `this`, which
    /// throw in the step. (`ThrowIfNotSuperConstructor` is a step: its test is in the FunctionInfo.)
    ///
    /// ```text
    ///  GetSuperConstructor dst            dst = the prototype of the function in the accumulator
    ///  ThrowSuperAlreadyCalledIfNotHole   `this` (the accumulator) is the hole
    ///  ThrowSuperNotCalledIfHole          `this` is not the hole
    /// ```
    pub(super) fn super_step(&mut self, insn: &Instruction<'_>, miss: Miss) -> Result<(), Refusal> {
        let l = self.req.layout;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        match insn.opcode {
            Opcode::GetSuperConstructor => {
                let dst = self.slot(insn.operand(0));
                self.ops.is_cell(R::Acc, l.values.not_cell_mask, miss)?;
                self.ops
                    .is_kind(R::Acc, l.heap.kind_off, l.construct.kind_function, miss)?;
                self.ops.shape_of(R::T0, R::Acc, l.shared.shape_cage)?;
                let proto = i64::from(l.shared.instance.shape_proto);
                self.ops.ld(R::T0, Base::R(R::T0), proto)?;
                self.ops.st_slot(R::T0, dst)?;
            }
            op => {
                let bad = if op == Opcode::ThrowSuperNotCalledIfHole {
                    Cc::Eq
                } else {
                    Cc::Ne
                };
                self.ops.cmp_imm(R::Acc, l.values.hole)?;
                self.ops.jcc(bad, miss)?;
            }
        }
        Ok(())
    }
}

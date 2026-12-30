//! Class I: the T0 fast body as machine code (the S4b subset of the S4 design, section 4).
//!
//! | Opcodes | Inline path | Miss |
//! |---|---|---|
//! | `LdaZero`, `LdaSmi`, `LdaUndefined`, `LdaNull`, `LdaTheHole`, `LdaTrue`, `LdaFalse` | `acc = constant` | none |
//! | `Ldar`, `Star`, `Mov`, `LdaCurrentFunction`, `LdaNewTarget` | frame slot moves | none |
//! | `Jump`, `JumpIfTrue` .. `JumpIfUndefinedOrNull` | bit compares of the accumulator | none |
//! | `JumpLoop` | 1 budget unit, then the jump; at 0 the poll block (`poll_loop`) | none |
//! | `JumpIfToBooleanTrue`, `JumpIfToBooleanFalse` | true, false / undefined / null, an object; the rest in a block or a shared routine (`templates/value.rs`) | none |
//! | `SwitchOnSmi`, `SwitchOnGeneratorState` | direct-branch decision tree (`templates/switch.rs`, up to 256 entries) | `step1` |
//! | `SuspendGenerator`, `ResumeGenerator`, `CallRuntime` with `GeneratorGetResumeMode` | the saved registers, 1 field (`templates/generator.rs`) | `step1` |
//! | `Add`, `AddSmi`, `Inc`, `Sub`, `SubSmi`, `Dec` | int32 add or subtract with the overflow test | `family_number` |
//! | `Add`, `Sub`, `Mul`, `Div` and the compares on other numbers, `Mul` on 2 int32, `x == null` | `templates/number.rs` | `family_number` |
//! | `BitwiseOr`, `BitwiseXor`, `BitwiseAnd`, their Smi forms, `BitwiseNot` | 1 logic operation on 2 int32; the ToInt32 of a double first (`templates/shared.rs`) | `family_number` |
//! | `ShiftLeftSmi`, `ShiftRightSmi`, `ShiftRightLogicalSmi` | int32 shift by the count modulo 32 (`<<` and `>>`: the ToInt32 of a double first); a `>>> 0` of a negative value misses (the result is no int32) | `family_number` |
//! | `ShiftLeft`, `ShiftRight`, `ShiftRightLogical` | the same for 2 int32; a `>>>` whose result is no int32 misses | `family_number` |
//! | `MulSmi`, `Negate` | the product with the constant, with -1 (`templates/number.rs`) | `family_number` |
//! | `Div`, `DivSmi` on 2 int32, `Mod`, `ModSmi` on an int32 that is not negative | an int32 result (`templates/number.rs`) | `family_number` |
//! | `TestInstanceOf` | the cached hit (`templates/shared.rs`) | `step1` |
//! | `TestLessThan`, `TestGreaterThan`, `TestLessThanOrEqual`, `TestGreaterThanOrEqual`, `TestEqual`, `TestEqualStrict` | int32 compare | `family_number` |
//! | `LdaConstant`, the context loads, `LogicalNot`, `TestNull`, .. , `ToNumeric` | `templates/value.rs` | by opcode |
//! | `GetNamedProperty`, `GetNamedPropertyStar` | a data field of the object or of a prototype, a missing property (`templates/ic.rs`) | `family_access` |
//! | `SetNamedProperty`, `DefineNamedOwnProperty` | an existing data field of the object, or a new one (`templates/store.rs`) | `family_access` |
//! | `LdaGlobal`, `LdaGlobalInsideTypeof` | a field of the global object or a lexical binding (`templates/ic.rs`) | `family_access` |
//! | `GetKeyedProperty`, `SetKeyedProperty` | a present element of an Array (`templates/elements.rs`) | `step1` |
//!
//! A compare whose next instruction is `JumpIfTrue` or `JumpIfFalse` jumps for it on the int32
//! path (T1 S6, rules CB-1 to CB-3; `Emitter::fused_jump`):
//!
//! ```text
//!  A  the compare    tag tests (miss: the entry, then B), cmp32
//!                    acc = true;  j<cc> -> where B goes on true
//!                    acc = false; jmp   -> where B goes on false
//!  B  the JumpIf     its plain template, with its label and its site: for the miss of A and for
//!                    a jump to B
//! ```
//!
//! An int32 path tests the tag of each operand and writes nothing before its last miss branch,
//! so the entry of a miss sees the state that the instruction started with (T1 S6, rule I-2).
//!
//! `Emitter::wide` (`templates/number.rs`) comes before the table: it has `AddSmi`, `SubSmi`, `Inc`,
//! `Dec`, `>>>`, `ToNumeric` and `ToNumber` with a cold block for a double and for a result that is no
//! int32, and `JumpLoop`. The arms of the table are for a slot whose IC word is out of reach.
//!
//! B can be in a cold block, after the text of A goes on with the instruction after B
//! (`templates/block.rs`).
//!
//! None of these inline paths records feedback: T0 records nothing on them either (the S4
//! design section 9, first row). A miss calls the entry that runs the T0 body, which records.

use ep9_bytecode::{Instruction, Opcode, decode_at};
use ep9_masm::Label;

use super::number::{Lhs, NumberOp};
use super::shared::Near;
use super::{Cold, Emitter};
use crate::classes::Miss;
use crate::ops::{Base, Bit, Cc, FOp, R, ShiftOp};
use crate::request::Refusal;

impl Emitter<'_, '_> {
    pub(super) fn inline(&mut self, insn: &Instruction<'_>, miss: Miss) -> Result<(), Refusal> {
        use Opcode as O;
        let l = self.req.layout;
        let v = l.values;
        let off = insn.offset;
        let tag = v.int32_tag;
        let int32 = |n: i64| tag | u64::from(n as i32 as u32);
        if self.wide(insn, miss)? {
            return Ok(());
        }
        match insn.opcode {
            O::LdaZero | O::LdaSmi if self.constant_operand(insn)? => {}
            O::LdaZero => self.ops.mov_imm(R::Acc, int32(0))?,
            O::LdaSmi => self.ops.mov_imm(R::Acc, int32(insn.operand(0)))?,
            O::LdaUndefined => self.ops.mov_imm(R::Acc, v.undefined)?,
            O::LdaNull => self.ops.mov_imm(R::Acc, v.null)?,
            O::LdaTheHole => self.ops.mov_imm(R::Acc, v.hole)?,
            O::LdaTrue => self.ops.mov_imm(R::Acc, v.true_)?,
            O::LdaFalse => self.ops.mov_imm(R::Acc, v.false_)?,
            O::Ldar => {
                let s = self.slot(insn.operand(0));
                self.ops.ld_slot(R::Acc, s)?;
            }
            O::Star => {
                let s = self.slot(insn.operand(0));
                self.ops.st_slot(R::Acc, s)?;
            }
            O::Mov => {
                let (src, dst) = (self.slot(insn.operand(0)), self.slot(insn.operand(1)));
                self.ops.ld_slot(R::T0, src)?;
                self.ops.st_slot(R::T0, dst)?;
            }
            O::LdaCurrentFunction => self.ops.ld(R::Acc, Base::Fp, i64::from(l.fp_callee))?,
            O::LdaNewTarget => self.ops.ld(R::Acc, Base::Fp, i64::from(l.fp_new_target))?,
            O::Jump => {
                let to = self.jump_label(insn)?;
                self.ops.jmp(to)?;
            }
            O::JumpIfTrue => self.jump_if(insn, &[v.true_], Cc::Eq)?,
            O::JumpIfFalse => self.jump_if(insn, &[v.false_], Cc::Eq)?,
            O::JumpIfNull => self.jump_if(insn, &[v.null], Cc::Eq)?,
            O::JumpIfNotNull => self.jump_if(insn, &[v.null], Cc::Ne)?,
            O::JumpIfUndefined => self.jump_if(insn, &[v.undefined], Cc::Eq)?,
            O::JumpIfNotUndefined => self.jump_if(insn, &[v.undefined], Cc::Ne)?,
            O::JumpIfUndefinedOrNull => self.jump_if(insn, &[v.undefined, v.null], Cc::Eq)?,
            O::JumpIfJSReceiver => {
                let to = self.jump_label(insn)?;
                let next = self.label(insn.next_offset())?;
                self.ops.is_cell(R::Acc, v.not_cell_mask, next)?;
                self.ops.kind_outside(
                    R::Acc,
                    l.heap.kind_off,
                    l.heap.kind_object,
                    l.heap.kind_object_last,
                    next,
                )?;
                self.ops.jmp(to)?;
            }
            O::JumpLoop => {
                let target = insn.jump_target().ok_or(Refusal::Bytecode(off))?;
                let slot = Self::slot_operand(insn)?;
                let head = self.label(target)?;
                let poll = self.new_label();
                self.ops.budget_dec(l.cx_budget, poll)?;
                self.ops.jmp(head)?;
                self.cold.push(Cold::Poll {
                    label: poll,
                    off,
                    slot,
                    target,
                });
            }
            O::JumpIfToBooleanTrue | O::JumpIfToBooleanFalse => {
                let target = self.jump_label(insn)?;
                let next = self.label(insn.next_offset())?;
                let (yes, no) = if insn.opcode == O::JumpIfToBooleanTrue {
                    (target, next)
                } else {
                    (next, target)
                };
                self.truthy(insn, yes, no)?;
            }
            O::LdaConstant => self.constant(insn)?,
            O::PushContext => {
                let save = self.slot(insn.operand(0));
                self.ops.ld(R::T0, Base::Fp, i64::from(l.heap.fp_context))?;
                self.ops.st_slot(R::T0, save)?;
                self.ops
                    .st(R::Acc, Base::Fp, i64::from(l.heap.fp_context))?;
            }
            O::PopContext => {
                let ctx = self.slot(insn.operand(0));
                self.ops.ld_slot(R::T0, ctx)?;
                self.ops.st(R::T0, Base::Fp, i64::from(l.heap.fp_context))?;
            }
            O::LdaCurrentContext => {
                self.ops
                    .ld(R::Acc, Base::Fp, i64::from(l.heap.fp_context))?;
            }
            O::LdaCurrentContextSlot
            | O::LdaImmutableCurrentContextSlot
            | O::LdaCurrentContextSlotStar
            | O::LdaContextSlot
            | O::LdaImmutableContextSlot
            | O::LdaContextSlotStar => self.context_load(insn)?,
            O::StaCurrentContextSlot | O::StaContextSlot => self.context_store(insn, miss)?,
            O::LdaModuleVariable => self.module_load(insn, miss)?,
            O::LogicalNot | O::TestNull | O::ToBooleanLogicalNot | O::ThrowReferenceErrorIfHole => {
                self.acc_test(insn)?
            }
            O::ThrowSuperNotCalledIfHole
            | O::ThrowSuperAlreadyCalledIfNotHole
            | O::GetSuperConstructor => self.super_step(insn, miss)?,
            O::TestReferenceEqual => {
                let s = self.slot(insn.operand(0));
                self.ops.ld_slot(R::T0, s)?;
                self.ops.cmp(R::T0, R::Acc)?;
                self.bool_result(insn, Cc::Eq)?;
            }
            O::TestTypeOf => self.test_type_of(insn)?,
            O::TestUndefined | O::ToBoolean => self.acc_test(insn)?,
            O::ToNumeric | O::ToNumber => {
                self.int32_acc(miss, insn)?;
            }
            O::Add => self.number_arith(insn, miss, FOp::Add)?,
            O::Sub => self.number_arith(insn, miss, FOp::Sub)?,
            O::Mul => self.number_arith(insn, miss, FOp::Mul)?,
            O::Div | O::DivSmi => self.quotient(insn, miss)?,
            O::Mod | O::ModSmi => self.remainder(insn, miss)?,
            O::Negate => self.product(insn, miss, -1)?,
            O::MulSmi => self.product(insn, miss, insn.operand(0) as i32)?,
            O::AddSmi | O::Inc | O::SubSmi | O::Dec => {
                let miss = self.int32_acc(miss, insn)?;
                let imm = match insn.opcode {
                    O::Inc => Some(1),
                    O::Dec => Some(-1),
                    O::SubSmi => (insn.operand(0) as i32).checked_neg(),
                    _ => Some(insn.operand(0) as i32),
                };
                // `SubSmi` of `i32::MIN` is class F (`Emitter::class_here`).
                let imm = imm.ok_or(Refusal::Bytecode(off))?;
                self.ops.add32_imm_ovf(R::Acc, R::Acc, imm, tag, miss)?;
            }
            O::BitwiseOr | O::BitwiseXor | O::BitwiseAnd => {
                self.int32_operands(miss, insn, true)?;
                let op = match insn.opcode {
                    O::BitwiseOr => Bit::Or,
                    O::BitwiseXor => Bit::Xor,
                    _ => Bit::And,
                };
                self.ops.bit32(op, R::Acc, R::T0, R::Acc, tag)?;
            }
            O::BitwiseAndSmi if self.mask_test(insn, miss)? => {}
            O::BitwiseOrSmi | O::BitwiseXorSmi | O::BitwiseAndSmi | O::BitwiseNot => {
                self.int32_operands(miss, insn, false)?;
                let (op, imm) = match insn.opcode {
                    O::BitwiseOrSmi => (Bit::Or, insn.operand(0) as i32),
                    O::BitwiseXorSmi => (Bit::Xor, insn.operand(0) as i32),
                    O::BitwiseAndSmi => (Bit::And, insn.operand(0) as i32),
                    _ => (Bit::Xor, -1),
                };
                self.ops.bit32_imm(op, R::Acc, R::Acc, imm, tag)?;
            }
            O::ShiftLeftSmi | O::ShiftRightSmi | O::ShiftRightLogicalSmi => {
                let miss = if insn.opcode == O::ShiftRightLogicalSmi {
                    self.int32_acc(miss, insn)?
                } else {
                    self.int32_operands(miss, insn, false)?
                };
                let n = insn.operand(0) as u32 & 31;
                match insn.opcode {
                    O::ShiftLeftSmi => self.ops.shl32_imm(R::Acc, R::Acc, n, tag)?,
                    O::ShiftRightSmi => self.ops.sar32_imm(R::Acc, R::Acc, n, tag)?,
                    _ => self.ops.shr32_imm(R::Acc, R::Acc, n, tag, miss)?,
                }
            }
            O::ShiftLeft | O::ShiftRight | O::ShiftRightLogical => {
                let miss = if insn.opcode == O::ShiftRightLogical {
                    self.int32_pair(miss, insn)?
                } else {
                    self.int32_operands(miss, insn, true)?
                };
                let op = match insn.opcode {
                    O::ShiftLeft => ShiftOp::Left,
                    O::ShiftRight => ShiftOp::Right,
                    _ => ShiftOp::RightLogical,
                };
                self.ops.shift32(op, R::Acc, R::T0, R::Acc, tag, miss)?;
            }
            O::TestLessThan
            | O::TestGreaterThan
            | O::TestLessThanOrEqual
            | O::TestGreaterThanOrEqual
            | O::TestEqual
            | O::TestEqualStrict => {
                let cc = match insn.opcode {
                    O::TestLessThan => Cc::Lt,
                    O::TestGreaterThan => Cc::Gt,
                    O::TestLessThanOrEqual => Cc::Le,
                    O::TestGreaterThanOrEqual => Cc::Ge,
                    _ => Cc::Eq,
                };
                if cc == Cc::Eq && self.null_test(insn, miss)? {
                    return Ok(());
                }
                let lhs = Lhs::Slot(self.slot(insn.operand(0)));
                self.number_pair(insn, miss, lhs, NumberOp::Compare { cc })?;
                match self.constant_here(insn) {
                    Some(k) => self.ops.cmp32_imm(R::T0, k as u32)?,
                    None => self.ops.cmp32(R::T0, R::Acc)?,
                }
                self.bool_result(insn, cc)?;
            }
            O::GetNamedProperty | O::GetNamedPropertyStar => self.named_load(insn, miss)?,
            O::SetNamedProperty | O::DefineNamedOwnProperty => self.named_store(insn, miss)?,
            O::LdaGlobal | O::LdaGlobalInsideTypeof => self.global_load(insn, miss)?,
            O::StaGlobal => self.global_store(insn, miss)?,
            O::ToObject => self.object_check(insn, miss)?,
            O::GetKeyedProperty => self.keyed_load(insn, miss)?,
            O::SetKeyedProperty => self.keyed_store(insn, miss)?,
            O::DefineKeyedOwnProperty => self.private_define(insn, miss)?,
            O::TestInstanceOf => self.instance_of(insn, miss)?,
            O::SwitchOnSmi => self.switch_on_smi(insn)?,
            O::SwitchOnGeneratorState => self.switch_on_generator_state(insn, miss)?,
            O::SuspendGenerator => self.suspend_generator(insn)?,
            O::ResumeGenerator => self.resume_generator(insn)?,
            // Only `GeneratorGetResumeMode` has a template (`Emitter::class_here`).
            O::CallRuntime => self.resume_mode(insn)?,
            // Every other opcode of class I: a class table row with no template here is a
            // translator bug (the `TEMPLATED` test); the step entry runs it (S4b compiles
            // every opcode).
            _ => {
                debug_assert!(
                    !TEMPLATED.contains(&insn.opcode),
                    "a template arm is missing"
                );
                self.step_call(l.rt.step1, insn)?;
            }
        }
        Ok(())
    }

    /// The miss block of `insn`, and the test that the accumulator is an int32.
    fn int32_acc(&mut self, miss: Miss, insn: &Instruction<'_>) -> Result<Label, Refusal> {
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        let tag = self.req.layout.values.int32_tag;
        self.ops.is_int32(R::Acc, tag, miss)?;
        Ok(miss)
    }

    /// The miss block of `insn`, and the test that its register operand (in T0: the left side)
    /// and the accumulator (the right side) are int32.
    fn int32_pair(&mut self, miss: Miss, insn: &Instruction<'_>) -> Result<Label, Refusal> {
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        let tag = self.req.layout.values.int32_tag;
        let s = self.slot(insn.operand(0));
        self.ops.ld_slot(R::T0, s)?;
        self.ops.is_int32_pair(R::T0, R::Acc, tag, miss)?;
        Ok(miss)
    }

    /// T0 = the left operand with `pair`; each operand (the accumulator is the other one) is an
    /// int32, or a double whose ToInt32 the shared routine puts in its place. For a bit operator
    /// that has no miss after these tests: a miss after them would see the converted operand.
    pub(super) fn int32_operands(
        &mut self,
        miss: Miss,
        insn: &Instruction<'_>,
        pair: bool,
    ) -> Result<Label, Refusal> {
        let entry = self.miss_entry(miss, insn)?;
        let (miss, go) = (self.new_label(), self.new_label());
        if !pair && self.facts.int32 && Self::has_text(insn) {
            // No test, and so no block. (No template jumps to this label.)
            return Ok(miss);
        }
        let hints = self.hint_word(insn)?.map(|w| (R::T1, w));
        let other = if hints.is_some() {
            let to = Near::Int32 { pair };
            self.near_stub(insn.offset, None, hints, to, go, None)
        } else {
            miss
        };
        self.miss_at(miss, entry, insn)?;
        let tag = self.req.layout.values.int32_tag;
        if pair {
            let s = self.slot(insn.operand(0));
            self.ops.ld_slot(R::T0, s)?;
            self.ops.is_int32_pair(R::T0, R::Acc, tag, other)?;
        } else {
            self.ops.is_int32(R::Acc, tag, other)?;
        }
        self.ops.bind(go)?;
        Ok(miss)
    }

    /// False for a bit operator with a constant that changes no int32: without the test of its operand it
    /// has no text, and each instruction needs a site of its own.
    fn has_text(insn: &Instruction<'_>) -> bool {
        use Opcode as O;
        match insn.opcode {
            O::BitwiseOrSmi | O::BitwiseXorSmi => insn.operand(0) != 0,
            O::BitwiseAndSmi => insn.operand(0) != -1,
            O::ShiftLeftSmi | O::ShiftRightSmi => insn.operand(0) & 31 != 0,
            _ => true,
        }
    }

    /// Where the jump after the compare `insn` goes on true and on false, for one of the 2 jumps `on`;
    /// `None` when the compare does not jump for it: another instruction comes next, the request
    /// counts each instruction (the count of the jump must stay exact), or the test leave is at
    /// the jump.
    pub(super) fn fused_jump(
        &mut self,
        insn: &Instruction<'_>,
        on: [Opcode; 2],
    ) -> Result<Option<(Label, Label)>, Refusal> {
        let at = insn.next_offset();
        if self.req.count || self.req.tests.leave_at == Some(at) {
            return Ok(None);
        }
        let jump = decode_at(self.req.bytecode, at).map_err(|_| Refusal::Bytecode(at))?;
        if !on.contains(&jump.opcode) {
            return Ok(None);
        }
        let target = self.jump_label(&jump)?;
        let next = self.label(jump.next_offset())?;
        Ok(Some(if jump.opcode == on[0] {
            (target, next)
        } else {
            (next, target)
        }))
    }

    fn jump_label(&mut self, insn: &Instruction<'_>) -> Result<Label, Refusal> {
        let target = insn.jump_target().ok_or(Refusal::Bytecode(insn.offset))?;
        self.label(target)
    }

    /// Jumps to the target if the accumulator compares `cc` with one of `values` (`Eq`:
    /// equal to any of them; `Ne`: not equal to the one value).
    fn jump_if(&mut self, insn: &Instruction<'_>, values: &[u64], cc: Cc) -> Result<(), Refusal> {
        debug_assert!(cc == Cc::Eq || values.len() == 1, "Ne takes one value");
        let to = self.jump_label(insn)?;
        for &v in values {
            self.ops.cmp_imm(R::Acc, v)?;
            self.ops.jcc(cc, to)?;
        }
        Ok(())
    }

    pub(super) fn miss_entry(&self, miss: Miss, insn: &Instruction<'_>) -> Result<u32, Refusal> {
        let rt = self.req.layout.rt;
        Ok(match miss {
            Miss::Family(f) => self.family_entry(f),
            Miss::Step => rt.step1,
            Miss::None => return Err(Refusal::Bytecode(insn.offset)),
        })
    }
}

/// The opcodes with an inline template above: the class I rows of `classes::class_of` (the
/// unit test below holds the 2 lists equal, so the step arm of `inline` stays unused).
pub(crate) const TEMPLATED: &[Opcode] = &[
    Opcode::LdaZero,
    Opcode::LdaSmi,
    Opcode::LdaUndefined,
    Opcode::LdaNull,
    Opcode::LdaTheHole,
    Opcode::LdaTrue,
    Opcode::LdaFalse,
    Opcode::Ldar,
    Opcode::Star,
    Opcode::Mov,
    Opcode::LdaCurrentFunction,
    Opcode::LdaNewTarget,
    Opcode::Jump,
    Opcode::JumpIfTrue,
    Opcode::JumpIfFalse,
    Opcode::JumpIfNull,
    Opcode::JumpIfNotNull,
    Opcode::JumpIfUndefined,
    Opcode::JumpIfNotUndefined,
    Opcode::JumpIfUndefinedOrNull,
    Opcode::JumpLoop,
    Opcode::JumpIfToBooleanTrue,
    Opcode::JumpIfToBooleanFalse,
    Opcode::Add,
    Opcode::AddSmi,
    Opcode::Inc,
    Opcode::Sub,
    Opcode::SubSmi,
    Opcode::Dec,
    Opcode::BitwiseOr,
    Opcode::BitwiseXor,
    Opcode::BitwiseAnd,
    Opcode::BitwiseOrSmi,
    Opcode::BitwiseXorSmi,
    Opcode::BitwiseAndSmi,
    Opcode::BitwiseNot,
    Opcode::ShiftLeftSmi,
    Opcode::ShiftRightSmi,
    Opcode::ShiftRightLogicalSmi,
    Opcode::TestLessThan,
    Opcode::TestGreaterThan,
    Opcode::TestLessThanOrEqual,
    Opcode::TestGreaterThanOrEqual,
    Opcode::TestEqual,
    Opcode::TestEqualStrict,
    Opcode::GetNamedProperty,
    Opcode::GetNamedPropertyStar,
    Opcode::LdaConstant,
    Opcode::LdaCurrentContextSlot,
    Opcode::LdaImmutableCurrentContextSlot,
    Opcode::LdaCurrentContextSlotStar,
    Opcode::LdaContextSlot,
    Opcode::LdaImmutableContextSlot,
    Opcode::LdaContextSlotStar,
    Opcode::LogicalNot,
    Opcode::TestNull,
    Opcode::ToBooleanLogicalNot,
    Opcode::ThrowReferenceErrorIfHole,
    Opcode::ThrowSuperNotCalledIfHole,
    Opcode::ThrowSuperAlreadyCalledIfNotHole,
    Opcode::GetSuperConstructor,
    Opcode::ToNumeric,
    Opcode::ToNumber,
    Opcode::TestUndefined,
    Opcode::ToBoolean,
    Opcode::GetKeyedProperty,
    Opcode::SetKeyedProperty,
    Opcode::DefineKeyedOwnProperty,
    Opcode::Mul,
    Opcode::Div,
    Opcode::LdaGlobal,
    Opcode::LdaGlobalInsideTypeof,
    Opcode::SetNamedProperty,
    Opcode::DefineNamedOwnProperty,
    Opcode::SwitchOnSmi,
    Opcode::SwitchOnGeneratorState,
    Opcode::SuspendGenerator,
    Opcode::ResumeGenerator,
    Opcode::PushContext,
    Opcode::PopContext,
    Opcode::LdaCurrentContext,
    Opcode::StaCurrentContextSlot,
    Opcode::StaContextSlot,
    Opcode::LdaModuleVariable,
    Opcode::TestReferenceEqual,
    Opcode::TestTypeOf,
    Opcode::JumpIfJSReceiver,
    Opcode::ShiftLeft,
    Opcode::ShiftRight,
    Opcode::ShiftRightLogical,
    Opcode::Negate,
    Opcode::MulSmi,
    Opcode::TestInstanceOf,
    Opcode::StaGlobal,
    Opcode::ToObject,
];

#[cfg(test)]
mod tests {
    use super::TEMPLATED;
    use crate::classes::{Class, class_of};
    use ep9_bytecode::{OPCODE_COUNT, Opcode};

    #[test]
    fn every_class_i_opcode_has_a_template() {
        let class_i: Vec<Opcode> = (0..=u8::MAX)
            .filter_map(Opcode::from_u8)
            .filter(|&op| matches!(class_of(op), Class::Inline(_)))
            .collect();
        assert!(class_i.len() < OPCODE_COUNT);
        for op in &class_i {
            assert!(TEMPLATED.contains(op), "{op:?} is class I with no template");
        }
        for op in TEMPLATED {
            assert!(
                class_i.contains(op),
                "{op:?} has a template but is not class I"
            );
        }
        assert_eq!(class_i.len(), TEMPLATED.len());
    }
}

//! The templates of T1 (the T1 S4 design, sections 4 and 5), written 1 time over the op set.
//!
//! ```text
//!  text    enter seam   pad, the native record, the stack check, the data register, acc = undefined
//!          body         per instruction: its label, its site, [leave_at], [count], its template
//!          return seam  the shared epilogue (leave_record)
//!          cold blocks  per site: an inline miss, a step result 0, a poll, a throw, the overflow
//! ```
//!
//! | Block | Code |
//! |---|---|
//! | step result 0 (`Zero`) | for a jump with 1 target: if `out_fp == fp` and `out_pc == code + target`, take the accumulator and jump; else the shared tail of the function (`templates/tail.rs`): the leave seam with the accumulator of `Cx.out_acc` |
//! | inline miss (`Miss`) | the family entry or `step1` with the accumulator; not 0: resume at the next instruction; 0: as `Zero` |
//! | poll (`Poll`) | `poll_loop(slot)`; not 0: jump to the loop head; 0: the throw seam |
//! | throw seam (`Throw`) | `acc = unwind_frame(off)` (the walk stops at this frame), then the leave seam |
//! | the leave seam | `acc = run_t0(off, acc)`, then the return seam |
//! | overflow | `stack_overflow(0)`, then the return seam (result 0) |
//!
//! No Value lives in a caller-saved register across a table call (H38 R2): every register
//! of the function is in its frame slot at each boundary (D1), the accumulator is the value
//! operand or the result of each call, and the 3 fixed registers are callee-saved.
//!
//! Form T (`Control::Threaded`, the CALL car) changes the seams only; the body and the step
//! result rule stay:
//!
//! | Block | Form N | Form T |
//! |---|---|---|
//! | enter seam | `bti c`, `enter_record` with `(cx, fp)` | `bti jc` / `endbr64`, `enter_record_t` with `(cx, pc, fp, acc)` |
//! | the shared exit (`epilogue`) | `leave_record`: return the accumulator | `leave_t`: jump to `cx.table[*pc]` with (cx, pc = T0, fp = T1, acc) |
//! | return seam | jump to the exit | T0 = the frame's return pc, T1 = its caller fp, jump to the exit |
//! | the leave seam | `acc = run_t0(off, acc)`, then the exit | T0 = `Cx.out_pc`, T1 = `Cx.out_fp`, jump to the exit |
//! | throw seam | `unwind_frame(off)`, then the leave | `unwind(off)` (the full walk: the caller is a VM frame), then the leave |
//! | overflow | `stack_overflow(0)`, then the exit (result 0) | `stack_overflow(0)`, then the throw seam |
//! | call, construct | `call_any` / `construct` (nested) | `call_push(off, P)`: not 0 is the accumulator; 0 is a cold `Resume` block |
//! | `Resume` (form T) | - | the leave with `Cx.out_acc`; R: `marker`; P: the pad, `enter_record_t`, the data register, acc = arg 3; jump to the next instruction |
//! | step result 0 (the tail) | the leave with `Cx.out_acc` | the same; but `Cx.out_acc` 0 (a throw with no handler in this frame: the step entry stopped its walk at this frame) goes to the throw seam first |

mod elements;
mod ic;
mod inline;
mod number;
mod poly;
mod seam;
mod step;
mod store;
mod tail;
mod value;

use ep9_bytecode::{Instruction, Opcode, OperandKind};
use ep9_masm::Label;
use ep9_unit::sites::SiteTableBuilder;

use crate::classes::{Class, Family, class_of};
use crate::ops::{Arg, Base, Cc, OpError, OpResult, Ops, R, UnwindRow};
use crate::request::{CompileRequest, Control, DataReg, Refusal};
use crate::translate::{CallSite, Share, TextClass};
use number::NumberOp;

/// A cold block, emitted after the return seam.
#[derive(Clone, Copy, Debug)]
enum Cold {
    /// A step result 0 of the instruction at `off`; `jump` is its 1 static target.
    Zero {
        label: Label,
        off: u32,
        jump: Option<u32>,
    },
    /// An inline miss: `entry` with the accumulator, then resume at `next`.
    Miss {
        label: Label,
        off: u32,
        entry: u32,
        next: u32,
        jump: Option<u32>,
    },
    /// A named load whose handler is no in-object field (it is in T1, the object in T0): a
    /// prototype load sets T0 = the holder and T1 = its field, then goes on at `field`; an
    /// out-of-line field is loaded here, then goes on at `done`. Everything else goes to `miss`.
    Field {
        label: Label,
        off: u32,
        field: Label,
        done: Label,
        miss: Label,
    },
    /// A named access at a site with 2 to 4 cases: T1 = the handler of the case of the ShapeId in
    /// T2, then `handler`. `value` is the IC word of the case cell.
    Poly {
        label: Label,
        off: u32,
        value: u32,
        handler: Label,
        miss: Label,
    },
    /// A named store whose field is out of line: T0 = the field store of T0, then `host`.
    StoreSlots {
        label: Label,
        off: u32,
        host: Label,
        miss: Label,
    },
    /// A named store of a value that is no int32: T2 = the field kinds that hold it, the
    /// barrier test for a cell, then `kind`.
    StoreValue {
        label: Label,
        off: u32,
        kind: Label,
        miss: Label,
    },
    /// 2 operands (T0 and the accumulator) that are not 2 int32: the double path of the number
    /// operator `op`, or `miss`. `cell` is the IC word of its hints.
    Number {
        label: Label,
        off: u32,
        cell: u32,
        op: NumberOp,
        miss: Label,
    },
    /// A keyed load or store of an Array (its elements cell in T0, the key below the bounds in
    /// `store`, or in the accumulator for a load) whose elements cell holds no Values: the
    /// raw f64 elements, or `miss`.
    Doubles {
        label: Label,
        off: u32,
        store: Option<R>,
        next: Label,
        miss: Label,
    },
    /// The poll of a `JumpLoop` that used up the budget.
    Poll {
        label: Label,
        off: u32,
        slot: u32,
        target: u32,
    },
    /// The throw seam after a call or a poll gave 0.
    Throw { label: Label, off: u32 },
    /// The native stack check of the enter seam failed.
    Overflow { label: Label },
    /// Form T: `call_push` gave 0 at the call at `off`: the leave, then the resume marker R
    /// and the pad P (`pad`) where the call goes on at `next`.
    Resume {
        label: Label,
        off: u32,
        pad: Label,
        next: u32,
    },
}

/// The emitter of one function.
pub(crate) struct Emitter<'r, 'a> {
    pub(crate) ops: Box<dyn Ops>,
    req: &'r CompileRequest<'a>,
    /// The label of each instruction start, by bytecode offset.
    labels: Vec<Option<Label>>,
    epilogue: Label,
    cold: Vec<Cold>,
    /// The text class of the instruction of each cold block.
    cold_text: Vec<TextClass>,
    sites: SiteTableBuilder,
    pub(crate) calls: Vec<CallSite>,
    pub(crate) unwind: Vec<UnwindRow>,
    pub(crate) share: Share,
    /// The shared tail of a step result 0, when a site uses it, and the jumps to it
    /// (`Translation::tail_jumps`).
    tail: Option<Label>,
    pub(crate) tail_jumps: Vec<(u32, u32)>,
    /// The sites that [`Emitter::take_site`] gave an inline path, of each kind (the limit
    /// `IcFacts::sites_max`).
    ic_sites: u32,
}

/// The emit error of an op, as a refusal.
impl From<OpError> for Refusal {
    fn from(_: OpError) -> Refusal {
        Refusal::Emit
    }
}

impl<'r, 'a> Emitter<'r, 'a> {
    pub(crate) fn new(req: &'r CompileRequest<'a>) -> Emitter<'r, 'a> {
        let mut ops = crate::ops::new(req.arch);
        let epilogue = ops.asm().new_label();
        Emitter {
            ops,
            req,
            labels: vec![None; req.bytecode.len() + 1],
            epilogue,
            cold: Vec::new(),
            cold_text: Vec::new(),
            sites: SiteTableBuilder::new(),
            calls: Vec::new(),
            unwind: Vec::new(),
            share: Share::default(),
            tail: None,
            tail_jumps: Vec::new(),
            ic_sites: 0,
        }
    }

    /// The label of the instruction at `off` (made at the first use).
    fn label(&mut self, off: u32) -> Result<Label, Refusal> {
        let slot = self
            .labels
            .get_mut(off as usize)
            .ok_or(Refusal::Bytecode(off))?;
        Ok(match *slot {
            Some(l) => l,
            None => {
                let l = self.ops.asm().new_label();
                *slot = Some(l);
                l
            }
        })
    }

    fn new_label(&mut self) -> Label {
        self.ops.asm().new_label()
    }

    /// A site of the table here for bytecode offset `off`.
    fn site(&mut self, off: u32) -> Result<(), Refusal> {
        let pc = self.ops.asm().offset();
        self.sites.push(pc, off).map_err(|_| Refusal::Emit)
    }

    /// A table call, recorded for the site walk (R9).
    fn call(&mut self, entry: u32, off: u32, arg: Arg) -> OpResult {
        let ret = self.ops.call_rt(entry, off, arg)?;
        self.calls.push(CallSite { ret, off, entry });
        Ok(())
    }

    /// The frame slot of register operand `o` (FRAME 2: a negative operand is below the
    /// header).
    fn slot(&self, o: i64) -> i64 {
        if o < 0 {
            o - i64::from(self.req.layout.header_words)
        } else {
            o
        }
    }

    /// `dst = FunctionInfo.code` of the frame (the native word of header slot -4).
    fn code_of(&mut self, dst: R) -> OpResult {
        let l = self.req.layout;
        self.ops.ld(dst, Base::Fp, i64::from(l.fp_function_info))?;
        self.ops.untag_native(dst, l.native_word_offset)?;
        self.ops.ld(dst, Base::R(dst), i64::from(l.fi_code))
    }

    /// True for form T text (`Control::Threaded`).
    fn threaded(&self) -> bool {
        self.req.control == Control::Threaded
    }

    /// The leave seam with the accumulator. Form N: `acc = run_t0(off, acc)`, then return.
    /// Form T: the jump to the state in `Cx.out_pc` and `Cx.out_fp` (the shared exit).
    fn leave(&mut self, off: u32) -> OpResult {
        let l = self.req.layout;
        if self.threaded() {
            self.ops.ld(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
            self.ops.ld(R::T1, Base::Cx, i64::from(l.cx_out_fp))?;
        } else {
            self.call(l.rt.run_t0, off, Arg::R(R::Acc))?;
        }
        self.ops.jmp(self.epilogue)
    }

    /// The throw seam, then the leave seam with its result. Form N: `acc = unwind_frame(off)`
    /// (the walk stops at this frame: its caller is Rust). Form T: `acc = unwind(off)`, the
    /// full walk (its caller is a VM frame, whose handlers come next).
    fn throw_seam(&mut self, off: u32) -> OpResult {
        let rt = self.req.layout.rt;
        let entry = if self.threaded() {
            rt.unwind
        } else {
            rt.unwind_frame
        };
        self.call(entry, off, Arg::None)?;
        self.leave(off)
    }

    /// The return seam of form T: T0 = the return pc and T1 = the caller fp of the frame (2
    /// native words), then the shared exit: the jump to `cx.table[*ret]`, as T0's `Return`.
    fn return_t(&mut self) -> OpResult {
        let l = self.req.layout;
        self.ops.ld(R::T0, Base::Fp, i64::from(l.fp_return_pc))?;
        self.ops.untag_native(R::T0, l.native_word_offset)?;
        self.ops.ld(R::T1, Base::Fp, i64::from(l.fp_caller_fp))?;
        self.ops.untag_native(R::T1, l.native_word_offset)?;
        self.ops.jmp(self.epilogue)
    }

    /// A miss block for the inline path of `insn`: the entry, then resume at the next
    /// instruction.
    fn miss(&mut self, entry: u32, insn: &Instruction<'_>) -> Result<Label, Refusal> {
        let label = self.new_label();
        let next = insn.next_offset();
        self.label(next)?;
        self.cold.push(Cold::Miss {
            label,
            off: insn.offset,
            entry,
            next,
            jump: insn.jump_target(),
        });
        Ok(label)
    }

    /// The feedback slot operand of `insn`.
    fn slot_operand(insn: &Instruction<'_>) -> Result<u32, Refusal> {
        let ops = insn.opcode.info().operands;
        let i = ops
            .iter()
            .position(|o| matches!(o.kind, OperandKind::Slot))
            .ok_or(Refusal::Bytecode(insn.offset))?;
        Ok(insn.operand(i) as u32)
    }

    /// The whole function.
    pub(crate) fn emit(&mut self) -> Result<(), Refusal> {
        self.enter_seam()?;
        let mut from = self.text_since(0, TextClass::Other, 0);
        let code = self.req.bytecode;
        for item in ep9_bytecode::Instructions::new(code) {
            let insn = item.map_err(|(at, _)| Refusal::Bytecode(at))?;
            let class = TextClass::of(insn.opcode, self.instruction(&insn)?);
            self.share.sites[class as usize] += 1;
            from = self.text_since(from, class, 0);
        }
        let epilogue = self.epilogue;
        self.ops.bind(epilogue)?;
        let rows = if self.threaded() {
            self.ops.leave_t(R::T0, R::T1, self.req.layout.cx_table)?
        } else {
            self.ops.leave_record()?
        };
        self.unwind.extend(rows);
        from = self.text_since(from, TextClass::Other, 0);
        let cold = std::mem::take(&mut self.cold);
        let text = std::mem::take(&mut self.cold_text);
        for (c, class) in cold.into_iter().zip(text) {
            let column = if matches!(c, Cold::Miss { .. }) { 1 } else { 2 };
            self.cold_block(c)?;
            from = self.text_since(from, class, column);
        }
        self.tail()?;
        self.text_since(from, TextClass::Other, 2);
        Ok(())
    }

    /// Counts the text from `from` to here for `class` ([`Share::text`]), and gives `class` to
    /// each new cold block. Returns the offset here.
    fn text_since(&mut self, from: u32, class: TextClass, column: usize) -> u32 {
        let at = self.ops.asm().offset();
        self.share.text[class as usize][column] += at - from;
        self.cold_text.resize(self.cold.len(), class);
        at
    }

    /// The enter seam: the pad, the record, the native stack check, the data register, and
    /// the accumulator of a new frame (undefined).
    fn enter_seam(&mut self) -> Result<(), Refusal> {
        let l = self.req.layout;
        let rows = if self.threaded() {
            self.ops.pad_jc()?;
            self.ops.enter_record_t(false)?
        } else {
            self.ops.pad()?;
            self.ops.enter_record()?
        };
        self.unwind.extend(rows);
        let overflow = self.new_label();
        self.ops.native_stack_check(l.cx_native_limit, overflow)?;
        self.cold.push(Cold::Overflow { label: overflow });
        self.data_reg()?;
        self.ops.mov_imm(R::Acc, l.values.undefined)?;
        Ok(())
    }

    /// The load of the data register (H38 D3): at the enter seam and at each pad P of form T.
    fn data_reg(&mut self) -> OpResult {
        let l = self.req.layout;
        match self.req.data {
            DataReg::Vector => {
                self.ops
                    .ld(R::T0, Base::Fp, i64::from(l.fp_function_info))?;
                self.ops.untag_native(R::T0, l.native_word_offset)?;
                self.ops.ld_data(Base::R(R::T0), i64::from(l.fi_vector))?;
            }
            DataReg::UnitRw { slot } => {
                self.ops.ld_data(Base::Cx, i64::from(l.cx_unit_data))?;
                self.ops.ld_data(Base::Data, 8 * i64::from(slot))?;
            }
        }
        Ok(())
    }

    /// One instruction: its label, its site, the test leave, the count, its template. Gives its
    /// class at this place.
    fn instruction(&mut self, insn: &Instruction<'_>) -> Result<Class, Refusal> {
        let off = insn.offset;
        let label = self.label(off)?;
        self.ops.bind(label)?;
        self.site(off)?;
        if self.req.tests.leave_at == Some(off) {
            self.leave_here(off)?;
        }
        let class = self.class_here(insn)?;
        if self.req.count {
            let at = self.req.layout.cx_tier_ops + 8 * class.ops_index() as u32;
            self.ops.add_counter(at)?;
        }
        self.share.add(class);
        match class {
            Class::Inline(miss) => self.inline(insn, miss)?,
            Class::Family(f) => {
                let entry = self.family_entry(f);
                self.step_call(entry, insn)?;
            }
            Class::Step => self.step_call(self.req.layout.rt.step1, insn)?,
            Class::Seam(s) => self.seam(insn, s)?,
            // `Instructions` decodes a prefix with its instruction.
            Class::Prefix => return Err(Refusal::Bytecode(off)),
        }
        Ok(class)
    }

    /// The class of `insn` at its place: the table row of its opcode, but a site whose operand
    /// the inline path has no form for, or a named access, a global load or a keyed access past
    /// the limits of the request ([`Emitter::take_site`]), keeps the call form that the opcode
    /// had. Called 1 time per instruction (it counts those sites).
    fn class_here(&mut self, insn: &Instruction<'_>) -> Result<Class, Refusal> {
        Ok(match insn.opcode {
            // The inline path adds the negated value, which is no int32 for this one.
            Opcode::SubSmi if insn.operand(0) == i64::from(i32::MIN) => {
                Class::Family(Family::Number)
            }
            Opcode::GetNamedProperty
            | Opcode::GetNamedPropertyStar
            | Opcode::SetNamedProperty
            | Opcode::DefineNamedOwnProperty
            | Opcode::LdaGlobal
            | Opcode::LdaGlobalInsideTypeof => {
                if self.take_site(Self::ic_words(insn)?.map(|(_, value)| value)) {
                    class_of(insn.opcode)
                } else {
                    Class::Family(Family::Access)
                }
            }
            // `LdaConstant` past the reach of a 32-bit displacement.
            Opcode::LdaConstant if insn.operand(0) >= 1 << 27 => Class::Family(Family::Access),
            Opcode::LdaCurrentContextSlot
            | Opcode::LdaImmutableCurrentContextSlot
            | Opcode::LdaCurrentContextSlotStar
            | Opcode::LdaContextSlot
            | Opcode::LdaImmutableContextSlot
            | Opcode::LdaContextSlotStar
                if !Self::context_inline(insn) =>
            {
                Class::Family(Family::Access)
            }
            Opcode::GetKeyedProperty | Opcode::SetKeyedProperty => {
                // A load reads no IC word.
                let word = match insn.opcode {
                    Opcode::GetKeyedProperty => Some(0),
                    _ => Self::ic_words(insn)?.map(|(key, _)| key),
                };
                if self.take_site(word) {
                    class_of(insn.opcode)
                } else {
                    Class::Step
                }
            }
            op => class_of(op),
        })
    }

    /// Rule R1 (a test control): leave for T0 at the start of the instruction at `off`, with
    /// the state of that boundary.
    fn leave_here(&mut self, off: u32) -> Result<(), Refusal> {
        let l = self.req.layout;
        self.ops.mov_fp(R::T0)?;
        self.ops.st(R::T0, Base::Cx, i64::from(l.cx_out_fp))?;
        self.code_of(R::T0)?;
        self.ops.add_imm(R::T0, off)?;
        self.ops.st(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
        self.leave(off)?;
        Ok(())
    }

    fn family_entry(&self, f: Family) -> u32 {
        match f {
            Family::Number => self.req.layout.rt.family_number,
            Family::Access => self.req.layout.rt.family_access,
        }
    }

    fn cold_block(&mut self, c: Cold) -> Result<(), Refusal> {
        let rt = self.req.layout.rt;
        match c {
            Cold::Zero { label, off, jump } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.zero(off, jump)?;
            }
            Cold::Miss {
                label,
                off,
                entry,
                next,
                jump,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.call(entry, off, Arg::R(R::Acc))?;
                let resume = self.label(next)?;
                self.ops.jnz(R::Acc, resume)?;
                self.zero(off, jump)?;
            }
            Cold::Field {
                label,
                off,
                field,
                done,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.field_block(field, done, miss)?;
            }
            Cold::Poly {
                label,
                off,
                value,
                handler,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.poly_block(value, handler, miss)?;
            }
            Cold::StoreSlots {
                label,
                off,
                host,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.store_slots_block(host, miss)?;
            }
            Cold::StoreValue {
                label,
                off,
                kind,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.store_value_block(kind, miss)?;
            }
            Cold::Number {
                label,
                off,
                cell,
                op,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.number_block(off, cell, op, miss)?;
            }
            Cold::Doubles {
                label,
                off,
                store,
                next,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.doubles_block(store, next, miss)?;
            }
            Cold::Poll {
                label,
                off,
                slot,
                target,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.call(rt.poll_loop, off, Arg::Imm(u64::from(slot)))?;
                let head = self.label(target)?;
                self.ops.cmp_imm(R::Acc, 0)?;
                self.ops.jcc(Cc::Ne, head)?;
                self.throw_seam(off)?;
            }
            Cold::Throw { label, off } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.throw_seam(off)?;
            }
            Cold::Overflow { label } => {
                self.ops.bind(label)?;
                self.site(0)?;
                self.call(rt.stack_overflow, 0, Arg::None)?;
                if self.threaded() {
                    // No Rust caller takes a result 0 here: the throw goes to the handlers.
                    self.throw_seam(0)?;
                } else {
                    let epilogue = self.epilogue;
                    self.ops.jmp(epilogue)?;
                }
            }
            Cold::Resume {
                label,
                off,
                pad,
                next,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                let l = self.req.layout;
                self.ops.ld(R::Acc, Base::Cx, i64::from(l.cx_out_acc))?;
                self.leave(off)?;
                // R, then P = R + the marker length: the callee returns to R, and the handler
                // of 0xFB jumps to P with (cx, P, fp, acc).
                self.ops.marker()?;
                self.ops.bind(pad)?;
                self.ops.pad_jc()?;
                let rows = self.ops.enter_record_t(true)?;
                self.unwind.extend(rows);
                self.data_reg()?;
                let to = self.label(next)?;
                self.ops.jmp(to)?;
            }
        }
        Ok(())
    }

    /// The step result 0 of the instruction at `off`: the jump to its static target when
    /// the state is that target in this frame, else the shared tail (`templates/tail.rs`). The
    /// accumulator comes from `Cx.out_acc` on both paths.
    ///
    /// Form T: a step entry (`step1`, the family entries) keeps the return pc of this frame
    /// (`native::step_return_pc`), so a throw with no handler here walks on to the callers.
    /// Accumulator 0 (the `Exit` stub, exception pending) still comes from an internal error of
    /// the entry, a frame whose slot changed while it ran, or a walk that found no handler. The
    /// caller of a form T frame is a VM frame: so accumulator 0 goes to the throw seam (entry 7,
    /// the full walk from this frame), as a `Throw` does. Value bits are never 0.
    fn zero(&mut self, off: u32, jump: Option<u32>) -> Result<(), Refusal> {
        let l = self.req.layout;
        if let Some(target) = jump {
            let leave = self.new_label();
            let to = self.label(target)?;
            self.ops.ld(R::T0, Base::Cx, i64::from(l.cx_out_fp))?;
            self.ops.mov_fp(R::T1)?;
            self.ops.cmp(R::T0, R::T1)?;
            self.ops.jcc(Cc::Ne, leave)?;
            self.code_of(R::T1)?;
            self.ops.add_imm(R::T1, target)?;
            self.ops.ld(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
            self.ops.cmp(R::T0, R::T1)?;
            self.ops.jcc(Cc::Ne, leave)?;
            self.ops.ld(R::Acc, Base::Cx, i64::from(l.cx_out_acc))?;
            self.ops.jmp(to)?;
            self.ops.bind(leave)?;
        }
        self.jump_to_tail(off)
    }

    /// The site table bytes.
    pub(crate) fn site_table(&self) -> Vec<u8> {
        self.sites.finish()
    }
}

//! The aarch64 form of the op set (AAPCS64; the table ABI is `extern "C"`). No x18 (Darwin
//! reserves it). The native frame record is 48 bytes: x29 and x30 at `[sp]`, x26 and x27 at
//! `[sp, #16]`, x28 at `[sp, #32]`. Form T takes the handler arguments `(cx, pc, fp, acc)` in
//! x0-x3 (the Rust ABI of the T0 handlers) and leaves with `br x16`.

use ep9_masm::enc::a64::{
    self as e, Cond, EncError, PairMode, Reg, SP, Shift, X0, X1, X2, X3, X9, X10, X11, X12, X13,
    X15, X16, X17, X26, X27, X28, X29, X30, XZR,
};
use ep9_masm::{Arch, Assembler, Form, Label, Target};

use super::{
    Arg, Base, Bit, Cc, F, FOp, LastField, Native, NumberBits, OpError, OpResult, Ops, PolyFacts,
    R, Raw, STUB_RESUME, ShiftOp, SmiField, StubCase, UnwindReg, UnwindRow, count32, halves, small,
    top_run,
};

/// The isolate register.
const CX: Reg = X28;
/// The VM frame pointer.
const FP: Reg = X26;
/// The data register.
const DATA: Reg = X27;
/// The accumulator.
const ACC: Reg = X0;
/// Op scratch: never a template value.
const S0: Reg = X17;
/// Op scratch 2.
const S1: Reg = X12;
/// The call target.
const CALL: Reg = X16;
/// The FunctionInfo of the frame at the way back of a site.
const INFO: Reg = X15;
/// The number of the double scratch, v2.
const V2: Reg = X2;
/// The size of the native frame record.
const RECORD: i64 = 48;

impl From<EncError> for OpError {
    fn from(_: EncError) -> OpError {
        OpError::Range
    }
}

const fn reg(r: R) -> Reg {
    match r {
        R::Acc => ACC,
        R::T0 => X9,
        R::T1 => X10,
        R::T2 => X11,
        R::T3 => X13,
    }
}

const fn freg(f: F) -> e::FReg {
    match f {
        F::F0 => e::D0,
        F::F1 => e::D1,
    }
}

const fn cond(cc: Cc) -> Cond {
    match cc {
        Cc::Eq => Cond::Eq,
        Cc::Ne => Cond::Ne,
        Cc::Lt => Cond::Lt,
        Cc::Ge => Cond::Ge,
        Cc::Le => Cond::Le,
        Cc::Gt => Cond::Gt,
        Cc::Lo => Cond::Lo,
        Cc::Hs => Cond::Hs,
    }
}

/// A logical operation with an immediate ([`A64::logic`]).
#[derive(Clone, Copy)]
enum Logic {
    And,
    Orr,
    Eor,
    /// `and` that sets the flags.
    Ands,
}

type ImmForm = fn(Reg, Reg, u64) -> Result<u32, EncError>;
type RegForm = fn(Reg, Reg, Reg, Shift) -> Result<u32, EncError>;

/// The aarch64 op set.
#[derive(Debug)]
pub struct A64 {
    asm: Assembler,
}

impl Default for A64 {
    fn default() -> A64 {
        A64::new()
    }
}

impl A64 {
    /// A new stream.
    pub fn new() -> A64 {
        A64 {
            asm: Assembler::new(Arch::A64),
        }
    }

    fn put(&mut self, w: Result<u32, EncError>) -> OpResult {
        self.asm.put32(w?);
        Ok(())
    }

    /// `rd = imm` with the fewest movz / movn / movk words.
    fn imm(&mut self, rd: Reg, imm: u64) -> OpResult {
        let h = halves(imm);
        let zeros = h.iter().filter(|&&x| x == 0).count();
        let ones = h.iter().filter(|&&x| x == 0xffff).count();
        if ones > zeros {
            // movn for the first halfword that is not 0xffff, movk for the others.
            let first = h.iter().position(|&x| x != 0xffff).unwrap_or(0);
            self.put(e::movn(rd, !h[first], 16 * first as u32))?;
            for (i, &x) in h.iter().enumerate() {
                if i != first && x != 0xffff {
                    self.put(e::movk(rd, x, 16 * i as u32))?;
                }
            }
        } else {
            let first = h.iter().position(|&x| x != 0).unwrap_or(0);
            self.put(e::movz(rd, h[first], 16 * first as u32))?;
            for (i, &x) in h.iter().enumerate() {
                if i != first && x != 0 {
                    self.put(e::movk(rd, x, 16 * i as u32))?;
                }
            }
        }
        Ok(())
    }

    /// `rt = [rn + disp]` or `[rn + disp] = rt`: the scaled form, the unscaled form, or the
    /// address in [`S0`] first ([`S1`] when `rt` is `S0`, so a store keeps its value).
    fn mem(&mut self, load: bool, rt: Reg, rn: Reg, disp: i64) -> OpResult {
        let w = if (0..=8 * 0xfff).contains(&disp) && disp % 8 == 0 {
            if load {
                e::ldr(rt, rn, disp)
            } else {
                e::str(rt, rn, disp)
            }
        } else if (-256..=255).contains(&disp) {
            if load {
                e::ldur(rt, rn, disp)
            } else {
                e::stur(rt, rn, disp)
            }
        } else {
            // `budget_dec` and `add_counter` keep their value in S0; no `rt` or `rn` is S1.
            let at = if rt == S0 { S1 } else { S0 };
            let mag = disp.unsigned_abs();
            self.imm(at, mag)?;
            if disp < 0 {
                self.put(e::sub(at, rn, at, Shift::NONE))?;
            } else {
                self.put(e::add(at, rn, at, Shift::NONE))?;
            }
            if load {
                e::ldr(rt, at, 0)
            } else {
                e::str(rt, at, 0)
            }
        };
        self.put(w)
    }

    fn b_cond(&mut self, c: Cond, l: Label) -> OpResult {
        self.asm
            .a64(e::b_cond(c, 0)?, Form::A64Branch19, Target::Local(l))?;
        Ok(())
    }

    fn base(b: Base) -> Reg {
        match b {
            Base::Cx => CX,
            Base::Fp => FP,
            Base::Data => DATA,
            Base::R(r) => reg(r),
        }
    }

    /// `dst = S0 | tag`: the Value of the int32 in the low half of [`S0`] (the high half is 0).
    fn box_int32(&mut self, dst: R, tag: u64) -> OpResult {
        self.logic(Logic::Orr, reg(dst), S0, tag, S1)
    }

    /// `rd = rn op imm`: 1 instruction when `imm` is a logical immediate, else `tmp = imm` first.
    fn logic(&mut self, op: Logic, rd: Reg, rn: Reg, imm: u64, tmp: Reg) -> OpResult {
        let (short, long): (ImmForm, RegForm) = match op {
            Logic::And => (e::and_imm, e::and),
            Logic::Orr => (e::orr_imm, e::orr),
            Logic::Eor => (e::eor_imm, e::eor),
            Logic::Ands => (e::ands_imm, e::ands),
        };
        match short(rd, rn, imm) {
            Err(EncError::Range) => {
                self.imm(tmp, imm)?;
                self.put(long(rd, rn, tmp, Shift::NONE))
            }
            w => self.put(w),
        }
    }

    /// `S0 = base + 8 * i`, `i` the int32 in `key` (not negative).
    fn elem(&mut self, base: R, key: R) -> OpResult {
        self.put(e::add_uxtw(S0, reg(base), reg(key), 3))
    }
}

impl Ops for A64 {
    fn asm(&mut self) -> &mut Assembler {
        &mut self.asm
    }

    fn into_asm(self: Box<Self>) -> Assembler {
        self.asm
    }

    fn arch(&self) -> Arch {
        Arch::A64
    }

    fn ld_slot(&mut self, dst: R, slot: i64) -> OpResult {
        self.mem(true, reg(dst), FP, 8 * slot)
    }

    fn st_slot(&mut self, src: R, slot: i64) -> OpResult {
        self.mem(false, reg(src), FP, 8 * slot)
    }

    fn ld(&mut self, dst: R, base: Base, disp: i64) -> OpResult {
        self.mem(true, reg(dst), Self::base(base), disp)
    }

    fn st(&mut self, src: R, base: Base, disp: i64) -> OpResult {
        if base == Base::Data {
            return Err(OpError::StoreToData);
        }
        self.mem(false, reg(src), Self::base(base), disp)
    }

    fn ld_data(&mut self, base: Base, disp: i64) -> OpResult {
        self.mem(true, DATA, Self::base(base), disp)
    }

    fn ld_at(&mut self, dst: R, base: R, off: R) -> OpResult {
        self.put(e::add(S0, reg(base), reg(off), Shift::NONE))?;
        self.put(e::ldr(reg(dst), S0, 0))
    }

    fn ld_ic(&mut self, dst: R, cell: u32) -> OpResult {
        self.asm.a64(
            e::ldr(reg(dst), DATA, 0)?,
            Form::A64Ldst64Imm12,
            Target::IcCell(cell),
        )?;
        Ok(())
    }

    fn is_cell(&mut self, r: R, not_cell: u64, miss: Label) -> OpResult {
        self.logic(Logic::Ands, XZR, reg(r), not_cell, S0)?;
        self.jcc(Cc::Ne, miss)
    }

    fn jz32(&mut self, r: R, l: Label) -> OpResult {
        self.asm
            .a64(e::cbz_w(reg(r), 0)?, Form::A64Branch19, Target::Local(l))?;
        Ok(())
    }

    fn smi_field(&mut self, off: R, h: R, f: SmiField, in_object: Label, other: Label) -> OpResult {
        debug_assert!(off != h);
        self.logic(Logic::And, S0, reg(h), u64::from(f.kind_mask), S0)?;
        self.put(e::lsr_w_imm(reg(off), reg(h), f.shift))?;
        self.put(e::cmp_imm(S0, f.in_object, false))?;
        self.jcc(Cc::Eq, in_object)?;
        self.put(e::cmp_imm(S0, f.out_of_line, false))?;
        self.jcc(Cc::Ne, other)
    }

    fn mov(&mut self, dst: R, src: R) -> OpResult {
        self.put(e::mov(reg(dst), reg(src)))
    }

    fn mov_fp(&mut self, dst: R) -> OpResult {
        self.put(e::mov(reg(dst), FP))
    }

    fn mov_imm(&mut self, dst: R, imm: u64) -> OpResult {
        self.imm(reg(dst), imm)
    }

    fn untag_native(&mut self, word: Native, offset: u64) -> OpResult {
        let (dst, src) = match word {
            Native::At(r) => (reg(r), reg(r)),
            Native::ToFp(r) => (FP, reg(r)),
            Native::Info(disp) => {
                self.mem(true, INFO, FP, i64::from(disp))?;
                (INFO, INFO)
            }
        };
        self.logic(Logic::Eor, dst, src, offset, S0)
    }

    fn add_imm(&mut self, r: R, imm: u32) -> OpResult {
        if imm <= 0xfff {
            self.put(e::add_imm(reg(r), reg(r), imm, false))
        } else {
            self.imm(S0, u64::from(imm))?;
            self.put(e::add(reg(r), reg(r), S0, Shift::NONE))
        }
    }

    fn is_int32(&mut self, r: R, tag: u64, miss: Label) -> OpResult {
        self.imm(S0, tag)?;
        self.put(e::cmp(reg(r), S0, Shift::NONE))?;
        self.jcc(Cc::Lo, miss)
    }

    fn add32_ovf(&mut self, dst: R, a: R, b: R, tag: u64, miss: Label) -> OpResult {
        self.put(e::adds_w(S0, reg(a), reg(b)))?;
        self.asm.a64(
            e::b_cond(Cond::Vs, 0)?,
            Form::A64Branch19,
            Target::Local(miss),
        )?;
        self.box_int32(dst, tag)
    }

    fn add32_imm_ovf(&mut self, dst: R, a: R, imm: i32, tag: u64, miss: Label) -> OpResult {
        let n = imm.unsigned_abs();
        if n > 0xfff {
            self.imm(S1, u64::from(imm as u32))?;
            self.put(e::adds_w(S0, reg(a), S1))?;
        } else if imm < 0 {
            self.put(e::subs_w_imm(S0, reg(a), n, false))?;
        } else {
            self.put(e::adds_w_imm(S0, reg(a), n, false))?;
        }
        self.asm.a64(
            e::b_cond(Cond::Vs, 0)?,
            Form::A64Branch19,
            Target::Local(miss),
        )?;
        self.box_int32(dst, tag)
    }

    fn sub32_ovf(&mut self, dst: R, a: R, b: R, tag: u64, miss: Label) -> OpResult {
        self.put(e::subs_w(S0, reg(a), reg(b)))?;
        self.asm.a64(
            e::b_cond(Cond::Vs, 0)?,
            Form::A64Branch19,
            Target::Local(miss),
        )?;
        self.box_int32(dst, tag)
    }

    fn bit32(&mut self, op: Bit, dst: R, a: R, b: R, tag: u64) -> OpResult {
        let (d, a, b) = (reg(dst), reg(a), reg(b));
        match op {
            // The tag of both operands is the tag of the result.
            Bit::And => self.put(e::and(d, a, b, Shift::NONE)),
            Bit::Or => self.put(e::orr(d, a, b, Shift::NONE)),
            Bit::Xor => {
                self.put(e::eor(S0, a, b, Shift::NONE))?;
                self.logic(Logic::Orr, d, S0, tag, S1)
            }
        }
    }

    fn bit32_imm(&mut self, op: Bit, dst: R, a: R, imm: i32, _: u64) -> OpResult {
        let (d, a, low) = (reg(dst), reg(a), u64::from(imm as u32));
        // The tag of `a` is the tag of the result: the high half of the immediate keeps it.
        match op {
            Bit::Or | Bit::Xor if imm == 0 => self.copy(d, a),
            Bit::And if imm == -1 => self.copy(d, a),
            Bit::And => self.logic(Logic::And, d, a, (u64::from(u32::MAX) << 32) | low, S0),
            Bit::Or => self.logic(Logic::Orr, d, a, low, S0),
            Bit::Xor => self.logic(Logic::Eor, d, a, low, S0),
        }
    }

    fn shl32_imm(&mut self, dst: R, a: R, n: u32, tag: u64) -> OpResult {
        match count32(n)? {
            0 => self.copy(reg(dst), reg(a)),
            n => {
                self.put(e::lsl_w_imm(S0, reg(a), n))?;
                self.box_int32(dst, tag)
            }
        }
    }

    fn sar32_imm(&mut self, dst: R, a: R, n: u32, tag: u64) -> OpResult {
        match count32(n)? {
            0 => self.copy(reg(dst), reg(a)),
            n => {
                self.put(e::asr_w_imm(S0, reg(a), n))?;
                self.box_int32(dst, tag)
            }
        }
    }

    fn shr32_imm(&mut self, dst: R, a: R, n: u32, tag: u64, miss: Label) -> OpResult {
        match count32(n)? {
            0 => {
                self.put(e::tst_bit(reg(a), 31))?;
                self.jcc(Cc::Ne, miss)?;
                self.copy(reg(dst), reg(a))
            }
            n => {
                self.put(e::lsr_w_imm(S0, reg(a), n))?;
                self.box_int32(dst, tag)
            }
        }
    }

    fn cmp32(&mut self, a: R, b: R) -> OpResult {
        self.put(e::cmp_w(reg(a), reg(b)))
    }

    fn cmp(&mut self, a: R, b: R) -> OpResult {
        self.put(e::cmp(reg(a), reg(b), Shift::NONE))
    }

    fn cmp_imm(&mut self, a: R, imm: u64) -> OpResult {
        if imm <= 0xfff {
            self.put(e::cmp_imm(reg(a), imm as u32, false))
        } else {
            self.imm(S0, imm)?;
            self.put(e::cmp(reg(a), S0, Shift::NONE))
        }
    }

    fn set_bool(&mut self, dst: R, cc: Cc, t: u64, f: u64) -> OpResult {
        // movz / movk keep the flags.
        let done = self.asm.new_label();
        self.imm(reg(dst), t)?;
        self.jcc(cc, done)?;
        self.imm(reg(dst), f)?;
        self.bind(done)
    }

    fn mov_keep(&mut self, dst: R, imm: u64) -> OpResult {
        // movz / movk keep the flags.
        small(imm)?;
        self.imm(reg(dst), imm)
    }

    fn jmp(&mut self, l: Label) -> OpResult {
        self.asm
            .a64(e::b(0)?, Form::A64Branch26, Target::Local(l))?;
        Ok(())
    }

    fn jcc(&mut self, cc: Cc, l: Label) -> OpResult {
        self.asm
            .a64(e::b_cond(cond(cc), 0)?, Form::A64Branch19, Target::Local(l))?;
        Ok(())
    }

    fn bind(&mut self, l: Label) -> OpResult {
        self.asm.bind(l)?;
        Ok(())
    }

    fn pad(&mut self) -> OpResult {
        self.asm.pad();
        Ok(())
    }

    fn call_rt(&mut self, entry: u32, off: u32, arg: Arg) -> OpResult<u32> {
        match arg {
            Arg::None => {}
            Arg::R(r) => self.put(e::mov(X3, reg(r)))?,
            Arg::Imm(v) => self.imm(X3, v)?,
        }
        self.put(e::mov(X0, CX))?;
        self.put(e::mov(X1, FP))?;
        self.imm(X2, u64::from(off))?;
        self.asm.a64(
            e::ldr(CALL, CX, 0)?,
            Form::A64Ldst64Imm12,
            Target::Runtime(entry),
        )?;
        self.put(e::blr(CALL))?;
        Ok(self.asm.offset())
    }

    fn budget_dec(&mut self, budget: u32, poll: Label) -> OpResult {
        self.mem(true, S0, CX, i64::from(budget))?;
        self.put(e::subs_imm(S0, S0, 1, false))?;
        self.mem(false, S0, CX, i64::from(budget))?;
        self.jcc(Cc::Le, poll)
    }

    fn add_counter(&mut self, off: u32) -> OpResult {
        self.mem(true, S0, CX, i64::from(off))?;
        self.put(e::add_imm(S0, S0, 1, false))?;
        self.mem(false, S0, CX, i64::from(off))
    }

    fn native_stack_check(&mut self, limit: u32, overflow: Label) -> OpResult {
        self.mem(true, CALL, CX, i64::from(limit))?;
        self.put(e::mov(S0, SP))?;
        self.put(e::cmp(S0, CALL, Shift::NONE))?;
        self.jcc_ls(overflow)
    }

    fn enter_record(&mut self) -> OpResult<Vec<UnwindRow>> {
        let rows = self.push_record()?;
        self.put(e::mov(CX, X0))?;
        self.put(e::mov(FP, X1))?;
        Ok(rows)
    }

    fn leave_record(&mut self) -> OpResult<Vec<UnwindRow>> {
        let mut rows = self.pop_record()?;
        self.put(Ok(e::ret()))?;
        rows.push(UnwindRow::RestoreState {
            at: self.asm.offset(),
        });
        Ok(rows)
    }

    fn resume_point(&mut self, pad: Label, vector: Option<u32>) -> OpResult {
        self.way_back(vector)?;
        self.bind(pad)
    }

    fn addr(&mut self, dst: R, l: Label) -> OpResult {
        self.asm
            .a64(e::adr(reg(dst), 0)?, Form::A64Adr21, Target::Local(l))?;
        Ok(())
    }

    fn pad_jc(&mut self) -> OpResult {
        self.asm.put32(e::bti_jc());
        Ok(())
    }

    fn enter_record_t(&mut self) -> OpResult<Vec<UnwindRow>> {
        let rows = self.push_record()?;
        self.put(e::mov(CX, X0))?;
        self.put(e::mov(FP, X2))?;
        self.put(e::mov(ACC, X3))?;
        Ok(rows)
    }

    fn leave_t(&mut self, pc: R, fp: R, table: u32, far: u32) -> OpResult<Vec<UnwindRow>> {
        debug_assert!(pc != R::Acc && fp != R::Acc && pc != fp);
        // The arguments (cx, pc, fp, acc); the accumulator x0 first.
        self.put(e::mov(X3, ACC))?;
        self.put(e::mov(X1, reg(pc)))?;
        self.put(e::mov(X2, reg(fp)))?;
        self.put(e::mov(X0, CX))?;
        // The T0 handler [cx + table + 8 * byte at pc]: in x16, or in x17 for the shared jump.
        let to = if far == 0 { CALL } else { S0 };
        self.put(e::ldrb(S0, X1, 0))?;
        self.put(e::add(to, X0, S0, Shift::Lsl(3)))?;
        self.mem(true, to, to, i64::from(table))?;
        let mut rows = self.pop_record()?;
        if far != 0 {
            self.mem(true, CALL, X0, i64::from(far))?;
        }
        self.put(e::br(CALL))?;
        rows.push(UnwindRow::RestoreState {
            at: self.asm.offset(),
        });
        Ok(rows)
    }

    fn is_kind(&mut self, r: R, off: u32, kind: u8, miss: Label) -> OpResult {
        self.put(e::ldrb(S0, reg(r), i64::from(off)))?;
        self.put(e::cmp_imm(S0, u32::from(kind), false))?;
        self.jcc(Cc::Ne, miss)
    }

    fn ld_elem(&mut self, dst: R, base: R, key: R, at: u32) -> OpResult {
        self.elem(base, key)?;
        self.put(e::ldr(reg(dst), S0, i64::from(at)))
    }

    fn st_elem(&mut self, src: R, base: R, key: R, at: u32) -> OpResult {
        self.elem(base, key)?;
        self.put(e::str(reg(src), S0, i64::from(at)))
    }

    fn jz_bit(&mut self, r: R, bit: u32, l: Label) -> OpResult {
        self.put(e::tst_bit(reg(r), bit))?;
        self.jcc(Cc::Eq, l)
    }

    fn num_to_f(&mut self, dst: F, r: R, offset: u64, miss: Label) -> OpResult {
        // `S0 = -offset`: the sum is the bits of a double, and it has a carry for each number.
        self.imm(S0, offset.wrapping_neg())?;
        self.put(e::adds(S1, reg(r), S0, Shift::NONE))?;
        self.jcc(Cc::Lo, miss)?;
        self.put(e::fmov_dx(freg(dst), S1))?;
        self.put(e::cmp(reg(r), S0, Shift::NONE))?;
        let done = self.asm.new_label();
        self.jcc(Cc::Lo, done)?;
        self.put(e::scvtf_dw(freg(dst), reg(r)))?;
        self.bind(done)
    }

    fn raw_to_f(&mut self, dst: F, r: R) -> OpResult {
        self.put(e::fmov_dx(freg(dst), reg(r)))
    }

    fn f_to_raw(&mut self, dst: R, f: F, nan: u64) -> OpResult {
        let done = self.asm.new_label();
        self.put(e::fmov_xd(reg(dst), freg(f)))?;
        self.asm.put32(e::fcmp(freg(f), freg(f)));
        self.b_cond(Cond::Vc, done)?;
        self.imm(reg(dst), nan)?;
        self.bind(done)
    }

    fn f_op(&mut self, op: FOp, a: F, b: F) -> OpResult {
        let w = match op {
            FOp::Add => e::fadd,
            FOp::Sub => e::fsub,
            FOp::Mul => e::fmul,
            FOp::Div => e::fdiv,
        };
        self.asm.put32(w(freg(a), freg(a), freg(b)));
        Ok(())
    }

    fn box_f(&mut self, dst: R, f: F, n: NumberBits, done: Label) -> OpResult {
        let (int, nan) = (self.asm.new_label(), self.asm.new_label());
        // The int32 of a trunc that converts back to the same bits is the number.
        self.put(e::fcvtzs_wd(S0, freg(f)))?;
        self.put(e::scvtf_dw(e::D2, S0))?;
        self.put(e::fmov_xd(S1, e::D2))?;
        self.put(e::fmov_xd(reg(dst), freg(f)))?;
        self.put(e::cmp(reg(dst), S1, Shift::NONE))?;
        self.jcc(Cc::Eq, int)?;
        self.asm.put32(e::fcmp(freg(f), freg(f)));
        self.b_cond(Cond::Vs, nan)?;
        self.imm(S1, n.offset)?;
        self.put(e::add(reg(dst), reg(dst), S1, Shift::NONE))?;
        self.jmp(done)?;
        self.bind(int)?;
        self.box_int32(dst, n.tag)?;
        self.jmp(done)?;
        self.bind(nan)?;
        self.imm(reg(dst), n.nan)?;
        self.jmp(done)
    }

    fn f_jcc(&mut self, cc: Cc, a: F, b: F, yes: Label) -> OpResult {
        // The conditions that are false for an unordered compare (N = Z = 0, C = V = 1).
        let cond = match cc {
            Cc::Lt => Cond::Mi,
            Cc::Le => Cond::Ls,
            Cc::Gt => Cond::Gt,
            Cc::Ge => Cond::Ge,
            Cc::Eq => Cond::Eq,
            _ => return Err(OpError::Range),
        };
        self.asm.put32(e::fcmp(freg(a), freg(b)));
        self.b_cond(cond, yes)
    }

    fn mul32(&mut self, dst: R, a: R, b: R, tag: u64, miss: Label) -> OpResult {
        let ok = self.asm.new_label();
        self.put(e::smull(S0, reg(a), reg(b)))?;
        self.put(e::lsl_imm(S1, S0, 32))?;
        self.put(e::cmp(S0, S1, Shift::Asr(32)))?;
        self.jcc(Cc::Ne, miss)?;
        self.asm
            .a64(e::cbnz(S0, 0)?, Form::A64Branch19, Target::Local(ok))?;
        // A product 0 with a negative factor is -0.
        self.put(e::orr(S0, reg(a), reg(b), Shift::NONE))?;
        self.put(e::tst_bit(S0, 31))?;
        self.jcc(Cc::Ne, miss)?;
        self.bind(ok)?;
        // `S1` is the low half of the product, shifted up (0 for a product 0).
        self.put(e::lsr_imm(S0, S1, 32))?;
        self.box_int32(dst, tag)
    }

    fn rem32(&mut self, dst: R, a: R, b: R, tag: u64) -> OpResult {
        debug_assert!(dst == R::Acc);
        let (n, d) = (reg(a), reg(b).code() << 16);
        self.raw(raw::SDIV_W | d, S0, n)?;
        self.raw(raw::MSUB_W | d | n.code() << 10, S0, S0)?;
        self.box_int32(dst, tag)
    }

    fn div32(&mut self, dst: R, a: R, b: R, tag: u64, over: Label) -> OpResult {
        let int = self.asm.new_label();
        self.int_to_f(F::F0, a, false)?;
        self.int_to_f(F::F1, b, false)?;
        self.f_op(FOp::Div, F::F0, F::F1)?;
        // Saturating, and 0 for a NaN: neither is equal to the quotient then.
        self.put(e::fcvtzs_wd(S0, freg(F::F0)))?;
        self.put(e::scvtf_dw(e::D2, S0))?;
        self.asm.put32(e::fcmp(freg(F::F0), e::D2));
        self.jcc(Cc::Ne, over)?;
        // 0 or -0: only 0 has the bits 0.
        self.asm
            .a64(e::cbnz(S0, 0)?, Form::A64Branch19, Target::Local(int))?;
        self.put(e::fmov_xd(S1, freg(F::F0)))?;
        self.asm
            .a64(e::cbnz(S1, 0)?, Form::A64Branch19, Target::Local(over))?;
        self.bind(int)?;
        self.box_int32(dst, tag)
    }

    fn int_to_f(&mut self, dst: F, r: R, unsigned: bool) -> OpResult {
        self.put(if unsigned {
            e::ucvtf_dw(freg(dst), reg(r))
        } else {
            e::scvtf_dw(freg(dst), reg(r))
        })
    }

    fn budget_loop(&mut self, budget: u32, head: Label, poll: Label) -> OpResult {
        // `b.cond` reaches 1 MiB back; the 5 words are nothing next to the rest of it.
        let near = self.asm.bound(head);
        if near.is_none_or(|at| self.asm.offset() - at > (1 << 20) - 64) {
            self.budget_dec(budget, poll)?;
            return self.jmp(head);
        }
        self.mem(true, S0, CX, i64::from(budget))?;
        self.put(e::subs_imm(S0, S0, 1, false))?;
        self.mem(false, S0, CX, i64::from(budget))?;
        self.jcc(Cc::Gt, head)?;
        self.jmp(poll)
    }

    fn pair_to_f(&mut self, a: R, b: R, offset: u64, miss: Label) -> OpResult {
        // As `num_to_f`, with 1 constant for both.
        self.imm(S0, offset.wrapping_neg())?;
        for (dst, r) in [(F::F0, a), (F::F1, b)] {
            let done = self.asm.new_label();
            self.put(e::adds(S1, reg(r), S0, Shift::NONE))?;
            self.jcc(Cc::Lo, miss)?;
            self.put(e::fmov_dx(freg(dst), S1))?;
            self.put(e::cmp(reg(r), S0, Shift::NONE))?;
            self.jcc(Cc::Lo, done)?;
            self.put(e::scvtf_dw(freg(dst), reg(r)))?;
            self.bind(done)?;
        }
        Ok(())
    }

    fn box_wide(&mut self, dst: R, f: F, offset: u64) -> OpResult {
        self.put(e::fmov_xd(S1, freg(f)))?;
        self.imm(S0, offset)?;
        self.put(e::add(reg(dst), S1, S0, Shift::NONE))
    }

    fn box_num(&mut self, dst: R, f: F, n: NumberBits, done: Label) -> OpResult {
        // The NaN of an operation is the default NaN, or an operand: then its Value is `n.nan`.
        if n.nan != (0x7ff8 << 48) + n.offset {
            return self.box_f(dst, f, n, done);
        }
        let [int, zero, double] = [0; 3].map(|_| self.asm.new_label());
        self.put(e::fcvtzs_wd(S0, freg(f)))?;
        self.put(e::scvtf_dw(e::D2, S0))?;
        self.asm.put32(e::fcmp(freg(f), e::D2));
        self.jcc(Cc::Eq, zero)?;
        self.bind(double)?;
        self.box_wide(dst, f, n.offset)?;
        self.jmp(done)?;
        // 0 or -0: only 0 has the bits 0.
        self.bind(zero)?;
        self.asm
            .a64(e::cbnz(S0, 0)?, Form::A64Branch19, Target::Local(int))?;
        self.put(e::fmov_xd(S1, freg(f)))?;
        self.asm
            .a64(e::cbnz(S1, 0)?, Form::A64Branch19, Target::Local(double))?;
        self.bind(int)?;
        self.box_int32(dst, n.tag)?;
        self.jmp(done)
    }

    fn is_int32_pair(&mut self, a: R, b: R, tag: u64, miss: Label) -> OpResult {
        if top_run(tag).is_none() {
            self.is_int32(a, tag, miss)?;
            return self.is_int32(b, tag, miss);
        }
        // The tag is the top bits: the `and` has it exactly when both have it.
        self.put(e::and(S0, reg(a), reg(b), Shift::NONE))?;
        self.imm(S1, tag)?;
        self.put(e::cmp(S0, S1, Shift::NONE))?;
        self.jcc(Cc::Lo, miss)
    }

    fn smi_off(
        &mut self,
        off: R,
        h: R,
        kind: u32,
        f: SmiField,
        tag: u64,
        other: Label,
    ) -> OpResult {
        debug_assert!(off != h && kind & !f.kind_mask == 0);
        // `off` = the offset, still `f.shift` bits up: the tag and the kind are 0 in it.
        let (off, mask) = (reg(off), u64::from(f.kind_mask));
        if top_run(tag).is_none() {
            self.is_int32(h, tag, other)?;
            self.logic(Logic::And, S0, reg(h), mask, S0)?;
            self.put(e::cmp_imm(S0, kind, false))?;
            self.jcc(Cc::Ne, other)?;
            return self.logic(Logic::And, off, reg(h), u64::from(!f.kind_mask), S0);
        }
        match e::eor_imm(off, reg(h), tag | u64::from(kind)) {
            Err(EncError::Range) => {
                self.logic(Logic::Eor, off, reg(h), tag, S0)?;
                self.logic(Logic::Eor, off, off, u64::from(kind), S0)?;
            }
            w => self.put(w)?,
        }
        self.logic(Logic::Ands, XZR, off, tag | mask, S0)?;
        self.jcc(Cc::Ne, other)
    }

    fn ld_off(&mut self, dst: R, base: R, off: R, f: SmiField, at: u32) -> OpResult {
        self.put(e::add(S0, reg(base), reg(off), Shift::Lsr(f.shift)))?;
        self.put(e::ldr(reg(dst), S0, i64::from(at)))
    }

    fn cmp32_imm(&mut self, a: R, imm: u32) -> OpResult {
        if imm <= 0xfff {
            self.put(e::cmp_w_imm(reg(a), imm, false))
        } else {
            self.imm(S0, u64::from(imm))?;
            self.put(e::cmp_w(reg(a), S0))
        }
    }

    fn jz(&mut self, r: R, l: Label) -> OpResult {
        self.asm
            .a64(e::cbz(reg(r), 0)?, Form::A64Branch19, Target::Local(l))?;
        Ok(())
    }

    fn jnz(&mut self, r: R, l: Label) -> OpResult {
        self.asm
            .a64(e::cbnz(reg(r), 0)?, Form::A64Branch19, Target::Local(l))?;
        Ok(())
    }

    fn set_off(&mut self, off: u32) -> OpResult {
        self.imm(X2, u64::from(off))
    }

    fn call_rt_off(&mut self, entry: u32, arg: Arg) -> OpResult<u32> {
        match arg {
            Arg::None => {}
            Arg::R(r) => self.put(e::mov(X3, reg(r)))?,
            Arg::Imm(v) => self.imm(X3, v)?,
        }
        self.put(e::mov(X0, CX))?;
        self.put(e::mov(X1, FP))?;
        self.asm.a64(
            e::ldr(CALL, CX, 0)?,
            Form::A64Ldst64Imm12,
            Target::Runtime(entry),
        )?;
        self.put(e::blr(CALL))?;
        Ok(self.asm.offset())
    }

    fn is_no_number(&mut self, r: R, offset: u64, l: Label) -> OpResult {
        self.logic(Logic::Ands, XZR, reg(r), offset.wrapping_neg(), S0)?;
        self.jcc(Cc::Ne, l)
    }

    fn kind_in(&mut self, h: R, set: R, miss: Label) -> OpResult {
        self.put(e::lsrv_w(S0, reg(set), reg(h)))?;
        self.put(e::tst_bit(S0, 0))?;
        self.jcc(Cc::Eq, miss)
    }

    fn barrier(&mut self, host: R, heap: u32, gc_state: u32, miss: Label) -> OpResult {
        self.put(e::ldr(S0, CX, i64::from(heap)))?;
        self.put(e::ldrb(S0, S0, 0))?;
        self.put(e::ldrb(S1, reg(host), i64::from(gc_state)))?;
        self.put(e::cmp_w(S0, S1))?;
        self.jcc(Cc::Hs, miss)
    }

    fn st_field(&mut self, src: R, base: R, h: R, f: SmiField, at: u32) -> OpResult {
        self.put(e::lsr_w_imm(S0, reg(h), f.shift))?;
        if at != 0 {
            self.put(e::add_imm(S0, S0, at, false))?;
        }
        self.put(e::str_x(reg(src), reg(base), S0))
    }

    fn poly_case(&mut self, cell: R, id: R, p: PolyFacts, miss: Label) -> OpResult {
        let (t, next, hit) = (reg(cell), self.asm.new_label(), self.asm.new_label());
        self.put(e::add_imm(S1, t, p.count * p.size, false))?;
        self.bind(next)?;
        self.put(e::ldr(S0, t, i64::from(p.cases)))?;
        self.put(e::add_imm(t, t, p.size, false))?;
        self.put(e::cmp_w(S0, reg(id)))?;
        self.jcc(Cc::Eq, hit)?;
        self.put(e::cmp(t, S1, Shift::NONE))?;
        self.jcc(Cc::Ne, next)?;
        self.jmp(miss)?;
        self.bind(hit)?;
        // The case before the pointer.
        self.put(e::ldr(
            t,
            t,
            i64::from(p.cases + p.handler) - i64::from(p.size),
        ))
    }

    fn is_string(&mut self, r: R, off: u32, last: u8, miss: Label) -> OpResult {
        self.put(e::ldrb(S0, reg(r), i64::from(off)))?;
        self.put(e::sub_imm(S0, S0, 1, false))?;
        self.put(e::cmp_imm(S0, u32::from(last), false))?;
        self.jcc(Cc::Hs, miss)
    }

    fn ld_len(&mut self, dst: R, base: R, off: u32, tag: u64) -> OpResult {
        self.put(e::ldr(S0, reg(base), i64::from(off)))?;
        self.imm(S1, tag)?;
        self.put(e::add_uxtw(reg(dst), S1, S0, 0))
    }

    fn kind_outside(&mut self, r: R, off: u32, first: u8, last: u8, l: Label) -> OpResult {
        if first > last {
            return Err(OpError::Range);
        }
        let span = u32::from(last) - u32::from(first) + 1;
        self.put(e::ldrb(S0, reg(r), i64::from(off)))?;
        if first != 0 {
            self.put(e::sub_imm(S0, S0, u32::from(first), false))?;
        }
        self.put(e::cmp_imm(S0, span, false))?;
        self.jcc(Cc::Hs, l)
    }

    fn set_fp(&mut self, src: R) -> OpResult {
        self.put(e::mov(FP, reg(src)))
    }

    fn jmp_at(&mut self, r: R, disp: u32) -> OpResult {
        // x16: the register of an indirect jump (`check_pads`, `bti`).
        self.put(e::add_imm(CALL, reg(r), disp, false))?;
        self.put(e::br(CALL))
    }

    fn direct_entry_off(&self, _limit: u32) -> u32 {
        // The pad 1, the record 4, the arguments 3, the stack check 4, the info 2, undefined 1
        // instructions.
        4 * (1 + 4 + 3 + 4 + 2 + 1)
    }

    fn site_mark(&self) -> u32 {
        0
    }

    fn near_call(&mut self, l: Label) -> OpResult {
        if let Some(id) = super::stub_label_id(l) {
            return Ok(self
                .asm
                .a64(e::bl(0)?, Form::A64Branch26, Target::Stub(id))?);
        }
        // `adr` and not `bl`: the text check of a unit has no `bl` to a local label. x30 is in the
        // native record, so it is free here.
        self.asm
            .a64(e::adr(CALL, 0)?, Form::A64Adr21, Target::Local(l))?;
        self.put(e::blr(CALL))
    }

    fn near_pad(&mut self) -> OpResult {
        self.asm.pad();
        Ok(())
    }

    fn near_ret(&mut self, hit: bool) -> OpResult {
        if hit {
            self.put(e::cmp(XZR, XZR, Shift::NONE))?;
        } else {
            // The frame pointer is never 0.
            self.put(e::tst(FP, FP, Shift::NONE))?;
        }
        self.put(Ok(e::ret()))
    }

    fn st32(&mut self, src: R, base: R) -> OpResult {
        self.raw(raw::STR_W, reg(src), reg(base))
    }

    fn shape_of(&mut self, dst: R, object: R, cage: u64) -> OpResult {
        debug_assert!(dst != object);
        // The id has 32 bits, so it stays inside the cage.
        if !cage.is_power_of_two() || cage < 1 << 32 {
            return Err(OpError::Range);
        }
        self.raw(raw::LDR_W, reg(dst), reg(object))?;
        self.put(e::and_imm(S0, reg(object), cage.wrapping_neg()))?;
        self.put(e::orr(reg(dst), reg(dst), S0, Shift::NONE))
    }

    fn rep_in(&mut self, shape: R, set: R, d: LastField, miss: Label) -> OpResult {
        self.put(e::ldr(S0, reg(shape), i64::from(d.counts)))?;
        self.put(e::and_imm(S0, S0, u64::from(d.count_mask)))?;
        self.put(e::ldr(S1, reg(shape), i64::from(d.descriptors)))?;
        self.put(e::add(S1, S1, S0, Shift::Lsl(d.entry_shift)))?;
        self.put(e::ldr(S0, S1, i64::from(d.last)))?;
        self.put(e::lsr_w_imm(S0, S0, d.rep_shift))?;
        self.put(e::and_imm(S0, S0, 7))?;
        self.put(e::orr_imm(S0, S0, u64::from(d.set_shift)))?;
        self.put(e::lsrv_w(S0, reg(set), S0))?;
        self.put(e::tst_bit(S0, 0))?;
        self.jcc(Cc::Eq, miss)
    }

    fn has_room(
        &mut self,
        slots: R,
        h: R,
        f: SmiField,
        capacity: u32,
        data: u32,
        miss: Label,
    ) -> OpResult {
        self.put(e::ldr(S0, reg(slots), i64::from(capacity)))?;
        self.put(e::lsl_w_imm(S0, S0, 3))?;
        self.put(e::add_imm(S0, S0, data, false))?;
        self.put(e::lsr_w_imm(S1, reg(h), f.shift))?;
        self.put(e::cmp_w(S1, S0))?;
        self.jcc(Cc::Hs, miss)
    }

    fn stub_case(&mut self, h: R, id: R, name: R, s: StubCase, miss: Label) -> OpResult {
        let (t, id, n) = (reg(h), reg(id), reg(name));
        // `ep9_vm` `stub_cache::index_lean`. The index has the low bits of the sum only, so the
        // high half of `id` changes nothing.
        let fold = Shift::Lsr(s.entries_log2);
        self.put(e::eor(S0, id, id, fold))?;
        self.put(e::eor(S1, n, n, fold))?;
        self.put(e::lsr_imm(S0, S0, 3))?;
        self.put(e::add(S0, S0, S1, Shift::Lsr(3)))?;
        self.put(e::ldr(t, CX, i64::from(s.table)))?;
        self.put(e::and_imm(S0, S0, (1 << s.entries_log2) - 1))?;
        self.put(e::add(t, t, S0, Shift::Lsl(s.entry_log2)))?;
        self.put(e::ldp(S0, S1, t, 0, PairMode::Offset))?;
        self.put(e::cmp(S1, n, Shift::NONE))?;
        self.jcc(Cc::Ne, miss)?;
        let op = u16::try_from(s.op).map_err(|_| OpError::Range)?;
        self.put(e::movz(S1, op, 32))?;
        self.put(e::add_uxtw(S1, S1, id, 0))?;
        self.put(e::cmp(S0, S1, Shift::NONE))?;
        self.jcc(Cc::Ne, miss)?;
        self.put(e::ldr(t, t, 16))
    }

    fn stub_victim(&mut self, h: R, id: R, name: R, s: StubCase, miss: Label) -> OpResult {
        let (t, id, n) = (reg(h), reg(id), reg(name));
        // The key: the operation over the ShapeId.
        self.put(e::lsl_imm(t, t, 32))?;
        self.put(e::add_uxtw(id, t, id, 0))?;
        // `ep9_vm` `stub_cache::victim_index`. The rotate is a shift in 64 bits and the xor of the
        // 2 halves; the index has no bit above the low half.
        self.put(e::lsr_w_imm(S0, id, 3))?;
        self.put(e::lsr_w_imm(S1, n, 3))?;
        self.put(e::eor(S0, S0, S1, Shift::Lsl(11)))?;
        self.put(e::eor(S0, S0, S0, Shift::Lsr(32)))?;
        self.put(e::eor(S1, S0, S0, Shift::Lsr(s.victim_log2)))?;
        self.put(e::eor(S0, S1, S0, Shift::Lsr(2 * s.victim_log2)))?;
        self.put(e::and_imm(S0, S0, (1 << s.victim_log2) - 1))?;
        self.put(e::ldr(t, CX, i64::from(s.table)))?;
        self.put(e::add(t, t, S0, Shift::Lsl(s.entry_log2)))?;
        self.put(e::add_imm(t, t, s.victim >> 12, true))?;
        self.put(e::ldp(S0, S1, t, 0, PairMode::Offset))?;
        self.put(e::cmp(S1, n, Shift::NONE))?;
        self.jcc(Cc::Ne, miss)?;
        self.put(e::cmp(S0, id, Shift::NONE))?;
        self.jcc(Cc::Ne, miss)?;
        self.put(e::ldr(t, t, 16))
    }

    fn tst32_imm(&mut self, a: R, imm: i32) -> OpResult {
        match e::tst_w_imm(reg(a), imm as u32) {
            Err(EncError::Range) => {
                self.imm(S0, u64::from(imm as u32))?;
                self.put(e::tst_w(reg(a), S0))
            }
            w => self.put(w),
        }
    }

    fn add_off(&mut self, r: R) -> OpResult {
        self.put(e::add(reg(r), reg(r), X2, Shift::NONE))
    }

    fn kind_below(&mut self, r: R, off: u32, first: u8, l: Label) -> OpResult {
        self.put(e::ldrb(S0, reg(r), i64::from(off)))?;
        self.put(e::cmp_imm(S0, u32::from(first), false))?;
        self.jcc(Cc::Lo, l)
    }

    fn lea_slot(&mut self, dst: R, slots: i64) -> OpResult {
        let d = u32::try_from(slots * 8).map_err(|_| OpError::Range)?;
        if d <= 0xfff {
            self.put(e::add_imm(reg(dst), FP, d, false))
        } else {
            self.imm(S0, u64::from(d))?;
            self.put(e::add(reg(dst), FP, S0, Shift::NONE))
        }
    }

    fn ld_pair(&mut self, lo: R, hi: R, base: Base, disp: i64) -> OpResult {
        let b = Self::base(base);
        match e::ldp(reg(lo), reg(hi), b, disp, PairMode::Offset) {
            Err(EncError::Range) if base == Base::R(lo) => {
                self.ld(hi, base, disp + 8)?;
                self.ld(lo, base, disp)
            }
            Err(EncError::Range) => {
                self.ld(lo, base, disp)?;
                self.ld(hi, base, disp + 8)
            }
            w => self.put(w),
        }
    }

    fn st_pair(&mut self, lo: R, hi: R, base: Base, disp: i64) -> OpResult {
        let b = Self::base(base);
        match e::stp(reg(lo), reg(hi), b, disp, PairMode::Offset) {
            Err(EncError::Range) => {
                self.st(lo, base, disp)?;
                self.st(hi, base, disp + 8)
            }
            w => self.put(w),
        }
    }

    fn call_site(
        &mut self,
        to: Label,
        off: u32,
        limit: Option<u32>,
        vector: Option<u32>,
    ) -> OpResult<u32> {
        self.imm(X2, u64::from(off))?;
        if let Some(limit) = limit {
            self.imm(X3, u64::from(limit))?;
        }
        self.near_call(to)?;
        let ret = self.asm.offset();
        self.way_back(vector)?;
        Ok(ret)
    }

    fn tail_site(&mut self, word: u32, limit: Option<u32>) -> OpResult {
        if let Some(limit) = limit {
            self.imm(X3, u64::from(limit))?;
        }
        self.put(e::ldr(CALL, CX, i64::from(word)))?;
        self.put(e::br(CALL))
    }

    fn step_stub(&mut self, word: u32, byte: u8) -> OpResult {
        self.put(e::mov(X3, ACC))?;
        self.put(e::mov(X0, CX))?;
        self.put(e::mov(X1, FP))?;
        self.put(e::ldr(CALL, CX, i64::from(word)))?;
        self.put(e::ldr(CALL, CALL, 8 * i64::from(byte)))?;
        self.put(e::br(CALL))
    }

    fn ld_kind(&mut self, dst: R, r: R, off: u32, first: u8) -> OpResult {
        self.put(e::ldrb(reg(dst), reg(r), i64::from(off)))?;
        if first == 0 {
            return Ok(());
        }
        self.put(e::sub_w_imm(reg(dst), reg(dst), u32::from(first), false))
    }

    fn view_ld(&mut self, t: Raw, dst: R, base: R, key: R, at: u32, tag: u64) -> OpResult {
        let base = if at == 0 {
            reg(base)
        } else {
            self.put(e::add_imm(S0, reg(base), at, false))?;
            S0
        };
        let op = match t {
            Raw::U8 => raw::LDRB_X,
            Raw::U16 => raw::LDRH_X,
        };
        let word = op | reg(key).code() << 16 | base.code() << 5 | S0.code();
        self.asm.put32(word);
        self.box_int32(dst, tag)
    }

    fn inc_slot(&mut self, slot: i64) -> OpResult {
        let t = reg(R::T0);
        self.mem(true, t, FP, 8 * slot)?;
        self.put(e::add_imm(t, t, 1, false))?;
        self.mem(false, t, FP, 8 * slot)
    }

    fn to_site(&mut self, r: R, _: u32) -> OpResult {
        self.asm.put32(raw::RET | reg(r).code() << 5);
        Ok(())
    }

    fn fill(&mut self, n: u32) -> OpResult {
        let at = |i: u32| i64::from(8 * i);
        if n > 96 {
            // 4 for each pass, up to 3 past the end.
            let next = self.asm.new_label();
            self.put(e::mov(S1, FP))?;
            self.imm(S0, u64::from(8 * n))?;
            self.put(e::add(S0, FP, S0, Shift::NONE))?;
            self.raw(raw::DUP_2D, V2, ACC)?;
            self.bind(next)?;
            self.raw(raw::STP_Q_POST_32 | V2.code() << 10, V2, S1)?;
            self.put(e::cmp(S1, S0, Shift::NONE))?;
            return self.jcc(Cc::Lo, next);
        }
        if n <= 4 {
            for i in 0..n / 2 {
                self.put(e::stp(ACC, ACC, FP, at(2 * i), PairMode::Offset))?;
            }
            if n % 2 != 0 {
                self.put(e::str(ACC, FP, at(n - 1)))?;
            }
            return Ok(());
        }
        // 2 in a register, up to 1 past the end.
        self.raw(raw::DUP_2D, V2, ACC)?;
        let pairs = n.div_ceil(2);
        for i in 0..pairs / 2 {
            self.raw(raw::STP_Q | (2 * i) << 15 | V2.code() << 10, V2, FP)?;
        }
        if pairs % 2 != 0 {
            self.raw(raw::STR_Q | (pairs - 1) << 10, V2, FP)?;
        }
        Ok(())
    }

    fn bits32(&mut self, dst: R, src: R, from: u32, width: u32) -> OpResult {
        if width == 0 || from + width > 32 {
            return Err(OpError::Range);
        }
        self.put(e::lsr_w_imm(reg(dst), reg(src), from))?;
        if from + width == 32 {
            return Ok(());
        }
        self.put(e::and_imm(reg(dst), reg(dst), (1 << width) - 1))
    }

    fn shift32(&mut self, op: ShiftOp, dst: R, a: R, b: R, tag: u64, miss: Label) -> OpResult {
        let op_word = match op {
            ShiftOp::Left => raw::LSLV_W,
            ShiftOp::Right => raw::ASRV_W,
            ShiftOp::RightLogical => raw::LSRV_W,
        };
        self.raw(op_word | reg(b).code() << 16, S0, reg(a))?;
        if op == ShiftOp::RightLogical {
            self.put(e::tst_bit(S0, 31))?;
            self.jcc(Cc::Ne, miss)?;
        }
        self.box_int32(dst, tag)
    }

    fn f_to_int32(&mut self, dst: R, f: F, tag: u64, miss: Label) -> OpResult {
        self.asm
            .put32(raw::FCVTZS_XD | Self::low(f) << 5 | S0.code());
        // A double outside int64 gives the largest or the least int64: only for them, + 1 and - 1
        // overflow. NaN gives 0.
        self.put(e::adds_imm(XZR, S0, 1, false))?;
        self.b_cond(Cond::Vs, miss)?;
        self.put(e::subs_imm(XZR, S0, 1, false))?;
        self.b_cond(Cond::Vs, miss)?;
        self.put(e::lsr_w_imm(S0, S0, 0))?;
        self.box_int32(dst, tag)
    }
}

/// The instruction words of the shared routines that `ep9_masm` has no encoder for: the operand
/// fields are 0 (`rd` or `rt` in bits 0 to 4, `rn` in bits 5 to 9, `rm` from bit 16), and a load
/// or a store has the offset 0. `tests/ops_golden.rs` holds each one against `llvm-mc`.
mod raw {
    pub(super) const STR_W: u32 = 0xb900_0000;
    pub(super) const LDR_W: u32 = 0xb940_0000;
    pub(super) const FCVTZS_XD: u32 = 0x9e78_0000;
    pub(super) const LSLV_W: u32 = 0x1ac0_2000;
    pub(super) const LSRV_W: u32 = 0x1ac0_2400;
    pub(super) const ASRV_W: u32 = 0x1ac0_2800;
    pub(super) const SDIV_W: u32 = 0x1ac0_0c00;
    /// `rd = ra - rn x rm`, with `ra` from bit 10.
    pub(super) const MSUB_W: u32 = 0x1b00_8000;
    // `[xn, wm, uxtw #size]`, with `wm` from bit 16.
    pub(super) const LDRB_X: u32 = 0x3860_4800;
    pub(super) const LDRH_X: u32 = 0x7860_5800;
    /// `ret rn`, for a register that is not x30.
    pub(super) const RET: u32 = 0xd65f_0000;
    /// `dup vd.2d, xn`.
    pub(super) const DUP_2D: u32 = 0x4e08_0c00;
    /// `stp qt, qt2, [xn, #imm]`: `qt2` from bit 10, the offset in units of 16 from bit 15.
    pub(super) const STP_Q: u32 = 0xad00_0000;
    /// `stp qt, qt2, [xn], #32`.
    pub(super) const STP_Q_POST_32: u32 = 0xac81_0000;
    /// `str qt, [xn, #imm]`: the offset in units of 16 from bit 10.
    pub(super) const STR_Q: u32 = 0x3d80_0000;
}

impl A64 {
    /// Where a return to a site goes on. Its first byte is the marker: each `ldr x27, [xn, ..]` and `mov x27, xn`
    /// has it for `n` = 7, 15 or 23, and so [`INFO`] is the FunctionInfo of the frame here.
    fn way_back(&mut self, vector: Option<u32>) -> OpResult {
        const { assert!(STUB_RESUME as u32 == (INFO.code() & 7) << 5 | DATA.code()) };
        match vector {
            Some(at) => self.put(e::ldr(DATA, INFO, i64::from(at))),
            None => self.put(e::mov(DATA, INFO)),
        }
    }

    /// The word `op` ([`raw`]) with `rd` or `rt`, and `rn`.
    fn raw(&mut self, op: u32, rt: Reg, rn: Reg) -> OpResult {
        self.asm.put32(op | rn.code() << 5 | rt.code());
        Ok(())
    }

    /// The number of the register of `f`.
    fn low(f: F) -> u32 {
        match f {
            F::F0 => 0,
            F::F1 => 1,
        }
    }
}

impl A64 {
    /// Saves the native frame record and the 3 fixed registers. Gives the unwind rows.
    fn push_record(&mut self) -> OpResult<Vec<UnwindRow>> {
        let mut rows = Vec::new();
        self.put(e::stp(X29, X30, SP, -RECORD, PairMode::Pre))?;
        let at = self.asm.offset();
        rows.push(UnwindRow::Cfa {
            at,
            reg: UnwindReg::Sp,
            off: RECORD as u32,
        });
        rows.push(UnwindRow::Saved {
            at,
            reg: UnwindReg::X29,
            off: RECORD as u32,
        });
        rows.push(UnwindRow::Saved {
            at,
            reg: UnwindReg::X30,
            off: RECORD as u32 - 8,
        });
        self.put(e::mov(X29, SP))?;
        rows.push(UnwindRow::Cfa {
            at: self.asm.offset(),
            reg: UnwindReg::X29,
            off: RECORD as u32,
        });
        self.put(e::stp(FP, DATA, SP, 16, PairMode::Offset))?;
        let at = self.asm.offset();
        rows.push(UnwindRow::Saved {
            at,
            reg: UnwindReg::X26,
            off: RECORD as u32 - 16,
        });
        rows.push(UnwindRow::Saved {
            at,
            reg: UnwindReg::X27,
            off: RECORD as u32 - 24,
        });
        self.put(e::str(CX, SP, 32))?;
        rows.push(UnwindRow::Saved {
            at: self.asm.offset(),
            reg: UnwindReg::X28,
            off: RECORD as u32 - 32,
        });
        Ok(rows)
    }

    /// Restores the 3 fixed registers and the native frame record (an epilogue after a
    /// remember row). Gives the unwind rows; the caller adds the last instruction and the
    /// restore row.
    fn pop_record(&mut self) -> OpResult<Vec<UnwindRow>> {
        let mut rows = vec![UnwindRow::Remember {
            at: self.asm.offset(),
        }];
        self.put(e::ldp(FP, DATA, SP, 16, PairMode::Offset))?;
        self.put(e::ldr(CX, SP, 32))?;
        let at = self.asm.offset();
        for r in [UnwindReg::X26, UnwindReg::X27, UnwindReg::X28] {
            rows.push(UnwindRow::Restored { at, reg: r });
        }
        self.put(e::ldp(X29, X30, SP, RECORD, PairMode::Post))?;
        let at = self.asm.offset();
        rows.push(UnwindRow::Cfa {
            at,
            reg: UnwindReg::Sp,
            off: 0,
        });
        rows.push(UnwindRow::Restored {
            at,
            reg: UnwindReg::X29,
        });
        rows.push(UnwindRow::Restored {
            at,
            reg: UnwindReg::X30,
        });
        Ok(rows)
    }
}

impl A64 {
    /// `d = a`; nothing when they are 1 register.
    fn copy(&mut self, d: Reg, a: Reg) -> OpResult {
        if d == a {
            Ok(())
        } else {
            self.put(e::mov(d, a))
        }
    }

    /// `b.ls l` (unsigned lower or same): the stack check only.
    fn jcc_ls(&mut self, l: Label) -> OpResult {
        self.asm
            .a64(e::b_cond(Cond::Ls, 0)?, Form::A64Branch19, Target::Local(l))?;
        Ok(())
    }
}

//! The x86-64 form of the op set. The table ABI is `extern "sysv64"` on every OS (Windows
//! too), so the arguments are rdi, rsi, edx, rcx and the callee-saved registers are rbx, rbp
//! and r12-r15. The native frame record: rbp, r13, r14, r15 pushed, then 8 bytes, so rsp is a
//! multiple of 16 at each call (the Win64 epilogue form: `add rsp`, pops, `ret`). Form T takes
//! the handler arguments `(cx, pc, fp, acc)` in rdi, rsi, rdx, rcx (the `sysv64` ABI of the T0
//! handlers) and leaves with `jmp r11`. The text of both forms is the same on every OS but for 1 bit:
//! on Windows the jump of the leave has REX.W, the form that the unwinder there takes as the end
//! of an epilogue.
//!
//! Win64 unwind of form T: rbp is the frame register of the text. The unwinder never reads the
//! prologue: it takes the codes at each pc behind it, and the record has 1 form there. A pad P is the
//! way in of a resume and has the state of the entry, so it is a function-table entry of its own with
//! the same codes, and the text behind it is a part of the first entry ([`UnwindRow::Pad`]). No call is
//! in a pad: only something that stops the thread at any instruction (a debugger, a sampler) starts a
//! walk there.

use ep9_masm::enc::x64::{
    self as e, Cond, EncError, Insn, Mem, R8, R9, R10, R11, R13, R14, R15, RAX, RBP, RCX, RDI, RDX,
    RSI, RSP, Reg,
};
use ep9_masm::{Arch, Assembler, Form, Label, Target};

use super::{
    Arg, Base, Bit, Cc, F, FOp, LastField, Native, NumberBits, OpError, OpResult, Ops, PolyFacts,
    R, Raw, STUB_RESUME, ShiftOp, SmiField, StubCase, UnwindReg, UnwindRow, count32, small,
    top_run,
};

/// The isolate register.
const CX: Reg = R15;
/// The VM frame pointer.
const FP: Reg = R13;
/// The data register.
const DATA: Reg = R14;
/// Op scratch and the call target: never a template value.
const S0: Reg = R11;
/// Op scratch 2 (the 4th table argument; free between calls).
const S1: Reg = RCX;

/// Code unit S0 of the size `t` in the bytes at `base + at`.
fn view(t: Raw, base: R, at: u32) -> OpResult<e::MemX> {
    Ok(e::MemX {
        base: reg(base),
        index: S0,
        shift: t.log2(),
        disp: disp(i64::from(at))?,
    })
}

impl From<EncError> for OpError {
    fn from(_: EncError) -> OpError {
        OpError::Range
    }
}

const fn reg(r: R) -> Reg {
    match r {
        R::Acc => RAX,
        R::T0 => R10,
        R::T1 => R8,
        R::T2 => R9,
        R::T3 => RSI,
    }
}

const fn xmm(f: F) -> e::Xmm {
    match f {
        F::F0 => e::XMM0,
        F::F1 => e::XMM1,
    }
}

const fn cond(cc: Cc) -> Cond {
    match cc {
        Cc::Eq => Cond::E,
        Cc::Ne => Cond::Ne,
        Cc::Lt => Cond::L,
        Cc::Ge => Cond::Ge,
        Cc::Le => Cond::Le,
        Cc::Gt => Cond::G,
        Cc::Lo => Cond::B,
        Cc::Hs => Cond::Ae,
    }
}

fn disp(d: i64) -> Result<i32, OpError> {
    i32::try_from(d).map_err(|_| OpError::Range)
}

/// `xor edx, edx`, `idiv r11d` ([`S0`]) and `xorps xmm, xmm` of [`F::F0`] and [`F::F1`]: `ep9_masm`
/// has no encoder for them (nor for the jump through memory of [`Ops::tail_site`]). `tests/ops_golden.rs` holds them against `llvm-mc`.
const XOR_EDX_EDX: [u8; 2] = [0x31, 0xd2];
const IDIV_R11D: [u8; 3] = [0x41, 0xf7, 0xfb];
const CLEAR_F0: [u8; 3] = [0x0f, 0x57, 0xc0];
const CLEAR_F1: [u8; 3] = [0x0f, 0x57, 0xc9];
/// The x86-64 op set.
#[derive(Debug)]
pub struct X64 {
    asm: Assembler,
}

impl Default for X64 {
    fn default() -> X64 {
        X64::new()
    }
}

impl X64 {
    /// A new stream.
    pub fn new() -> X64 {
        X64 {
            asm: Assembler::new(Arch::X64),
        }
    }

    fn put(&mut self, i: Insn) {
        self.asm.put(i.as_bytes());
    }

    fn put_r(&mut self, i: Result<Insn, EncError>) -> OpResult {
        self.put(i?);
        Ok(())
    }

    /// `rd = imm` with no 8-byte immediate (T1 text holds no absolute address, H38 R3): a
    /// sign-extended imm32, a zero-extended imm32, one that is rotated, or the high half shifted
    /// up with the low half or-ed in through [`S0`] (`rd` is never [`S0`]).
    fn imm(&mut self, rd: Reg, imm: u64) -> OpResult {
        if let Ok(v) = i32::try_from(imm as i64) {
            self.put(e::mov_ri(rd, v));
        } else if imm <= u64::from(u32::MAX) {
            self.put(e::mov_r32_imm(rd, imm as u32));
        } else if let Some(n) = (1..64).find(|&n| imm.rotate_right(n) <= u64::from(u32::MAX))
            && imm as u32 != 0
        {
            // The Value of a small int32: 10 bytes in place of 20.
            self.put(e::mov_r32_imm(rd, imm.rotate_right(n) as u32));
            self.put_r(e::rol_ri(rd, n as u8))?;
        } else {
            debug_assert!(rd != S0);
            self.put(e::mov_ri(rd, (imm >> 32) as u32 as i32));
            self.put_r(e::shl_ri(rd, 32))?;
            let lo = imm as u32;
            if lo != 0 {
                self.put(e::mov_r32_imm(S0, lo));
                self.put(e::or(rd, S0));
            }
        }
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

    fn jcc_raw(&mut self, c: Cond, l: Label) -> OpResult {
        let i = e::jcc_rel32(c, 0)?;
        let field = i.field().ok_or(OpError::Range)?;
        self.asm
            .x64(i.as_bytes(), field, Form::X64Rel32, Target::Local(l))?;
        Ok(())
    }

    /// `dst = S0 | tag`: the Value of the int32 in the low half of [`S0`] (the high half is 0).
    fn box_int32(&mut self, dst: R, tag: u64) -> OpResult {
        let d = reg(dst);
        if tag as u32 == 0 {
            self.imm(d, tag)?;
            self.put(e::or(d, S0));
        } else {
            // The payload leaves S0 first: `imm` uses S0 for a tag with low bits.
            self.put(e::mov_rr(d, S0));
            self.imm(S1, tag)?;
            self.put(e::or(d, S1));
        }
        Ok(())
    }

    /// `d = a`; nothing when they are 1 register.
    fn copy(&mut self, d: R, a: R) -> OpResult {
        if d != a {
            self.put(e::mov_rr(reg(d), reg(a)));
        }
        Ok(())
    }

    /// `[base + 8 * i + at]` with `S0 = i`, the int32 in `key` (not negative).
    fn elem(&mut self, base: R, key: R, at: u32) -> OpResult<e::MemX> {
        self.put(e::mov_r32(S0, reg(key)));
        Ok(e::MemX {
            base: reg(base),
            index: S0,
            shift: 3,
            disp: disp(i64::from(at))?,
        })
    }

    /// The flags `ne` unless [`S1`] has the `n` ones of the tag at its top.
    fn top_ones(&mut self, n: u8) -> OpResult {
        self.put_r(e::sar_ri(S1, 64 - n))?;
        self.put(e::cmp_r32_ri(S1, -1));
        Ok(())
    }
}

impl Ops for X64 {
    fn asm(&mut self) -> &mut Assembler {
        &mut self.asm
    }

    fn into_asm(self: Box<Self>) -> Assembler {
        self.asm
    }

    fn arch(&self) -> Arch {
        Arch::X64
    }

    fn ld_slot(&mut self, dst: R, slot: i64) -> OpResult {
        let d = disp(slot.checked_mul(8).ok_or(OpError::Range)?)?;
        self.put(e::mov_load(reg(dst), Mem::new(FP, d)));
        Ok(())
    }

    fn st_slot(&mut self, src: R, slot: i64) -> OpResult {
        let d = disp(slot.checked_mul(8).ok_or(OpError::Range)?)?;
        self.put(e::mov_store(Mem::new(FP, d), reg(src)));
        Ok(())
    }

    fn ld(&mut self, dst: R, base: Base, d: i64) -> OpResult {
        self.put(e::mov_load(reg(dst), Mem::new(Self::base(base), disp(d)?)));
        Ok(())
    }

    fn st(&mut self, src: R, base: Base, d: i64) -> OpResult {
        if base == Base::Data {
            return Err(OpError::StoreToData);
        }
        self.put(e::mov_store(Mem::new(Self::base(base), disp(d)?), reg(src)));
        Ok(())
    }

    fn ld_data(&mut self, base: Base, d: i64) -> OpResult {
        self.put(e::mov_load(DATA, Mem::new(Self::base(base), disp(d)?)));
        Ok(())
    }

    fn ld_at(&mut self, dst: R, base: R, off: R) -> OpResult {
        let m = e::MemX {
            base: reg(base),
            index: reg(off),
            shift: 0,
            disp: 0,
        };
        self.put_r(e::mov_load_x(reg(dst), m))
    }

    fn ld_ic(&mut self, dst: R, cell: u32) -> OpResult {
        let i = e::load_disp32(reg(dst), Mem::new(DATA, 0));
        let field = i.field().ok_or(OpError::Range)?;
        self.asm
            .x64(i.as_bytes(), field, Form::X64Disp32, Target::IcCell(cell))?;
        Ok(())
    }

    fn is_cell(&mut self, r: R, not_cell: u64, miss: Label) -> OpResult {
        // A rotation brings the bits of the mask into 1 immediate.
        let turn = (0..64).find(|&n| not_cell.rotate_left(n) <= i32::MAX as u64);
        let turn = turn.ok_or(OpError::Range)?;
        self.put(e::mov_rr(S1, reg(r)));
        self.put_r(e::rol_ri(S1, turn as u8))?;
        self.put(e::test_r32_ri(S1, not_cell.rotate_left(turn) as i32));
        self.jcc(Cc::Ne, miss)
    }

    fn jz32(&mut self, r: R, l: Label) -> OpResult {
        self.put(e::test_r32(reg(r), reg(r)));
        self.jcc(Cc::Eq, l)
    }

    fn smi_field(&mut self, off: R, h: R, f: SmiField, in_object: Label, other: Label) -> OpResult {
        debug_assert!(off != h);
        self.put(e::mov_r32(S0, reg(h)));
        self.put(e::and_r32_ri(S0, small(u64::from(f.kind_mask))?));
        self.put(e::mov_r32(reg(off), reg(h)));
        self.put_r(e::shr_r32_ri(reg(off), count32(f.shift)? as u8))?;
        self.put(e::cmp_r32_ri(S0, small(u64::from(f.in_object))?));
        self.jcc(Cc::Eq, in_object)?;
        self.put(e::cmp_r32_ri(S0, small(u64::from(f.out_of_line))?));
        self.jcc(Cc::Ne, other)
    }

    fn mov(&mut self, dst: R, src: R) -> OpResult {
        self.put(e::mov_rr(reg(dst), reg(src)));
        Ok(())
    }

    fn mov_fp(&mut self, dst: R) -> OpResult {
        self.put(e::mov_rr(reg(dst), FP));
        Ok(())
    }

    fn mov_imm(&mut self, dst: R, imm: u64) -> OpResult {
        self.imm(reg(dst), imm)
    }

    fn untag_native(&mut self, word: Native, offset: u64) -> OpResult {
        let r = match word {
            Native::At(r) => reg(r),
            Native::ToFp(r) => {
                self.set_fp(r)?;
                FP
            }
            Native::Info(disp) => {
                self.ld(R::T2, Base::Fp, i64::from(disp))?;
                reg(R::T2)
            }
        };
        if offset.is_power_of_two() {
            return self.put_r(e::btc_ri(r, offset.trailing_zeros() as u8));
        }
        self.imm(S1, offset)?;
        self.put(e::xor(r, S1));
        Ok(())
    }

    fn add_imm(&mut self, r: R, imm: u32) -> OpResult {
        if let Ok(v) = i32::try_from(imm) {
            self.put(e::add_ri(reg(r), v));
        } else {
            self.imm(S1, u64::from(imm))?;
            self.put(e::add(reg(r), S1));
        }
        Ok(())
    }

    fn is_int32(&mut self, r: R, tag: u64, miss: Label) -> OpResult {
        if let Some(n) = top_run(tag) {
            self.put(e::mov_rr(S1, reg(r)));
            self.top_ones(n)?;
            return self.jcc(Cc::Ne, miss);
        }
        self.imm(S1, tag)?;
        self.put(e::cmp(reg(r), S1));
        self.jcc(Cc::Lo, miss)
    }

    fn add32_ovf(&mut self, dst: R, a: R, b: R, tag: u64, miss: Label) -> OpResult {
        self.put(e::mov_r32(S0, reg(a)));
        self.put(e::add_r32(S0, reg(b)));
        self.jcc_raw(Cond::O, miss)?;
        self.box_int32(dst, tag)
    }

    fn add32_imm_ovf(&mut self, dst: R, a: R, imm: i32, tag: u64, miss: Label) -> OpResult {
        self.put(e::mov_r32(S0, reg(a)));
        self.put(e::add_r32_ri(S0, imm));
        self.jcc_raw(Cond::O, miss)?;
        self.box_int32(dst, tag)
    }

    fn sub32_ovf(&mut self, dst: R, a: R, b: R, tag: u64, miss: Label) -> OpResult {
        self.put(e::mov_r32(S0, reg(a)));
        self.put(e::sub_r32(S0, reg(b)));
        self.jcc_raw(Cond::O, miss)?;
        self.box_int32(dst, tag)
    }

    fn bit32(&mut self, op: Bit, dst: R, a: R, b: R, _: u64) -> OpResult {
        // The 3 operations commute: `dst` may be either operand.
        let (a, b) = if dst == b { (b, a) } else { (a, b) };
        self.copy(dst, a)?;
        let (d, b) = (reg(dst), reg(b));
        match op {
            // The tag of both operands is the tag of the result.
            Bit::And => self.put(e::and(d, b)),
            Bit::Or => self.put(e::or(d, b)),
            // Without the tag of `b`, the tag of `a` stays.
            Bit::Xor => {
                self.put(e::mov_r32(S0, b));
                self.put(e::xor(d, S0));
            }
        }
        Ok(())
    }

    fn bit32_imm(&mut self, op: Bit, dst: R, a: R, imm: i32, _: u64) -> OpResult {
        self.copy(dst, a)?;
        let d = reg(dst);
        match op {
            Bit::Or | Bit::Xor if imm == 0 => {}
            Bit::And if imm == -1 => {}
            // The immediate is sign-extended: a negative one keeps the tag. For the others,
            // `x & imm = x ^ (x & !imm)` in the low half.
            Bit::And if imm < 0 => self.put(e::and_ri(d, imm)),
            Bit::And => {
                self.put(e::mov_r32(S0, d));
                self.put(e::and_r32_ri(S0, !imm));
                self.put(e::xor(d, S0));
            }
            Bit::Or if imm > 0 => self.put(e::or_ri(d, imm)),
            Bit::Xor if imm > 0 => self.put(e::xor_ri(d, imm)),
            Bit::Or | Bit::Xor => {
                self.put(e::mov_r32_imm(S1, imm as u32));
                self.put(if op == Bit::Or {
                    e::or(d, S1)
                } else {
                    e::xor(d, S1)
                });
            }
        }
        Ok(())
    }

    fn shl32_imm(&mut self, dst: R, a: R, n: u32, tag: u64) -> OpResult {
        let n = count32(n)?;
        if n == 0 {
            return self.copy(dst, a);
        }
        self.put(e::mov_r32(S0, reg(a)));
        self.put_r(e::shl_r32_ri(S0, n as u8))?;
        self.box_int32(dst, tag)
    }

    fn sar32_imm(&mut self, dst: R, a: R, n: u32, tag: u64) -> OpResult {
        let n = count32(n)?;
        if n == 0 {
            return self.copy(dst, a);
        }
        self.put(e::mov_r32(S0, reg(a)));
        self.put_r(e::sar_r32_ri(S0, n as u8))?;
        self.box_int32(dst, tag)
    }

    fn shr32_imm(&mut self, dst: R, a: R, n: u32, tag: u64, miss: Label) -> OpResult {
        let n = count32(n)?;
        if n == 0 {
            self.put(e::test_r32(reg(a), reg(a)));
            self.jcc_raw(Cond::S, miss)?;
            return self.copy(dst, a);
        }
        self.put(e::mov_r32(S0, reg(a)));
        self.put_r(e::shr_r32_ri(S0, n as u8))?;
        self.box_int32(dst, tag)
    }

    fn cmp32(&mut self, a: R, b: R) -> OpResult {
        self.put(e::cmp_r32(reg(a), reg(b)));
        Ok(())
    }

    fn cmp(&mut self, a: R, b: R) -> OpResult {
        self.put(e::cmp(reg(a), reg(b)));
        Ok(())
    }

    fn cmp_imm(&mut self, a: R, imm: u64) -> OpResult {
        if let Ok(v) = i32::try_from(imm as i64) {
            self.put(e::cmp_ri(reg(a), v));
        } else {
            self.imm(S1, imm)?;
            self.put(e::cmp(reg(a), S1));
        }
        Ok(())
    }

    fn set_bool(&mut self, dst: R, cc: Cc, t: u64, f: u64) -> OpResult {
        // `mov r, imm32` keeps the flags. Both values must be imm32 forms (no `or`).
        let (t, f) = (
            i32::try_from(t as i64).map_err(|_| OpError::Range)?,
            i32::try_from(f as i64).map_err(|_| OpError::Range)?,
        );
        let done = self.asm.new_label();
        self.put(e::mov_ri(reg(dst), t));
        self.jcc(cc, done)?;
        self.put(e::mov_ri(reg(dst), f));
        self.bind(done)
    }

    fn mov_keep(&mut self, dst: R, imm: u64) -> OpResult {
        // `mov r, imm32` keeps the flags.
        self.put(e::mov_ri(reg(dst), small(imm)?));
        Ok(())
    }

    fn jmp(&mut self, l: Label) -> OpResult {
        let i = e::jmp_rel32(0)?;
        let field = i.field().ok_or(OpError::Range)?;
        self.asm
            .x64(i.as_bytes(), field, Form::X64Rel32, Target::Local(l))?;
        Ok(())
    }

    fn jcc(&mut self, cc: Cc, l: Label) -> OpResult {
        self.jcc_raw(cond(cc), l)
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
            Arg::R(r) => self.put(e::mov_rr(RCX, reg(r))),
            Arg::Imm(v) => self.imm(RCX, v)?,
        }
        self.put(e::mov_rr(RDI, CX));
        self.put(e::mov_rr(RSI, FP));
        self.put(e::mov_r32_imm(RDX, off));
        let i = e::load_disp32(S0, Mem::new(CX, 0));
        let field = i.field().ok_or(OpError::Range)?;
        self.asm
            .x64(i.as_bytes(), field, Form::X64Disp32, Target::Runtime(entry))?;
        self.put(e::call_r(S0));
        Ok(self.asm.offset())
    }

    fn budget_dec(&mut self, budget: u32, poll: Label) -> OpResult {
        let m = Mem::new(CX, disp(i64::from(budget))?);
        self.put(e::mov_load(S0, m));
        self.put(e::sub_ri(S0, 1));
        // `mov` keeps the flags of the `sub`.
        self.put(e::mov_store(m, S0));
        self.jcc(Cc::Le, poll)
    }

    fn add_counter(&mut self, off: u32) -> OpResult {
        let m = Mem::new(CX, disp(i64::from(off))?);
        self.put(e::mov_load(S0, m));
        self.put(e::add_ri(S0, 1));
        self.put(e::mov_store(m, S0));
        Ok(())
    }

    fn native_stack_check(&mut self, limit: u32, overflow: Label) -> OpResult {
        self.put(e::mov_load(S0, Mem::new(CX, disp(i64::from(limit))?)));
        self.put(e::cmp(RSP, S0));
        self.jcc_raw(Cond::Be, overflow)
    }

    fn enter_record(&mut self) -> OpResult<Vec<UnwindRow>> {
        let rows = self.push_record(false)?;
        self.put(e::mov_rr(CX, RDI));
        self.put(e::mov_rr(FP, RSI));
        Ok(rows)
    }

    fn leave_record(&mut self) -> OpResult<Vec<UnwindRow>> {
        let mut rows = self.pop_record();
        self.put(e::ret());
        rows.push(UnwindRow::RestoreState {
            at: self.asm.offset(),
        });
        Ok(rows)
    }

    fn resume_point(&mut self, pad: Label, _: Option<u32>) -> OpResult {
        // The marker, and a `nop` of 5 bytes in the place of the call of a site.
        self.put(e::sti());
        self.bind(pad)?;
        self.asm.put(&[0x0f, 0x1f, 0x44, 0x00, 0x00]);
        Ok(())
    }

    fn addr(&mut self, dst: R, l: Label) -> OpResult {
        let i = e::lea_rip(reg(dst), 0);
        let field = i.field().ok_or(OpError::Range)?;
        self.asm
            .x64(i.as_bytes(), field, Form::X64Rel32, Target::Local(l))?;
        Ok(())
    }

    fn pad_jc(&mut self) -> OpResult {
        self.put(e::endbr64());
        Ok(())
    }

    fn enter_record_t(&mut self) -> OpResult<Vec<UnwindRow>> {
        let rows = self.push_record(true)?;
        self.put(e::mov_rr(CX, RDI));
        self.put(e::mov_rr(FP, RDX));
        self.put(e::mov_rr(RAX, RCX));
        Ok(rows)
    }

    fn leave_t(&mut self, pc: R, fp: R, table: u32, _: u32) -> OpResult<Vec<UnwindRow>> {
        debug_assert!(pc != R::Acc && fp != R::Acc && pc != fp);
        // The arguments (cx, pc, fp, acc).
        self.put(e::mov_rr(RCX, RAX));
        self.put(e::mov_rr(RSI, reg(pc)));
        self.put(e::mov_rr(RDX, reg(fp)));
        self.put(e::mov_rr(RDI, CX));
        // r11 = [cx + table + 8 * byte at pc].
        self.put(e::movzx_load8(S0, Mem::new(RSI, 0)));
        self.put_r(e::shl_ri(S0, 3))?;
        self.put(e::add(S0, RDI));
        self.put(e::mov_load(S0, Mem::new(S0, disp(i64::from(table))?)));
        let mut rows = self.pop_record();
        // The module doc: 1 bit more on Windows. Only here: a register jump with REX.W elsewhere
        // would tell the unwinder that the record is gone.
        self.put(if cfg!(windows) {
            e::jmp_r_w(S0)
        } else {
            e::jmp_r(S0)
        });
        rows.push(UnwindRow::RestoreState {
            at: self.asm.offset(),
        });
        Ok(rows)
    }

    fn is_kind(&mut self, r: R, off: u32, kind: u8, miss: Label) -> OpResult {
        let m = Mem::new(reg(r), disp(i64::from(off))?);
        self.put(e::movzx_load8(S0, m));
        self.put(e::cmp_ri(S0, i32::from(kind)));
        self.jcc(Cc::Ne, miss)
    }

    fn ld_elem(&mut self, dst: R, base: R, key: R, at: u32) -> OpResult {
        let m = self.elem(base, key, at)?;
        self.put_r(e::mov_load_x(reg(dst), m))
    }

    fn st_elem(&mut self, src: R, base: R, key: R, at: u32) -> OpResult {
        let m = self.elem(base, key, at)?;
        self.put_r(e::mov_store_x(m, reg(src)))
    }

    fn jz_bit(&mut self, r: R, bit: u32, l: Label) -> OpResult {
        let mask = 1i32.checked_shl(bit).filter(|&m| m > 0);
        self.put(e::test_r32_ri(reg(r), mask.ok_or(OpError::Range)?));
        self.jcc(Cc::Eq, l)
    }

    fn num_to_f(&mut self, dst: F, r: R, offset: u64, miss: Label) -> OpResult {
        // `S1 = -offset`: the sum is the bits of a double, and it has a carry for each number.
        self.imm(S1, offset.wrapping_neg())?;
        self.put(e::mov_rr(S0, reg(r)));
        self.put(e::add(S0, S1));
        self.jcc_raw(Cond::Ae, miss)?;
        self.put(e::movq_xr(xmm(dst), S0));
        self.put(e::cmp(reg(r), S1));
        let done = self.asm.new_label();
        self.jcc_raw(Cond::B, done)?;
        self.put(e::cvtsi2sd(xmm(dst), reg(r)));
        self.bind(done)
    }

    fn raw_to_f(&mut self, dst: F, r: R) -> OpResult {
        self.put(e::movq_xr(xmm(dst), reg(r)));
        Ok(())
    }

    fn f_to_raw(&mut self, dst: R, f: F, nan: u64) -> OpResult {
        let done = self.asm.new_label();
        self.put(e::movq_rx(reg(dst), xmm(f)));
        self.put(e::ucomisd(xmm(f), xmm(f)));
        self.jcc_raw(Cond::Np, done)?;
        self.imm(reg(dst), nan)?;
        self.bind(done)
    }

    fn f_op(&mut self, op: FOp, a: F, b: F) -> OpResult {
        let i = match op {
            FOp::Add => e::addsd,
            FOp::Sub => e::subsd,
            FOp::Mul => e::mulsd,
            FOp::Div => e::divsd,
        };
        self.put(i(xmm(a), xmm(b)));
        Ok(())
    }

    fn box_f(&mut self, dst: R, f: F, n: NumberBits, done: Label) -> OpResult {
        let (int, nan) = (self.asm.new_label(), self.asm.new_label());
        // The int32 of a trunc that converts back to the same bits is the number (a trunc out
        // of int32 gives 0x80000000).
        self.put(e::cvttsd2si(S0, xmm(f)));
        self.put(e::cvtsi2sd(e::XMM2, S0));
        self.put(e::movq_rx(S1, e::XMM2));
        self.put(e::movq_rx(reg(dst), xmm(f)));
        self.put(e::cmp(reg(dst), S1));
        self.jcc(Cc::Eq, int)?;
        self.put(e::ucomisd(xmm(f), xmm(f)));
        self.jcc_raw(Cond::P, nan)?;
        self.imm(S1, n.offset)?;
        self.put(e::add(reg(dst), S1));
        self.jmp(done)?;
        self.bind(int)?;
        self.box_int32(dst, n.tag)?;
        self.jmp(done)?;
        self.bind(nan)?;
        self.imm(reg(dst), n.nan)?;
        self.jmp(done)
    }

    fn f_jcc(&mut self, cc: Cc, a: F, b: F, yes: Label) -> OpResult {
        // `ucomisd` sets ZF, PF and CF for a NaN, so `a` and `ae` are false for it.
        let (a, b) = (xmm(a), xmm(b));
        let (x, y, cond) = match cc {
            Cc::Lt => (b, a, Cond::A),
            Cc::Le => (b, a, Cond::Ae),
            Cc::Gt => (a, b, Cond::A),
            Cc::Ge => (a, b, Cond::Ae),
            Cc::Eq => {
                let no = self.asm.new_label();
                self.put(e::ucomisd(a, b));
                self.jcc_raw(Cond::P, no)?;
                self.jcc_raw(Cond::E, yes)?;
                return self.bind(no);
            }
            _ => return Err(OpError::Range),
        };
        self.put(e::ucomisd(x, y));
        self.jcc_raw(cond, yes)
    }

    fn mul32(&mut self, dst: R, a: R, b: R, tag: u64, miss: Label) -> OpResult {
        let ok = self.asm.new_label();
        self.put(e::mov_rr(S0, reg(a)));
        self.put(e::imul_r32(S0, reg(b)));
        self.jcc_raw(Cond::O, miss)?;
        self.put(e::test(S0, S0));
        self.jcc(Cc::Ne, ok)?;
        // A product 0 with a negative factor is -0: the sign is bit 31 of the factors.
        self.put(e::mov_rr(S1, reg(a)));
        self.put(e::or(S1, reg(b)));
        self.put_r(e::shl_ri(S1, 32))?;
        self.jcc_raw(Cond::S, miss)?;
        self.bind(ok)?;
        self.box_int32(dst, tag)
    }

    fn rem32(&mut self, dst: R, a: R, b: R, tag: u64) -> OpResult {
        // The dividend is in edx:eax, and eax is the accumulator.
        debug_assert!(dst == R::Acc);
        self.put(e::mov_r32(S0, reg(b)));
        if a != R::Acc {
            self.put(e::mov_r32(RAX, reg(a)));
        }
        self.asm.put(&XOR_EDX_EDX);
        self.asm.put(&IDIV_R11D);
        self.put(e::mov_r32(S0, RDX));
        self.box_int32(dst, tag)
    }

    fn div32(&mut self, dst: R, a: R, b: R, tag: u64, over: Label) -> OpResult {
        let int = self.asm.new_label();
        // The conversion keeps the upper half of its register. Without the 2 clears it waits for the
        // value that was there, the last quotient, so divisions would run one after the other.
        for (f, r, clear) in [(F::F0, a, CLEAR_F0), (F::F1, b, CLEAR_F1)] {
            self.asm.put(&clear);
            self.int_to_f(f, r, false)?;
        }
        self.f_op(FOp::Div, F::F0, F::F1)?;
        // `i32::MIN` for a quotient outside int32; unordered for a NaN.
        self.put(e::cvttsd2si(S0, xmm(F::F0)));
        self.put(e::cvtsi2sd(e::XMM2, S0));
        self.put(e::ucomisd(xmm(F::F0), e::XMM2));
        self.jcc_raw(Cond::P, over)?;
        self.jcc_raw(Cond::Ne, over)?;
        // 0 or -0: only 0 has the bits 0.
        self.put(e::test_r32(S0, S0));
        self.jcc_raw(Cond::Ne, int)?;
        self.put(e::movq_rx(S1, xmm(F::F0)));
        self.put(e::test(S1, S1));
        self.jcc_raw(Cond::Ne, over)?;
        self.bind(int)?;
        self.box_int32(dst, tag)
    }

    fn int_to_f(&mut self, dst: F, r: R, unsigned: bool) -> OpResult {
        if unsigned {
            self.put(e::mov_r32(S0, reg(r)));
            self.put(e::cvtsi2sd64(xmm(dst), S0));
        } else {
            self.put(e::cvtsi2sd(xmm(dst), reg(r)));
        }
        Ok(())
    }

    fn budget_loop(&mut self, budget: u32, head: Label, poll: Label) -> OpResult {
        let m = Mem::new(CX, disp(i64::from(budget))?);
        self.put(e::sub_m_ri8(m, 1));
        self.jcc(Cc::Gt, head)?;
        self.jmp(poll)
    }

    fn pair_to_f(&mut self, a: R, b: R, offset: u64, miss: Label) -> OpResult {
        // As `num_to_f`, with 1 constant for both.
        self.imm(S1, offset.wrapping_neg())?;
        for (dst, r) in [(F::F0, a), (F::F1, b)] {
            let done = self.asm.new_label();
            self.put(e::mov_rr(S0, reg(r)));
            self.put(e::add(S0, S1));
            self.jcc_raw(Cond::Ae, miss)?;
            self.put(e::movq_xr(xmm(dst), S0));
            self.put(e::cmp(reg(r), S1));
            self.jcc_raw(Cond::B, done)?;
            self.put(e::cvtsi2sd(xmm(dst), reg(r)));
            self.bind(done)?;
        }
        Ok(())
    }

    fn box_wide(&mut self, dst: R, f: F, offset: u64) -> OpResult {
        self.imm(S1, offset)?;
        self.put(e::movq_rx(reg(dst), xmm(f)));
        self.put(e::add(reg(dst), S1));
        Ok(())
    }

    fn box_num(&mut self, dst: R, f: F, n: NumberBits, done: Label) -> OpResult {
        let [int, zero, double, nan] = [0; 4].map(|_| self.asm.new_label());
        // As `box_f`, with the compare of the doubles: unordered for a NaN, equal for -0 and 0.
        self.put(e::cvttsd2si(S0, xmm(f)));
        self.put(e::cvtsi2sd(e::XMM2, S0));
        self.put(e::ucomisd(xmm(f), e::XMM2));
        self.jcc_raw(Cond::P, nan)?;
        self.jcc_raw(Cond::E, zero)?;
        self.bind(double)?;
        self.box_wide(dst, f, n.offset)?;
        self.jmp(done)?;
        // 0 or -0: only 0 has the bits 0.
        self.bind(zero)?;
        self.put(e::test_r32(S0, S0));
        self.jcc_raw(Cond::Ne, int)?;
        self.put(e::movq_rx(S1, xmm(f)));
        self.put(e::test(S1, S1));
        self.jcc_raw(Cond::Ne, double)?;
        self.bind(int)?;
        self.box_int32(dst, n.tag)?;
        self.jmp(done)?;
        self.bind(nan)?;
        self.imm(reg(dst), n.nan)?;
        self.jmp(done)
    }

    fn is_int32_pair(&mut self, a: R, b: R, tag: u64, miss: Label) -> OpResult {
        if let Some(n) = top_run(tag) {
            self.put(e::mov_rr(S1, reg(a)));
            self.put(e::and(S1, reg(b)));
            self.top_ones(n)?;
            return self.jcc(Cc::Ne, miss);
        }
        self.is_int32(a, tag, miss)?;
        self.is_int32(b, tag, miss)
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
        // `off` = the byte offset.
        if let Some(n) = top_run(tag) {
            // The tag at the bottom, the kind above it, then the offset: 1 test for both.
            let low = |kind: u32| small((u64::from(kind) << n) | ((1 << n) - 1));
            self.put(e::mov_rr(reg(off), reg(h)));
            self.put_r(e::rol_ri(reg(off), n))?;
            self.put(e::xor_ri(reg(off), low(kind)?));
            self.put(e::test_r32_ri(reg(off), low(f.kind_mask)?));
            self.jcc(Cc::Ne, other)?;
            return self.put_r(e::shr_ri(reg(off), n + count32(f.shift)? as u8));
        }
        self.is_int32(h, tag, other)?;
        self.put(e::mov_r32(reg(off), reg(h)));
        self.put(e::mov_rr(S0, reg(off)));
        self.put(e::and_ri(S0, small(u64::from(f.kind_mask))?));
        self.put(e::cmp_ri(S0, small(u64::from(kind))?));
        self.jcc(Cc::Ne, other)?;
        self.put_r(e::shr_ri(reg(off), count32(f.shift)? as u8))
    }

    fn ld_off(&mut self, dst: R, base: R, off: R, _: SmiField, at: u32) -> OpResult {
        let m = e::MemX {
            base: reg(base),
            index: reg(off),
            shift: 0,
            disp: small(u64::from(at))?,
        };
        self.put_r(e::mov_load_x(reg(dst), m))
    }

    fn cmp32_imm(&mut self, a: R, imm: u32) -> OpResult {
        self.put(e::cmp_r32_ri(reg(a), imm as i32));
        Ok(())
    }

    fn jz(&mut self, r: R, l: Label) -> OpResult {
        self.put(e::test(reg(r), reg(r)));
        self.jcc(Cc::Eq, l)
    }

    fn jnz(&mut self, r: R, l: Label) -> OpResult {
        self.put(e::test(reg(r), reg(r)));
        self.jcc(Cc::Ne, l)
    }

    fn set_off(&mut self, off: u32) -> OpResult {
        self.put(e::mov_r32_imm(RDX, off));
        Ok(())
    }

    fn call_rt_off(&mut self, entry: u32, arg: Arg) -> OpResult<u32> {
        match arg {
            Arg::None => {}
            Arg::R(r) => self.put(e::mov_rr(RCX, reg(r))),
            Arg::Imm(v) => self.imm(RCX, v)?,
        }
        self.put(e::mov_rr(RDI, CX));
        self.put(e::mov_rr(RSI, FP));
        let i = e::load_disp32(S0, Mem::new(CX, 0));
        let field = i.field().ok_or(OpError::Range)?;
        self.asm
            .x64(i.as_bytes(), field, Form::X64Disp32, Target::Runtime(entry))?;
        self.put(e::call_r(S0));
        Ok(self.asm.offset())
    }

    fn is_no_number(&mut self, r: R, offset: u64, l: Label) -> OpResult {
        debug_assert!(offset.is_power_of_two());
        self.put(e::mov_rr(S0, reg(r)));
        self.put_r(e::shr_ri(S0, offset.trailing_zeros() as u8))?;
        self.jcc(Cc::Ne, l)
    }

    fn kind_in(&mut self, h: R, set: R, miss: Label) -> OpResult {
        // The carry is the bit: no carry is "above or equal".
        self.put(e::bt_r32(reg(set), reg(h)));
        self.jcc(Cc::Hs, miss)
    }

    fn barrier(&mut self, host: R, heap: u32, gc_state: u32, miss: Label) -> OpResult {
        self.put(e::mov_load(S0, Mem::new(CX, small(u64::from(heap))?)));
        self.put(e::movzx_load8(S0, Mem::new(S0, 0)));
        self.put(e::movzx_load8(
            S1,
            Mem::new(reg(host), small(u64::from(gc_state))?),
        ));
        self.put(e::cmp_r32(S0, S1));
        self.jcc(Cc::Hs, miss)
    }

    fn st_field(&mut self, src: R, base: R, h: R, f: SmiField, at: u32) -> OpResult {
        self.put(e::mov_r32(S0, reg(h)));
        self.put_r(e::shr_r32_ri(S0, f.shift as u8))?;
        let m = e::MemX {
            base: reg(base),
            index: S0,
            shift: 0,
            disp: small(u64::from(at))?,
        };
        self.put_r(e::mov_store_x(m, reg(src)))
    }

    fn poly_case(&mut self, cell: R, id: R, p: PolyFacts, miss: Label) -> OpResult {
        let (t, next, hit) = (reg(cell), self.asm.new_label(), self.asm.new_label());
        let at = |n: u32| small(u64::from(n));
        self.put(e::lea(S1, Mem::new(t, at(p.count * p.size)?)));
        self.bind(next)?;
        self.put(e::mov_load32(S0, Mem::new(t, at(p.cases)?)));
        self.put(e::add_ri(t, at(p.size)?));
        self.put(e::cmp_r32(S0, reg(id)));
        self.jcc(Cc::Eq, hit)?;
        self.put(e::cmp(t, S1));
        self.jcc(Cc::Ne, next)?;
        self.jmp(miss)?;
        self.bind(hit)?;
        // The case before the pointer.
        let back = at(p.cases + p.handler)? - at(p.size)?;
        self.put(e::mov_load(t, Mem::new(t, back)));
        Ok(())
    }

    fn is_string(&mut self, r: R, off: u32, last: u8, miss: Label) -> OpResult {
        let m = Mem::new(reg(r), disp(i64::from(off))?);
        self.put(e::movzx_load8(S0, m));
        self.put(e::sub_ri(S0, 1));
        self.put(e::cmp_ri(S0, i32::from(last)));
        self.jcc(Cc::Hs, miss)
    }

    fn ld_len(&mut self, dst: R, base: R, off: u32, tag: u64) -> OpResult {
        let m = Mem::new(reg(base), disp(i64::from(off))?);
        self.put(e::mov_load32(S0, m));
        self.box_int32(dst, tag)
    }

    fn kind_outside(&mut self, r: R, off: u32, first: u8, last: u8, l: Label) -> OpResult {
        if first > last {
            return Err(OpError::Range);
        }
        let m = Mem::new(reg(r), disp(i64::from(off))?);
        let span = i32::from(last) - i32::from(first) + 1;
        self.put(e::movzx_load8(S0, m));
        if first != 0 {
            self.put(e::sub_ri(S0, i32::from(first)));
        }
        self.put(e::cmp_ri(S0, span));
        self.jcc(Cc::Hs, l)
    }

    fn set_fp(&mut self, src: R) -> OpResult {
        self.put(e::mov_rr(FP, reg(src)));
        Ok(())
    }

    fn jmp_at(&mut self, r: R, disp: u32) -> OpResult {
        if disp > 4095 {
            return Err(OpError::Range); // the limit of the aarch64 form
        }
        self.put(e::lea(S0, Mem::new(reg(r), disp as i32)));
        self.put(e::jmp_r(S0));
        Ok(())
    }

    fn direct_entry_off(&self, limit: u32) -> u32 {
        // The pad 4, the record 14, the arguments 9, the stack check 12 bytes and the
        // displacement of the limit, the info 4 + 5, undefined 7 bytes.
        let disp = match limit {
            0 => 0,
            1..=127 => 1,
            _ => 4,
        };
        4 + 14 + 9 + 12 + disp + 9 + 7
    }

    fn site_mark(&self) -> u32 {
        // The marker 1, the call 5 bytes.
        1 + 5
    }

    fn near_call(&mut self, l: Label) -> OpResult {
        // On unix, DWARF CFI has rbp as its CFA base, so the return address below rsp changes none
        // of the saved-register offsets. On Windows x64, local routines get an `UnwindRow::Leaf`
        // gap and shared routines live in an unregistered leaf slab, so the Win64 leaf rule pops
        // this return address before unwinding the enclosing frame (restoring r13 to r15 too).
        let i = e::call_rel32(0)?;
        let field = i.field().ok_or(OpError::Range)?;
        let target = match super::stub_label_id(l) {
            Some(id) => Target::Stub(id),
            None => Target::Local(l),
        };
        self.asm.x64(i.as_bytes(), field, Form::X64Rel32, target)?;
        Ok(())
    }

    fn near_pad(&mut self) -> OpResult {
        Ok(())
    }

    fn near_ret(&mut self, hit: bool) -> OpResult {
        // The frame pointer is never 0.
        self.put(if hit {
            e::cmp_r32(RAX, RAX)
        } else {
            e::test(FP, FP)
        });
        self.put(e::ret());
        Ok(())
    }

    fn st32(&mut self, src: R, base: R) -> OpResult {
        let i = e::mov_store(Mem::new(reg(base), 0), reg(src));
        let n = i.as_bytes().len();
        let mut b = [0; 15];
        b[..n].copy_from_slice(i.as_bytes());
        // The same instruction without REX.W stores 32 bits.
        debug_assert!(b[0] & 0xf8 == 0x48 && b[1] == 0x89);
        b[0] &= !8;
        self.asm.put(&b[..n]);
        Ok(())
    }

    fn shape_of(&mut self, dst: R, object: R, cage: u64) -> OpResult {
        debug_assert!(dst != object);
        // The id has 32 bits, so it stays inside the cage.
        if !cage.is_power_of_two() || cage < 1 << 32 {
            return Err(OpError::Range);
        }
        let low = cage.trailing_zeros() as u8;
        self.put(e::mov_rr(S0, reg(object)));
        self.put_r(e::shr_ri(S0, low))?;
        self.put_r(e::shl_ri(S0, low))?;
        self.put(e::mov_load32(reg(dst), Mem::new(reg(object), 0)));
        self.put(e::or(reg(dst), S0));
        Ok(())
    }

    fn rep_in(&mut self, shape: R, set: R, d: LastField, miss: Label) -> OpResult {
        let at = |n: u32| small(u64::from(n));
        self.put(e::mov_load32(S0, Mem::new(reg(shape), at(d.counts)?)));
        self.put(e::and_r32_ri(S0, at(d.count_mask)?));
        self.put_r(e::shl_ri(S0, d.entry_shift as u8))?;
        self.put(e::mov_load(S1, Mem::new(reg(shape), at(d.descriptors)?)));
        let details = e::MemX {
            base: S1,
            index: S0,
            shift: 0,
            disp: at(d.last)?,
        };
        self.put_r(e::mov_load_x(S0, details))?;
        self.put_r(e::shr_r32_ri(S0, d.rep_shift as u8))?;
        self.put(e::and_r32_ri(S0, 7));
        self.put(e::or_ri(S0, at(d.set_shift)?));
        // The carry is the bit: no carry is "above or equal".
        self.put(e::bt_r32(reg(set), S0));
        self.jcc(Cc::Hs, miss)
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
        let m = Mem::new(reg(slots), small(u64::from(capacity))?);
        self.put(e::mov_load32(S0, m));
        self.put_r(e::shl_r32_ri(S0, 3))?;
        self.put(e::add_r32_ri(S0, small(u64::from(data))?));
        self.put(e::mov_r32(S1, reg(h)));
        self.put_r(e::shr_r32_ri(S1, f.shift as u8))?;
        self.put(e::cmp_r32(S1, S0));
        self.jcc(Cc::Hs, miss)
    }

    fn stub_case(&mut self, h: R, id: R, name: R, s: StubCase, miss: Label) -> OpResult {
        let (t, id, n) = (reg(h), reg(id), reg(name));
        // `ep9_vm` `stub_cache::index_lean`.
        for (d, r) in [(S0, id), (S1, n)] {
            self.put(e::mov_r32(d, r));
            self.put_r(e::shr_r32_ri(d, s.entries_log2 as u8))?;
            self.put(e::xor(d, r));
            self.put_r(e::shr_r32_ri(d, 3))?;
        }
        self.put(e::add_r32(S0, S1));
        self.put(e::and_r32_ri(S0, small((1 << s.entries_log2) - 1)?));
        self.put_r(e::shl_r32_ri(S0, s.entry_log2 as u8))?;
        self.put(e::mov_load(t, Mem::new(CX, disp(i64::from(s.table))?)));
        self.put(e::add(t, S0));
        self.put(e::cmp_load(n, Mem::new(t, 8)));
        self.jcc(Cc::Ne, miss)?;
        self.put(e::cmp_r32_load(id, Mem::new(t, 0)));
        self.jcc(Cc::Ne, miss)?;
        self.put(e::cmp_m32_ri(Mem::new(t, 4), small(u64::from(s.op))?));
        self.jcc(Cc::Ne, miss)?;
        self.put(e::mov_load(t, Mem::new(t, 16)));
        Ok(())
    }

    fn stub_victim(&mut self, h: R, id: R, name: R, s: StubCase, miss: Label) -> OpResult {
        let (t, id, n) = (reg(h), reg(id), reg(name));
        let at = |off: i64| disp(i64::from(s.victim) + off);
        // The key: the operation over the ShapeId.
        self.put_r(e::shl_ri(t, 32))?;
        self.put(e::mov_r32(id, id));
        self.put(e::or(id, t));
        // `ep9_vm` `stub_cache::victim_index`. The rotate is a shift in 64 bits and the xor of the
        // 2 halves; the index has no bit above the low half.
        for (d, r) in [(S0, id), (S1, n)] {
            self.put(e::mov_r32(d, r));
            self.put_r(e::shr_r32_ri(d, 3))?;
        }
        self.put_r(e::shl_ri(S1, 11))?;
        self.put(e::xor(S0, S1));
        self.put(e::mov_rr(S1, S0));
        self.put_r(e::shr_ri(S1, 32))?;
        self.put(e::xor(S0, S1));
        self.put(e::mov_rr(S1, S0));
        self.put(e::mov_rr(t, S0));
        self.put_r(e::shr_ri(S1, s.victim_log2 as u8))?;
        self.put_r(e::shr_ri(t, 2 * s.victim_log2 as u8))?;
        self.put(e::xor(S0, S1));
        self.put(e::xor(S0, t));
        self.put(e::and_r32_ri(S0, small((1 << s.victim_log2) - 1)?));
        self.put_r(e::shl_r32_ri(S0, s.entry_log2 as u8))?;
        self.put(e::mov_load(t, Mem::new(CX, disp(i64::from(s.table))?)));
        self.put(e::add(t, S0));
        self.put(e::cmp_load(n, Mem::new(t, at(8)?)));
        self.jcc(Cc::Ne, miss)?;
        self.put(e::cmp_load(id, Mem::new(t, at(0)?)));
        self.jcc(Cc::Ne, miss)?;
        self.put(e::mov_load(t, Mem::new(t, at(16)?)));
        Ok(())
    }

    fn tst32_imm(&mut self, a: R, imm: i32) -> OpResult {
        self.put(e::test_r32_ri(reg(a), imm));
        Ok(())
    }

    fn add_off(&mut self, r: R) -> OpResult {
        self.put(e::add(reg(r), RDX));
        Ok(())
    }

    fn kind_below(&mut self, r: R, off: u32, first: u8, l: Label) -> OpResult {
        let m = Mem::new(reg(r), disp(i64::from(off))?);
        self.put(e::movzx_load8(S0, m));
        self.put(e::cmp_ri(S0, i32::from(first)));
        self.jcc(Cc::Lo, l)
    }

    fn lea_slot(&mut self, dst: R, slots: i64) -> OpResult {
        let d = slots.checked_mul(8).ok_or(OpError::Range)?;
        self.put(e::lea(reg(dst), Mem::new(FP, disp(d)?)));
        Ok(())
    }

    fn ld_pair(&mut self, lo: R, hi: R, base: Base, disp: i64) -> OpResult {
        if base == Base::R(lo) {
            self.ld(hi, base, disp + 8)?;
            return self.ld(lo, base, disp);
        }
        self.ld(lo, base, disp)?;
        self.ld(hi, base, disp + 8)
    }

    fn st_pair(&mut self, lo: R, hi: R, base: Base, disp: i64) -> OpResult {
        self.st(lo, base, disp)?;
        self.st(hi, base, disp + 8)
    }

    fn call_site(
        &mut self,
        to: Label,
        off: u32,
        limit: Option<u32>,
        _: Option<u32>,
    ) -> OpResult<u32> {
        if off >= 1 << 24 {
            return Err(OpError::Range);
        }
        if let Some(limit) = limit {
            self.put(e::mov_r32_imm(RCX, limit));
        }
        // `mov edx, imm32`: its last byte is the marker, right before the call.
        self.put(e::mov_r32_imm(RDX, u32::from(STUB_RESUME) << 24 | off));
        self.near_call(to)?;
        Ok(self.asm.offset())
    }

    fn tail_site(&mut self, word: u32, limit: Option<u32>) -> OpResult {
        if let Some(limit) = limit {
            self.put(e::mov_r32_imm(RCX, limit));
        }
        // `jmp qword ptr [r15 + disp32]`.
        let [a, b, c, d] = small(u64::from(word))?.to_le_bytes();
        self.asm.put(&[0x41, 0xff, 0xa7, a, b, c, d]);
        Ok(())
    }

    fn step_stub(&mut self, word: u32, byte: u8) -> OpResult {
        self.put(e::mov_rr(RCX, RAX));
        self.put(e::mov_rr(RDI, CX));
        self.put(e::mov_rr(RSI, FP));
        self.put(e::mov_load(S0, Mem::new(CX, small(u64::from(word))?)));
        // `jmp qword ptr [r11 + disp32]`.
        let [a, b, c, d] = (8 * u32::from(byte)).to_le_bytes();
        self.asm.put(&[0x41, 0xff, 0xa3, a, b, c, d]);
        Ok(())
    }

    fn ld_kind(&mut self, dst: R, r: R, off: u32, first: u8) -> OpResult {
        let m = Mem::new(reg(r), disp(i64::from(off))?);
        self.put(e::movzx_load8(reg(dst), m));
        if first != 0 {
            self.put(e::sub_ri(reg(dst), i32::from(first)));
        }
        Ok(())
    }

    fn view_ld(&mut self, t: Raw, dst: R, base: R, key: R, at: u32, tag: u64) -> OpResult {
        self.put(e::mov_r32(S0, reg(key)));
        let m = view(t, base, at)?;
        self.put_r(match t {
            Raw::U8 => e::movzx_load8_x(S0, m),
            Raw::U16 => e::movzx_load16_x(S0, m),
        })?;
        self.box_int32(dst, tag)
    }

    fn inc_slot(&mut self, slot: i64) -> OpResult {
        // `add qword [r13 + 8 * slot], 1`: the whole word, as the next load reads all of it.
        const { assert!(matches!(FP, R13)) };
        let d = disp(8 * slot)?;
        match i8::try_from(d) {
            Ok(d) => self.asm.put(&[0x49, 0x83, 0x45, d as u8, 1]),
            Err(_) => {
                self.asm.put(&[0x49, 0x83, 0x85]);
                self.asm.put(&d.to_le_bytes());
                self.asm.put(&[1]);
            }
        }
        Ok(())
    }

    fn to_site(&mut self, r: R, vector: u32) -> OpResult {
        // The site needs no load of its own.
        self.ld_data(Base::R(R::T2), i64::from(vector))?;
        self.put(e::lea(S0, Mem::new(reg(r), 1 + 5)));
        self.put(e::push(S0));
        self.put(e::ret());
        Ok(())
    }

    fn fill(&mut self, n: u32) -> OpResult {
        if n < 4 {
            for i in 0..n {
                self.st_slot(R::Acc, i64::from(i))?;
            }
            return Ok(());
        }
        // `movq xmm2, rax`, `punpcklqdq xmm2, xmm2`: 2 for each store, up to 1 past the end.
        self.asm.put(&[0x66, 0x48, 0x0f, 0x6e, 0xd0]);
        self.asm.put(&[0x66, 0x0f, 0x6c, 0xd2]);
        let pairs = n.div_ceil(2);
        if pairs > 32 {
            // 4 for each pass, up to 3 past the end.
            let next = self.asm.new_label();
            self.put(e::mov_rr(S0, FP));
            let end = disp(8 * i64::from(n))?;
            self.put(e::lea(S1, Mem::new(FP, end)));
            self.bind(next)?;
            // `movups [r11], xmm2`, `movups [r11 + 16], xmm2`.
            self.asm.put(&[0x41, 0x0f, 0x11, 0x13]);
            self.asm.put(&[0x41, 0x0f, 0x11, 0x53, 16]);
            self.put(e::add_ri(S0, 32));
            self.put(e::cmp(S0, S1));
            return self.jcc(Cc::Lo, next);
        }
        for i in 0..pairs {
            // `movups [r13 + 16 i], xmm2`.
            match i8::try_from(16 * i) {
                Ok(d) => self.asm.put(&[0x41, 0x0f, 0x11, 0x55, d as u8]),
                Err(_) => {
                    let [a, b, c, d] = (16 * i).to_le_bytes();
                    self.asm.put(&[0x41, 0x0f, 0x11, 0x95, a, b, c, d]);
                }
            }
        }
        Ok(())
    }

    fn bits32(&mut self, dst: R, src: R, from: u32, width: u32) -> OpResult {
        if width == 0 || from + width > 32 {
            return Err(OpError::Range);
        }
        self.put(e::mov_r32(reg(dst), reg(src)));
        if from != 0 {
            self.put_r(e::shr_r32_ri(reg(dst), from as u8))?;
        }
        if from + width < 32 {
            self.put(e::and_r32_ri(reg(dst), small((1 << width) - 1)?));
        }
        Ok(())
    }

    fn shift32(&mut self, op: ShiftOp, dst: R, a: R, b: R, tag: u64, miss: Label) -> OpResult {
        // `shl r11d, cl` and so on: S1 is rcx, and the CPU takes the count modulo 32.
        debug_assert!(S0 == R11 && S1 == RCX);
        self.put(e::mov_r32(S1, reg(b)));
        self.put(e::mov_r32(S0, reg(a)));
        self.asm.put(match op {
            ShiftOp::Left => &[0x41, 0xd3, 0xe3],
            ShiftOp::Right => &[0x41, 0xd3, 0xfb],
            ShiftOp::RightLogical => &[0x41, 0xd3, 0xeb],
        });
        if op == ShiftOp::RightLogical {
            self.put(e::test_r32(S0, S0));
            self.jcc_raw(Cond::S, miss)?;
        }
        self.box_int32(dst, tag)
    }

    fn f_to_int32(&mut self, dst: R, f: F, tag: u64, miss: Label) -> OpResult {
        // cvttsd2si r11, xmm: a double outside int64 and NaN give the least int64, the one value
        // whose compare with 1 overflows.
        self.asm.put(&[0xf2, 0x4c, 0x0f, 0x2c, 0xd8 | Self::low(f)]);
        self.put(e::cmp_ri(S0, 1));
        self.jcc_raw(Cond::O, miss)?;
        self.put(e::mov_r32(S0, S0));
        self.box_int32(dst, tag)
    }
}

impl X64 {
    /// The number of the register of `f`.
    fn low(f: F) -> u8 {
        match f {
            F::F0 => 0,
            F::F1 => 1,
        }
    }
}

impl X64 {
    /// Saves the native frame record and the 3 fixed registers. Gives the unwind rows, with the
    /// Win64 prolog codes: the pushes and the allocation, and with `frame` (form T) rbp as the
    /// frame register.
    fn push_record(&mut self, frame: bool) -> OpResult<Vec<UnwindRow>> {
        let mut rows = Vec::new();
        self.put(e::push(RBP));
        let at = self.asm.offset();
        rows.push(UnwindRow::Push {
            at,
            reg: UnwindReg::Rbp,
        });
        rows.push(UnwindRow::Cfa {
            at,
            reg: UnwindReg::Rsp,
            off: 16,
        });
        rows.push(UnwindRow::Saved {
            at,
            reg: UnwindReg::Rbp,
            off: 16,
        });
        self.put(e::mov_rr(RBP, RSP));
        let at = self.asm.offset();
        if frame {
            rows.push(UnwindRow::Frame {
                at,
                reg: UnwindReg::Rbp,
                off: 0,
            });
        }
        rows.push(UnwindRow::Cfa {
            at,
            reg: UnwindReg::Rbp,
            off: 16,
        });
        for (r, u, off) in [
            (FP, UnwindReg::R13, 24),
            (DATA, UnwindReg::R14, 32),
            (CX, UnwindReg::R15, 40),
        ] {
            self.put(e::push(r));
            let at = self.asm.offset();
            rows.push(UnwindRow::Push { at, reg: u });
            rows.push(UnwindRow::Saved { at, reg: u, off });
        }
        self.put(e::sub_ri(RSP, 8));
        rows.push(UnwindRow::Alloc {
            at: self.asm.offset(),
            size: 8,
        });
        Ok(rows)
    }

    /// Restores the 3 fixed registers and the native frame record (an epilogue after a
    /// remember row). Gives the unwind rows; the caller adds the last instruction and the
    /// restore row.
    fn pop_record(&mut self) -> Vec<UnwindRow> {
        let mut rows = vec![UnwindRow::Remember {
            at: self.asm.offset(),
        }];
        self.put(e::add_ri(RSP, 8));
        for (r, u) in [
            (CX, UnwindReg::R15),
            (DATA, UnwindReg::R14),
            (FP, UnwindReg::R13),
        ] {
            self.put(e::pop(r));
            rows.push(UnwindRow::Restored {
                at: self.asm.offset(),
                reg: u,
            });
        }
        self.put(e::pop(RBP));
        let at = self.asm.offset();
        rows.push(UnwindRow::Cfa {
            at,
            reg: UnwindReg::Rsp,
            off: 8,
        });
        rows.push(UnwindRow::Restored {
            at,
            reg: UnwindReg::Rbp,
        });
        rows
    }
}

//! aarch64: the registers that the allocator may use, what the ops need of them, and the
//! [`Mach`] form of this CPU.
//!
//! ```text
//!  x0 .. x15    allocatable         x0 = the accumulator at each seam; x0..x4 = table arguments
//!  x16, x17     scratch of one Mach operation, never live between two
//!  x18          the platform's
//!  x19 .. x25   never used: they are callee-saved, and no seam saves them
//!  x26 x27 x28  the VM frame, the FEEDBACK cell, the isolate
//!  d0  .. d7    allocatable         d16 .. d23   allocatable
//!  d8  .. d15   never used: the low halves are callee-saved, and no seam saves them
//!  d30, d31     scratch of one Mach operation
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | A1 | Inside an operation x17 is the address or the constant, x16 the value. An operation that calls another one knows which of the two it changes |
//! | A2 | The native record is that of T1: 48 bytes, x29 and x30 at `[sp]`, x26 and x27 at `[sp, #16]`, x28 at `[sp, #32]`. The CFA is `x29 + 48` in the whole body, so the spill area and the dumps need no row |
//! | A3 | The address of a live cell is a word below the code: 8 bytes, at a multiple of 8, one for each cell. A load with a distance of up to 1 MiB reads it. No code runs into the words: the last instruction above them is a jump, a return or a trap |

use ep9_masm::enc::a64::{
    self as e, Cond as Flag, EncError, FReg, PairMode, Reg, SP, Shift, X0, X1, X2, X3, X4, X12,
    X16, X17, X26, X27, X28, X29, X30, XZR,
};
use ep9_masm::{Arch, Assembler, CodeDesc, Form, Label, Target};

use super::enc_a64 as n;
use super::{
    Bits, ExitLoc, Fp, Gp, Index, Mach, MachError, MachResult, Machine, Needs, Out, Place, Room,
    RtArg, SimdF64, Src, Src64, This, U8Reduce, ValueBits, bool_base, halves,
};
use crate::ir::{Cond, FloatFn, FloatOp, Int32Op, Op, Repr, ViewType};
use crate::product::{UnwindReg, UnwindRow};

/// The scratch registers of one operation.
pub const SCRATCH: [Gp; 2] = [Gp(16), Gp(17)];
/// The double scratch registers of one operation.
pub const FSCRATCH: [Fp; 2] = [Fp(30), Fp(31)];
/// The VM frame pointer.
pub const VM_FP: Gp = Gp(26);
/// The FEEDBACK cell.
pub const DATA: Gp = Gp(27);
/// The isolate.
pub const CX: Gp = Gp(28);

/// The registers of aarch64.
pub static MACHINE: Machine = Machine {
    gp: &[
        Gp(0),
        Gp(1),
        Gp(2),
        Gp(3),
        Gp(4),
        Gp(5),
        Gp(6),
        Gp(7),
        Gp(8),
        Gp(9),
        Gp(10),
        Gp(11),
        Gp(12),
        Gp(13),
        Gp(14),
        Gp(15),
    ],
    fp: &[
        Fp(0),
        Fp(1),
        Fp(2),
        Fp(3),
        Fp(4),
        Fp(5),
        Fp(6),
        Fp(7),
        Fp(16),
        Fp(17),
        Fp(18),
        Fp(19),
        Fp(20),
        Fp(21),
        Fp(22),
        Fp(23),
    ],
    loads_bound: true,
    acc: Gp(0),
    seam: [Gp(9), Gp(10)],
    info: Gp(11),
    back: Gp(15),
    vm_fp: VM_FP,
    call: [Gp(13), Gp(10), Gp(11), Gp(9), Gp(12)],
    spill_bias: 384,
    needs,
};

/// Three-address forms and no fixed register, so most ops need nothing.
fn needs(op: &Op) -> Needs {
    match op {
        Op::CheckShape { .. }
        | Op::CheckArray { .. }
        | Op::LoadContextSlot { .. }
        | Op::StoreField { .. }
        | Op::StoreCases { .. }
        | Op::StoreContextSlot { .. }
        | Op::AddField { .. } => Needs {
            gp_temps: 2,
            ..Needs::NONE
        },
        // New objects, and units of strings.
        Op::NewObject { .. } | Op::CheckPrototype { .. } | Op::CodeUnit => Needs {
            gp_temps: 2,
            ..Needs::NONE
        },
        Op::InitField { .. } | Op::CheckKnown(_) | Op::CheckSlice => Needs {
            gp_temps: 1,
            ..Needs::NONE
        },
        // Calls of functions that the unit names.
        Op::CheckTarget(_) | Op::IsTarget(_) | Op::CheckIter => Needs {
            gp_temps: 2,
            ..Needs::NONE
        },
        Op::Elements { .. } => Needs {
            gp_temps: 3,
            ..Needs::NONE
        },
        Op::CheckValid { .. } | Op::CheckIs(_) | Op::Is(_) | Op::LoadCases(_) => Needs {
            gp_temps: 1,
            ..Needs::NONE
        },
        Op::LoadElement { .. } | Op::StoreElement { .. } | Op::GrowElement { .. } => Needs {
            gp_temps: 2,
            fp_temps: 1,
            ..Needs::NONE
        },
        // typed arrays (build/view.rs)
        Op::CheckView(_) | Op::CheckGrows => Needs {
            gp_temps: 2,
            ..Needs::NONE
        },
        Op::CheckGetter { .. } => Needs {
            gp_temps: 3,
            ..Needs::NONE
        },
        Op::Truthy => Needs {
            fp_temps: 1,
            ..Needs::NONE
        },
        Op::Step { .. } | Op::StepBranch { .. } | Op::LeaveT0 | Op::Return => Needs {
            fixed: Some((0, Gp(0))),
            out: Out::Fixed(Gp(0)),
            ..Needs::NONE
        },
        Op::CallAny => Needs {
            out: Out::Fixed(Gp(0)),
            ..Needs::NONE
        },
        _ => Needs::NONE,
    }
}

impl From<EncError> for MachError {
    fn from(_: EncError) -> MachError {
        MachError::Range
    }
}

/// The isolate, the VM frame, the data register.
const XCX: Reg = X28;
const XFP: Reg = X26;
const XDATA: Reg = X27;
/// The FunctionInfo of the frame at a way back (`Machine::back`).
const X_BACK: Reg = e::X15;
/// The size of the native frame record.
const RECORD: i64 = 48;
/// The bytes of the two dumps of an exit.
const DUMPS: u32 = 128 + 256;
/// The double scratch register of a compare.
const F31: Fp = FSCRATCH[1];
const F30: Fp = FSCRATCH[0];
/// [`X16`] and [`X17`] for the encoders of this crate.
const G16: Gp = SCRATCH[0];
const G17: Gp = SCRATCH[1];
/// The stack pointer as a base register of the encoders of this crate.
const GSP: Gp = Gp(31);

fn x(r: Gp) -> MachResult<Reg> {
    Reg::x(r.0).ok_or(MachError::Range)
}

fn d(r: Fp) -> MachResult<FReg> {
    FReg::d(r.0).ok_or(MachError::Range)
}

/// The flags after `cmp a, b` on two signed numbers.
const fn signed(c: Cond) -> Flag {
    match c {
        Cond::Lt => Flag::Lt,
        Cond::Gt => Flag::Gt,
        Cond::Le => Flag::Le,
        Cond::Ge => Flag::Ge,
        Cond::Eq => Flag::Eq,
        Cond::Ne => Flag::Ne,
    }
}

/// The flags after `fcmp a, b`. A NaN gives N = Z = 0 and C = V = 1: all but `Ne` are false then.
const fn ordered(c: Cond) -> Flag {
    match c {
        Cond::Lt => Flag::Mi,
        Cond::Gt => Flag::Gt,
        Cond::Le => Flag::Ls,
        Cond::Ge => Flag::Ge,
        Cond::Eq => Flag::Eq,
        Cond::Ne => Flag::Ne,
    }
}

/// The opposite flags: true for a NaN exactly where the first ones are false for it.
const fn not(c: Flag) -> Flag {
    match c {
        Flag::Eq => Flag::Ne,
        Flag::Ne => Flag::Eq,
        Flag::Hs => Flag::Lo,
        Flag::Lo => Flag::Hs,
        Flag::Mi => Flag::Pl,
        Flag::Pl => Flag::Mi,
        Flag::Vs => Flag::Vc,
        Flag::Vc => Flag::Vs,
        Flag::Hi => Flag::Ls,
        Flag::Ls => Flag::Hi,
        Flag::Ge => Flag::Lt,
        Flag::Lt => Flag::Ge,
        Flag::Gt => Flag::Le,
        Flag::Le => Flag::Gt,
        Flag::Al => Flag::Al,
    }
}

type ImmForm = fn(Reg, Reg, u64) -> Result<u32, EncError>;
type RegForm = fn(Reg, Reg, Reg, Shift) -> Result<u32, EncError>;

/// `and`, `orr`, `eor`, and `and` that sets the flags: the immediate form and the register form.
const AND: (ImmForm, RegForm) = (e::and_imm, e::and);
const ORR: (ImmForm, RegForm) = (e::orr_imm, e::orr);
const EOR: (ImmForm, RegForm) = (e::eor_imm, e::eor);
const ANDS: (ImmForm, RegForm) = (e::ands_imm, e::ands);

/// The aarch64 form of [`Mach`].
#[derive(Debug)]
pub struct A64 {
    asm: Assembler,
    v: ValueBits,
    /// The live cells that the code loads, with the labels of their words below the code.
    cells: Vec<(u32, Label)>,
}

impl A64 {
    fn put<E>(&mut self, w: Result<u32, E>) -> MachResult
    where
        MachError: From<E>,
    {
        self.asm.put32(w?);
        Ok(())
    }

    /// `rd = imm` with the fewest movz, movn and movk words.
    fn imm(&mut self, rd: Reg, imm: u64) -> MachResult {
        let h = halves(imm);
        let zeros = h.iter().filter(|&&x| x == 0).count();
        let ones = h.iter().filter(|&&x| x == 0xffff).count();
        // The halfwords that the first word gives: 0xffff for movn, 0 for movz.
        let (rest, negative) = if ones > zeros {
            (0xffff, true)
        } else {
            (0, false)
        };
        let first = h.iter().position(|&x| x != rest).unwrap_or(0);
        self.put(if negative {
            e::movn(rd, !h[first], 16 * first as u32)
        } else {
            e::movz(rd, h[first], 16 * first as u32)
        })?;
        for (i, &x) in h.iter().enumerate() {
            if i != first && x != rest {
                self.put(e::movk(rd, x, 16 * i as u32))?;
            }
        }
        Ok(())
    }

    /// `rt = [rn + disp]` or `[rn + disp] = rt`: the scaled form, the unscaled form, or the address in
    /// x17 first (x16 when `rt` is x17, so a store keeps its value).
    fn mem(&mut self, load: bool, rt: Reg, rn: Reg, disp: i64) -> MachResult {
        let near: fn(Reg, Reg, i64) -> Result<u32, EncError> = if load { e::ldur } else { e::stur };
        let far: fn(Reg, Reg, i64) -> Result<u32, EncError> = if load { e::ldr } else { e::str };
        if (0..=8 * 0xfff).contains(&disp) && disp % 8 == 0 {
            self.put(far(rt, rn, disp))
        } else if (-256..=255).contains(&disp) {
            self.put(near(rt, rn, disp))
        } else {
            let at = if rt == X17 { X16 } else { X17 };
            if rn == at || rn == SP {
                return Err(MachError::Range);
            }
            self.address(at, rn, disp)?;
            self.put(far(rt, at, 0))
        }
    }

    /// `at = rn + disp`; `at` is not `rn`.
    fn address(&mut self, at: Reg, rn: Reg, disp: i64) -> MachResult {
        self.imm(at, disp.unsigned_abs())?;
        self.put(if disp < 0 {
            e::sub(at, rn, at, Shift::NONE)
        } else {
            e::add(at, rn, at, Shift::NONE)
        })
    }

    /// The base and the offset of a place. An item takes x17.
    fn base(&mut self, p: Place) -> MachResult<(Reg, i64)> {
        Ok(match p {
            Place::At(r, o) => (x(r)?, i64::from(o)),
            Place::Item { base, index, disp } => {
                self.put(e::add_uxtw(X17, x(base)?, x(index.reg)?, 3))?;
                (X17, i64::from(disp))
            }
            Place::Cx(o) => (XCX, i64::from(o)),
            Place::Frame(o) => (XFP, i64::from(o)),
            Place::Spill(k) => (SP, 8 * i64::from(k)),
        })
    }

    /// The base and the offset of a place for a scaled form of `size` bytes: the address goes to x17
    /// when the offset does not fit.
    fn scaled(&mut self, p: Place, size: i64) -> MachResult<(Gp, u32)> {
        let (rn, o) = self.base(p)?;
        if o >= 0 && o % size == 0 && o / size <= 0xfff {
            // 31 is the stack pointer in a base field.
            return Ok((Gp(rn.code() as u8), o as u32));
        }
        if rn == X17 || rn == SP {
            return Err(MachError::Range);
        }
        self.address(X17, rn, o)?;
        Ok((G17, 0))
    }

    /// `rd = rn op imm`: 1 instruction when `imm` is a logical immediate, else `tmp = imm` first.
    fn logic(
        &mut self,
        op: (ImmForm, RegForm),
        rd: Reg,
        rn: Reg,
        imm: u64,
        tmp: Reg,
    ) -> MachResult {
        match op.0(rd, rn, imm) {
            Err(EncError::Range) => {
                self.imm(tmp, imm)?;
                self.put(op.1(rd, rn, tmp, Shift::NONE))
            }
            w => self.put(w),
        }
    }

    fn b(&mut self, c: Flag, l: Label) -> MachResult {
        self.asm
            .a64(e::b_cond(c, 0)?, Form::A64Branch19, Target::Local(l))?;
        Ok(())
    }

    /// To `l` if `w`, a `cbz` or `cbnz` word, says so.
    fn bz(&mut self, w: Result<u32, EncError>, l: Label) -> MachResult {
        self.asm.a64(w?, Form::A64Branch19, Target::Local(l))?;
        Ok(())
    }

    /// `dst = src`; nothing when they are 1 register.
    fn copy_reg(&mut self, dst: Reg, src: Reg) -> MachResult {
        if dst == src {
            Ok(())
        } else {
            self.put(e::mov(dst, src))
        }
    }

    /// The flags of the int32 compare `a - b`. It changes x17.
    fn cmp32(&mut self, a: Gp, b: Src) -> MachResult {
        let a = x(a)?;
        match b {
            Src::Reg(b) => self.put(e::cmp_w(a, x(b)?)),
            Src::Imm(i @ 0..=0xfff) => self.put(e::cmp_w_imm(a, i as u32, false)),
            Src::Imm(i @ -0xfff..=-1) => self.put(e::adds_w_imm(XZR, a, i.unsigned_abs(), false)),
            Src::Imm(i) => {
                self.imm(X17, u64::from(i as u32))?;
                self.put(e::cmp_w(a, X17))
            }
        }
    }

    /// The flags of the 64-bit compare `a - b`. It changes x17.
    fn cmp64(&mut self, a: Gp, b: Src64) -> MachResult {
        let a = x(a)?;
        match b {
            Src64::Reg(b) => self.put(e::cmp(a, x(b)?, Shift::NONE)),
            Src64::Imm(v @ 0..=0xfff) => self.put(e::cmp_imm(a, v as u32, false)),
            Src64::Imm(v) => {
                self.imm(X17, v)?;
                self.put(e::cmp(a, X17, Shift::NONE))
            }
        }
    }

    fn fcmp(&mut self, a: Fp, b: Fp) -> MachResult {
        let w = e::fcmp(d(a)?, d(b)?);
        self.asm.put32(w);
        Ok(())
    }

    /// x17 = the tag of an int32, which is also what a double Value is above its bits.
    fn tag(&mut self) -> MachResult {
        if self.v.double_offset.wrapping_neg() != self.v.int32_tag {
            return Err(MachError::Range);
        }
        self.imm(X17, self.v.int32_tag)
    }

    /// `dst = a op b` for the three bit operations. The high half may be junk, so the constant can be
    /// the one that repeats: each 32-bit logical immediate is one.
    fn bits(&mut self, op: Int32Op, dst: Gp, a: Gp, b: Src) -> MachResult {
        let (short, long): (ImmForm, RegForm) = match op {
            Int32Op::And => AND,
            Int32Op::Or => ORR,
            _ => EOR,
        };
        let (rd, rn) = (x(dst)?, x(a)?);
        match b {
            Src::Reg(b) => self.put(long(rd, rn, x(b)?, Shift::NONE)),
            Src::Imm(i) => {
                let low = u64::from(i as u32);
                self.logic((short, long), rd, rn, low << 32 | low, X17)
            }
        }
    }

    /// The register with `b`: a constant goes to x17.
    fn other(&mut self, b: Src) -> Result<Gp, MachError> {
        Ok(match b {
            Src::Reg(b) => b,
            Src::Imm(i) => {
                self.imm(X17, u64::from(i as u32))?;
                G17
            }
        })
    }

    /// A product with the checks that `op` has.
    fn mul(&mut self, op: Int32Op, dst: Gp, a: Gp, b: Src, leave: Label) -> MachResult {
        let (rd, ra) = (x(dst)?, x(a)?);
        let other = self.other(b)?;
        let rb = x(other)?;
        if op == Int32Op::MulZero {
            self.put(n::mul_w(G16, a, other))?;
        } else {
            // The product fits if it is its own low half with the sign.
            self.put(e::smull(X16, ra, rb))?;
            self.put(n::sxtw(G17, G16))?;
            self.put(e::cmp(X16, X17, Shift::NONE))?;
            self.b(Flag::Ne, leave)?;
        }
        // A product 0 with a negative factor is -0.
        match b {
            _ if op == Int32Op::MulWide => {}
            Src::Reg(_) => {
                let ok = self.new_label();
                self.bz(e::cbnz_w(X16, 0), ok)?;
                self.put(e::orr(X17, ra, rb, Shift::NONE))?;
                self.put(e::tst_bit(X17, 31))?;
                self.b(Flag::Ne, leave)?;
                self.bind(ok)?;
            }
            Src::Imm(0) => {
                self.put(e::tst_bit(ra, 31))?;
                self.b(Flag::Ne, leave)?;
            }
            Src::Imm(i) if i < 0 => self.bz(e::cbz_w(X16, 0), leave)?,
            Src::Imm(_) => {}
        }
        self.copy_reg(rd, X16)
    }

    /// x16 = the quotient, x17 = the remainder. A divisor 0 leaves.
    fn divide(&mut self, a: Gp, b: Src, leave: Label) -> MachResult {
        match b {
            Src::Reg(b) => {
                self.bz(e::cbz_w(x(b)?, 0), leave)?;
                self.put(n::sdiv_w(G16, a, b))?;
                self.put(n::msub_w(G17, G16, b, a))
            }
            Src::Imm(0) => self.jmp(leave),
            Src::Imm(i) => {
                self.imm(X17, u64::from(i as u32))?;
                self.put(n::sdiv_w(G16, a, G17))?;
                self.put(n::msub_w(G17, G16, G17, a))
            }
        }
    }

    fn div(&mut self, dst: Gp, a: Gp, b: Src, leave: Label) -> MachResult {
        self.divide(a, b, leave)?;
        self.bz(e::cbnz_w(X17, 0), leave)?;
        match b {
            Src::Reg(b) => {
                let positive = self.new_label();
                self.put(e::tst_bit(x(b)?, 31))?;
                self.b(Flag::Eq, positive)?;
                // A quotient 0 with a negative divisor is -0.
                self.bz(e::cbz_w(X16, 0), leave)?;
                // -2^31 / -1: the one quotient of two negative numbers that is negative.
                self.put(e::and(X17, x(a)?, X16, Shift::NONE))?;
                self.put(e::tst_bit(X17, 31))?;
                self.b(Flag::Ne, leave)?;
                self.bind(positive)?;
            }
            Src::Imm(i) if i > 0 => {}
            Src::Imm(i) => {
                self.bz(e::cbz_w(X16, 0), leave)?;
                if i == -1 {
                    self.put(n::negs_w(G17, a))?;
                    self.b(Flag::Vs, leave)?;
                }
            }
        }
        self.copy_reg(x(dst)?, X16)
    }

    /// The bits of `src` in `dst` when it is no int32, else its Value. It changes x17 and d31.
    fn box_double(&mut self, dst: Reg, src: Fp) -> MachResult {
        let (maybe, double, int) = (self.new_label(), self.new_label(), self.new_label());
        let (nan, done) = (self.new_label(), self.new_label());
        // The int32 of a trunc that converts back to the same number is the number.
        self.put(e::fcvtzs_wd(X17, d(src)?))?;
        self.put(e::scvtf_dw(d(F31)?, X17))?;
        self.put(e::fmov_xd(dst, d(src)?))?;
        self.fcmp(src, F31)?;
        self.b(Flag::Eq, maybe)?;
        self.bind(double)?;
        // The flags are still those of the compare.
        self.b(Flag::Vs, nan)?;
        self.imm(X17, self.v.double_offset)?;
        self.put(e::add(dst, dst, X17, Shift::NONE))?;
        self.jmp(done)?;
        self.bind(maybe)?;
        self.bz(e::cbnz_w(X17, 0), int)?;
        // -0 has a bit that 0 has not.
        self.bz(e::cbnz(dst, 0), double)?;
        self.bind(int)?;
        self.box_low(dst, X17)?;
        self.jmp(done)?;
        self.bind(nan)?;
        self.imm(dst, self.v.nan)?;
        self.bind(done)
    }

    /// `dst = src | tag` for an int32 with 0 in its high half. `dst` is not `src` if the tag needs a
    /// register.
    fn box_low(&mut self, dst: Reg, src: Reg) -> MachResult {
        let tag = self.v.int32_tag;
        match e::orr_imm(dst, src, tag) {
            Err(EncError::Range) if dst != src => {
                self.imm(dst, tag)?;
                self.put(e::orr(dst, dst, src, Shift::NONE))
            }
            w => self.put(w),
        }
    }

    /// `dst` = the double of the number Value in x16, with no check. It changes x16 and x17.
    fn number(&mut self, dst: Fp) -> MachResult {
        let (int, done) = (self.new_label(), self.new_label());
        self.tag()?;
        self.put(e::cmp(X16, X17, Shift::NONE))?;
        self.b(Flag::Hs, int)?;
        self.put(e::add(X16, X16, X17, Shift::NONE))?;
        self.put(e::fmov_dx(d(dst)?, X16))?;
        self.jmp(done)?;
        self.bind(int)?;
        self.put(e::scvtf_dw(d(dst)?, X16))?;
        self.bind(done)
    }

    /// `add` or `sub` of the stack pointer.
    fn move_sp(&mut self, down: bool, bytes: u32) -> MachResult {
        let form: fn(Reg, Reg, u32, bool) -> Result<u32, EncError> =
            if down { e::sub_imm } else { e::add_imm };
        self.put(form(SP, SP, bytes, false))
    }

    /// Saves the native frame record and the 3 fixed registers. Gives the unwind rows.
    fn push_record(&mut self) -> MachResult<Vec<UnwindRow>> {
        let mut rows = Vec::new();
        let whole = RECORD as u32;
        self.put(e::stp(X29, X30, SP, -RECORD, PairMode::Pre))?;
        let at = self.offset();
        rows.push(UnwindRow::Cfa {
            at,
            reg: UnwindReg::Sp,
            off: whole,
        });
        for (reg, off) in [(UnwindReg::X29, whole), (UnwindReg::X30, whole - 8)] {
            rows.push(UnwindRow::Saved { at, reg, off });
        }
        self.put(e::mov(X29, SP))?;
        rows.push(UnwindRow::Cfa {
            at: self.offset(),
            reg: UnwindReg::X29,
            off: whole,
        });
        self.put(e::stp(XFP, XDATA, SP, 16, PairMode::Offset))?;
        let at = self.offset();
        for (reg, off) in [(UnwindReg::X26, whole - 16), (UnwindReg::X27, whole - 24)] {
            rows.push(UnwindRow::Saved { at, reg, off });
        }
        self.put(e::str(XCX, SP, 32))?;
        rows.push(UnwindRow::Saved {
            at: self.offset(),
            reg: UnwindReg::X28,
            off: whole - 32,
        });
        Ok(rows)
    }

    /// Restores the fixed registers and the record: an epilogue after a remember row. The caller adds
    /// the last instruction and the restore row.
    fn pop_record(&mut self) -> MachResult<Vec<UnwindRow>> {
        let mut rows = vec![UnwindRow::Remember { at: self.offset() }];
        self.put(e::ldp(XFP, XDATA, SP, 16, PairMode::Offset))?;
        self.put(e::ldr(XCX, SP, 32))?;
        let at = self.offset();
        for reg in [UnwindReg::X26, UnwindReg::X27, UnwindReg::X28] {
            rows.push(UnwindRow::Restored { at, reg });
        }
        self.put(e::ldp(X29, X30, SP, RECORD, PairMode::Post))?;
        let at = self.offset();
        rows.push(UnwindRow::Cfa {
            at,
            reg: UnwindReg::Sp,
            off: 0,
        });
        for reg in [UnwindReg::X29, UnwindReg::X30] {
            rows.push(UnwindRow::Restored { at, reg });
        }
        Ok(rows)
    }

    /// The last instruction of an epilogue, then the state of the body again.
    fn last(&mut self, w: u32, mut rows: Vec<UnwindRow>) -> Vec<UnwindRow> {
        self.asm.put32(w);
        rows.push(UnwindRow::RestoreState { at: self.offset() });
        rows
    }

    /// `x16 = rt[entry] ; blr x16`.
    fn call_entry(&mut self, entry: u32) -> MachResult<u32> {
        self.asm.a64(
            e::ldr(X16, XCX, 0)?,
            Form::A64Ldst64Imm12,
            Target::Runtime(entry),
        )?;
        self.put(e::blr(X16))?;
        Ok(self.offset())
    }
}

impl Mach for A64 {
    fn new(values: ValueBits) -> A64 {
        A64 {
            asm: Assembler::new(Arch::A64),
            v: values,
            cells: Vec::new(),
        }
    }

    fn asm(&mut self) -> &mut Assembler {
        &mut self.asm
    }

    fn finish(mut self) -> MachResult<CodeDesc> {
        // Rule A3.
        if !self.cells.is_empty() && !self.offset().is_multiple_of(8) {
            self.brk()?;
        }
        for (index, label) in core::mem::take(&mut self.cells) {
            self.bind(label)?;
            let at = self.offset();
            self.asm.put(&[0; 8]);
            self.asm.reloc(at, Form::Abs64, Target::HeapConst(index))?;
        }
        Ok(self.asm.finish()?)
    }

    fn offset(&self) -> u32 {
        self.asm.offset()
    }

    fn new_label(&mut self) -> Label {
        self.asm.new_label()
    }

    fn bind(&mut self, l: Label) -> MachResult {
        Ok(self.asm.bind(l)?)
    }

    fn jmp(&mut self, l: Label) -> MachResult {
        self.asm
            .a64(e::b(0)?, Form::A64Branch26, Target::Local(l))?;
        Ok(())
    }

    fn brk(&mut self) -> MachResult {
        self.asm.put32(e::brk(0));
        Ok(())
    }

    // ---- moves ----

    fn mov(&mut self, dst: Gp, src: Gp) -> MachResult {
        self.copy_reg(x(dst)?, x(src)?)
    }

    fn fmov(&mut self, dst: Fp, src: Fp) -> MachResult {
        if dst == src {
            return Ok(());
        }
        self.put(n::fmov(dst, src))
    }

    fn swap(&mut self, a: Gp, b: Gp) -> MachResult {
        self.put(e::mov(X17, x(a)?))?;
        self.put(e::mov(x(a)?, x(b)?))?;
        self.put(e::mov(x(b)?, X17))
    }

    fn fswap(&mut self, a: Fp, b: Fp) -> MachResult {
        self.put(n::fmov(F31, a))?;
        self.put(n::fmov(a, b))?;
        self.put(n::fmov(b, F31))
    }

    fn imm64(&mut self, dst: Gp, v: u64) -> MachResult {
        self.imm(x(dst)?, v)
    }

    fn imm32(&mut self, dst: Gp, v: i32) -> MachResult {
        self.imm(x(dst)?, i64::from(v) as u64)
    }

    fn fimm(&mut self, dst: Fp, bits: u64) -> MachResult {
        if bits == 0 {
            return self.put(e::fmov_dx(d(dst)?, XZR));
        }
        self.imm(X16, bits)?;
        self.put(e::fmov_dx(d(dst)?, X16))
    }

    fn bits_to_f64(&mut self, dst: Fp, src: Gp) -> MachResult {
        self.put(e::fmov_dx(d(dst)?, x(src)?))
    }

    fn f64_to_bits(&mut self, dst: Gp, src: Fp) -> MachResult {
        self.put(e::fmov_xd(x(dst)?, d(src)?))
    }

    // ---- memory ----

    fn load64(&mut self, dst: Gp, p: Place) -> MachResult {
        if let Place::Item {
            base,
            index,
            disp: 0,
        } = p
        {
            return self.put(n::ldr_uxtw(dst, base, index.reg));
        }
        let (rn, o) = self.base(p)?;
        self.mem(true, x(dst)?, rn, o)
    }

    fn store64(&mut self, src: Gp, p: Place) -> MachResult {
        if let Place::Item {
            base,
            index,
            disp: 0,
        } = p
        {
            return self.put(n::str_uxtw(src, base, index.reg));
        }
        let (rn, o) = self.base(p)?;
        self.mem(false, x(src)?, rn, o)
    }

    fn load32(&mut self, dst: Gp, p: Place) -> MachResult {
        let (rn, o) = self.scaled(p, 4)?;
        self.put(n::ldr_w(dst, rn, o))
    }

    fn load8(&mut self, dst: Gp, p: Place) -> MachResult {
        let (rn, o) = self.base(p)?;
        self.put(e::ldrb(x(dst)?, rn, o))
    }

    fn load_unit(&mut self, dst: Gp, p: Place, index: Gp, wide: bool) -> MachResult {
        let (rn, o) = self.base(p)?;
        self.put(n::mov_w(G17, index))?;
        if wide {
            self.put(e::add(X17, rn, X17, Shift::Lsl(1)))?;
            return self.put(e::ldrh(x(dst)?, X17, o));
        }
        self.put(e::add(X17, rn, X17, Shift::NONE))?;
        self.put(e::ldrb(x(dst)?, X17, o))
    }

    fn fload(&mut self, dst: Fp, p: Place) -> MachResult {
        if let Place::Item {
            base,
            index,
            disp: 0,
        } = p
        {
            return self.put(n::ldr_d_uxtw(dst, base, index.reg));
        }
        if let Place::At(_, o) | Place::Frame(o) = p
            && (-256..0).contains(&o)
        {
            let (rn, _) = self.base(p)?;
            return self.put(n::ldur_d(dst, Gp(rn.code() as u8), o));
        }
        let (rn, o) = self.scaled(p, 8)?;
        self.put(n::ldr_d(dst, rn, o))
    }

    fn fstore(&mut self, src: Fp, p: Place) -> MachResult {
        if let Place::Item {
            base,
            index,
            disp: 0,
        } = p
        {
            return self.put(n::str_d_uxtw(src, base, index.reg));
        }
        if let Place::At(_, o) | Place::Frame(o) = p
            && (-256..0).contains(&o)
        {
            let (rn, _) = self.base(p)?;
            return self.put(n::stur_d(src, Gp(rn.code() as u8), o));
        }
        let (rn, o) = self.scaled(p, 8)?;
        self.put(n::str_d(src, rn, o))
    }

    fn store_imm(&mut self, v: u64, p: Place) -> MachResult {
        let src = if v == 0 {
            XZR
        } else {
            self.imm(X16, v)?;
            X16
        };
        let (rn, o) = self.base(p)?;
        self.mem(false, src, rn, o)
    }

    fn store32_imm(&mut self, v: u32, p: Place) -> MachResult {
        let src = if v == 0 {
            GSP
        } else {
            self.imm(X16, u64::from(v))?;
            G16
        };
        let (rn, o) = self.scaled(p, 4)?;
        // 31 is the zero register in a value field.
        self.put(n::str_w(src, rn, o))
    }

    fn store32(&mut self, src: Gp, p: Place) -> MachResult {
        let (rn, o) = self.scaled(p, 4)?;
        self.put(n::str_w(src, rn, o))
    }

    fn heap_const(&mut self, dst: Gp, index: u32) -> MachResult {
        let label = match self.cells.iter().find(|c| c.0 == index) {
            Some(c) => c.1,
            None => {
                let label = self.new_label();
                self.cells.push((index, label));
                label
            }
        };
        self.asm.a64(
            n::ldr_literal(dst)?,
            Form::A64Branch19,
            Target::Local(label),
        )?;
        Ok(())
    }

    fn copy(&mut self, to: Place, from: Place) -> MachResult {
        let (rn, o) = self.base(from)?;
        self.mem(true, X16, rn, o)?;
        let (rn, o) = self.base(to)?;
        self.mem(false, X16, rn, o)
    }

    fn load_ic(&mut self, dst: Gp, word: u32) -> MachResult {
        self.asm.a64(
            e::ldr(x(dst)?, XDATA, 0)?,
            Form::A64Ldst64Imm12,
            Target::IcCell(word),
        )?;
        Ok(())
    }

    fn budget_inc(&mut self, budget: u32) -> MachResult {
        self.mem(true, X17, XCX, i64::from(budget))?;
        self.put(e::add_imm(X17, X17, 1, false))?;
        self.mem(false, X17, XCX, i64::from(budget))
    }
    fn br_above(&mut self, a: Gp, p: Place, to: Label) -> MachResult {
        let (rn, o) = self.base(p)?;
        self.mem(true, X16, rn, o)?;
        self.put(e::cmp(x(a)?, X16, Shift::NONE))?;
        self.b(Flag::Hi, to)
    }
    fn direct_call(&mut self, _off: u32, vector: Option<u32>, way: Label) -> MachResult {
        self.imm64(Gp(0), self.v.undefined)?;
        self.asm
            .a64(e::bl(0)?, Form::A64Branch26, Target::Local(way))?;
        self.marker(vector)
    }
    fn direct_way(&mut self, native: u64, [fp, pc]: [i32; 2], direct: u32) -> MachResult {
        let [_, place, _, t, entry] = MACHINE.call;
        if pc != fp + 8 {
            return Err(MachError::Range);
        }
        self.logic(EOR, x(t)?, XFP, native, X17)?;
        self.logic(EOR, X17, X30, native, X16)?;
        // 1 store pair: the return loads both with 1 load pair (`push_site` of the VM).
        self.put(e::stp(
            x(t)?,
            X17,
            x(place)?,
            i64::from(fp),
            PairMode::Offset,
        ))?;
        self.mov(VM_FP, place)?;
        self.add_imm(entry, direct)?;
        self.put(e::br(x(entry)?))
    }
    fn untag_native(&mut self, r: Gp, offset: u64) -> MachResult {
        self.logic(EOR, x(r)?, x(r)?, offset, X17)
    }

    fn load_data(&mut self, p: Place) -> MachResult {
        let (rn, o) = self.base(p)?;
        self.mem(true, XDATA, rn, o)
    }

    // ---- int32 ----

    fn int32(&mut self, op: Int32Op, dst: Gp, a: Gp, b: Src, leave: Option<Label>) -> MachResult {
        let leave = leave.ok_or(MachError::Range);
        let (rd, ra) = (x(dst)?, x(a)?);
        match (op, b) {
            (Int32Op::And | Int32Op::Or | Int32Op::Xor, _) => self.bits(op, dst, a, b),
            (Int32Op::Shl, Src::Reg(b)) => self.put(n::lslv_w(dst, a, b)),
            (Int32Op::Shl, Src::Imm(i)) => self.put(e::lsl_w_imm(rd, ra, i as u32 & 31)),
            (Int32Op::Sar, Src::Reg(b)) => self.put(n::asrv_w(dst, a, b)),
            (Int32Op::Sar, Src::Imm(i)) => self.put(e::asr_w_imm(rd, ra, i as u32 & 31)),
            (Int32Op::Shr, Src::Reg(b)) => {
                self.put(e::lsrv_w(rd, ra, x(b)?))?;
                self.put(e::tst_bit(rd, 31))?;
                self.b(Flag::Ne, leave?)
            }
            (Int32Op::Shr, Src::Imm(i)) if i & 31 == 0 => {
                self.put(e::tst_bit(ra, 31))?;
                self.b(Flag::Ne, leave?)?;
                self.copy_reg(rd, ra)
            }
            (Int32Op::Shr, Src::Imm(i)) => self.put(e::lsr_w_imm(rd, ra, i as u32 & 31)),
            (Int32Op::Add | Int32Op::Sub, _) => {
                let add = op == Int32Op::Add;
                match b {
                    Src::Reg(b) if add => self.put(e::adds_w(rd, ra, x(b)?)),
                    Src::Reg(b) => self.put(e::subs_w(rd, ra, x(b)?)),
                    Src::Imm(i @ -0xfff..=0xfff) => {
                        let form: fn(Reg, Reg, u32, bool) -> Result<u32, EncError> =
                            if add == (i >= 0) {
                                e::adds_w_imm
                            } else {
                                e::subs_w_imm
                            };
                        self.put(form(rd, ra, i.unsigned_abs(), false))
                    }
                    Src::Imm(i) => {
                        self.imm(X17, u64::from(i as u32))?;
                        let form = if add { e::adds_w } else { e::subs_w };
                        self.put(form(rd, ra, X17))
                    }
                }?;
                self.b(Flag::Vs, leave?)
            }
            (Int32Op::Min | Int32Op::Max | Int32Op::Imul, _) => {
                let b = match b {
                    Src::Reg(b) => b,
                    Src::Imm(i) => {
                        self.imm(X17, u64::from(i as u32))?;
                        G17
                    }
                };
                if op == Int32Op::Imul {
                    return self.put(n::mul_w(dst, a, b));
                }
                self.put(e::cmp_w(ra, x(b)?))?;
                let first = if op == Int32Op::Min {
                    Flag::Lt
                } else {
                    Flag::Gt
                };
                self.put(n::csel(dst, a, b, first))
            }
            (Int32Op::Mul | Int32Op::MulWide | Int32Op::MulZero, _) => {
                self.mul(op, dst, a, b, leave?)
            }
            (Int32Op::MulIn | Int32Op::MulLow, _) => {
                let b = self.other(b)?;
                self.put(n::mul_w(dst, a, b))
            }
            (
                Int32Op::AddIn | Int32Op::SubIn | Int32Op::AddLow | Int32Op::SubLow,
                Src::Imm(i @ -0xfff..=0xfff),
            ) => {
                let add = (op.checked() == Int32Op::Add) == (i >= 0);
                let form = if add { e::add_w_imm } else { e::sub_w_imm };
                self.put(form(rd, ra, i.unsigned_abs(), false))
            }
            (Int32Op::AddIn | Int32Op::AddLow, _) => {
                let b = self.other(b)?;
                self.put(e::add_w(rd, ra, x(b)?))
            }
            (Int32Op::SubIn | Int32Op::SubLow, _) => {
                let b = self.other(b)?;
                self.put(e::sub_w(rd, ra, x(b)?))
            }
            (Int32Op::ShrIn, Src::Reg(b)) => self.put(e::lsrv_w(rd, ra, x(b)?)),
            (Int32Op::ShrIn, Src::Imm(i)) => self.put(e::lsr_w_imm(rd, ra, i as u32 & 31)),
            // Of a value that is not negative.
            (Int32Op::ModIn, Src::Imm(i)) if (i as u32).is_power_of_two() && i > 1 => {
                self.bits(Int32Op::And, dst, a, Src::Imm(i - 1))
            }
            (Int32Op::ModIn, _) => {
                let b = self.other(b)?;
                self.put(n::sdiv_w(G16, a, b))?;
                self.put(n::msub_w(dst, G16, b, a))
            }
            // The quotient by a power of 2 of a number that it divides is a shift.
            (Int32Op::Div, Src::Imm(i @ 2..)) if i & (i - 1) == 0 => {
                self.put(e::and_imm(X17, ra, i as u64 - 1))?;
                self.bz(e::cbnz_w(X17, 0), leave?)?;
                self.int32(
                    Int32Op::Sar,
                    dst,
                    a,
                    Src::Imm(i.trailing_zeros() as i32),
                    None,
                )
            }
            (Int32Op::Div, _) => self.div(dst, a, b, leave?),
            (Int32Op::Mod, _) => {
                let (ok, leave) = (self.new_label(), leave?);
                self.divide(a, b, leave)?;
                // A remainder 0 of a negative number is -0.
                self.bz(e::cbnz_w(X17, 0), ok)?;
                self.put(e::tst_bit(ra, 31))?;
                self.b(Flag::Ne, leave)?;
                self.bind(ok)?;
                self.copy_reg(rd, X17)
            }
        }
    }

    fn mul_zero(
        &mut self,
        dst: Gp,
        a: Gp,
        b: Gp,
        wide: Option<Label>,
        (zero, back): (Label, Label),
    ) -> MachResult {
        match wide {
            None => self.put(n::mul_w(G16, a, b))?,
            Some(wide) => {
                // The product fits if it is its own low half with the sign.
                self.put(e::smull(X16, x(a)?, x(b)?))?;
                self.put(n::sxtw(G17, G16))?;
                self.put(e::cmp(X16, X17, Shift::NONE))?;
                self.b(Flag::Ne, wide)?;
            }
        }
        self.bz(e::cbz_w(X16, 0), zero)?;
        self.bind(back)?;
        self.copy_reg(x(dst)?, X16)
    }

    fn br_negative(&mut self, a: Gp, b: Gp, to: Label) -> MachResult {
        self.put(e::orr(X17, x(a)?, x(b)?, Shift::NONE))?;
        self.put(e::tst_bit(X17, 31))?;
        self.b(Flag::Ne, to)
    }

    fn clz32(&mut self, dst: Gp, a: Gp) -> MachResult {
        self.put(n::clz_w(dst, a))
    }

    // ---- double ----

    fn float64(&mut self, op: FloatOp, dst: Fp, a: Fp, b: Fp) -> MachResult {
        let w = match op {
            FloatOp::Min => return self.put(n::fmin(dst, a, b)),
            FloatOp::Max => return self.put(n::fmax(dst, a, b)),
            FloatOp::Add => e::fadd,
            FloatOp::Sub => e::fsub,
            FloatOp::Mul => e::fmul,
            FloatOp::Div => e::fdiv,
        };
        let w = w(d(dst)?, d(a)?, d(b)?);
        self.asm.put32(w);
        Ok(())
    }

    fn fneg(&mut self, dst: Fp, a: Fp) -> MachResult {
        self.put(n::fneg(dst, a))
    }

    fn float_fn(&mut self, f: FloatFn, dst: Fp, a: Fp) -> MachResult {
        let skip = self.new_label();
        match f {
            FloatFn::Sqrt => self.put(n::fsqrt(dst, a)),
            FloatFn::Abs => self.put(n::fabs(dst, a)),
            FloatFn::Floor => self.put(n::frintm(dst, a)),
            FloatFn::Ceil => self.put(n::frintp(dst, a)),
            FloatFn::Trunc => self.put(n::frintz(dst, a)),
            FloatFn::Fround => {
                self.put(n::fcvt_sd(F31, a))?;
                self.put(n::fcvt_ds(dst, F31))
            }
            FloatFn::Round => {
                self.put(n::frintp(F31, a))?;
                self.fimm(F30, 0.5f64.to_bits())?;
                self.float64(FloatOp::Sub, F30, F31, F30)?;
                // Not above `a`, or a NaN.
                self.br_f64(Cond::Gt, F30, a, false, skip)?;
                self.fimm(F30, 1f64.to_bits())?;
                self.float64(FloatOp::Sub, F31, F31, F30)?;
                self.bind(skip)?;
                self.put(n::fmov(dst, F31))
            }
            FloatFn::Sign => {
                self.put(n::fmov(F31, a))?;
                // 0 and a NaN are their own sign. The constants keep the flags.
                self.put(n::fcmp_zero(a))?;
                self.b(Flag::Eq, skip)?;
                self.b(Flag::Vs, skip)?;
                self.fimm(F31, 1f64.to_bits())?;
                self.b(Flag::Gt, skip)?;
                self.fimm(F31, (-1f64).to_bits())?;
                self.bind(skip)?;
                self.put(n::fmov(dst, F31))
            }
        }
    }

    fn int32_to_f64(&mut self, dst: Fp, src: Gp) -> MachResult {
        self.put(e::scvtf_dw(d(dst)?, x(src)?))
    }

    fn truncate_f64(&mut self, dst: Gp, src: Fp, leave: Label) -> MachResult {
        self.fcmp(src, src)?;
        self.b(Flag::Vs, leave)?;
        self.put(n::fcvtzs_x(G16, src))?;
        // Only the two ends of the 64 bits give 2^63 - 1 here, and 1 more has no 64-bit form.
        self.put(e::eor(X17, X16, X16, Shift::Asr(63)))?;
        self.put(e::adds_imm(XZR, X17, 1, false))?;
        self.b(Flag::Vs, leave)?;
        self.copy_reg(x(dst)?, X16)
    }

    fn f64_to_int32(&mut self, dst: Gp, src: Fp, leave: Label) -> MachResult {
        let ok = self.new_label();
        self.put(e::fcvtzs_wd(X16, d(src)?))?;
        self.put(e::scvtf_dw(d(F31)?, X16))?;
        self.fcmp(F31, src)?;
        self.b(Flag::Ne, leave)?;
        self.bz(e::cbnz_w(X16, 0), ok)?;
        // -0 is no int32.
        self.put(e::fmov_xd(X17, d(src)?))?;
        self.bz(e::cbnz(X17, 0), leave)?;
        self.bind(ok)?;
        self.copy_reg(x(dst)?, X16)
    }

    // ---- typed arrays ----

    fn uint32_to_f64(&mut self, dst: Fp, src: Gp) -> MachResult {
        self.put(n::ucvtf_dw(dst, src))
    }

    fn clamp_to_uint8(&mut self, dst: Gp, src: Fp) -> MachResult {
        // The nearest end of int32 for a number outside, and 0 for a NaN.
        self.put(n::fcvtns_w(dst, src))?;
        self.int32(Int32Op::Max, dst, dst, Src::Imm(0), None)?;
        self.int32(Int32Op::Min, dst, dst, Src::Imm(255), None)
    }

    /// An index goes through `uxtw` each time.
    fn prove_clean(&mut self, _: Index) -> MachResult {
        Ok(())
    }

    fn view_load(&mut self, ty: ViewType, to: Bits, data: Gp, index: Index) -> MachResult {
        let index = index.reg;
        match (ty, to) {
            (ViewType::Float32, Bits::Fp(to)) => {
                self.put(n::ldr_s_uxtw(to, data, index))?;
                self.put(n::fcvt_ds(to, to))
            }
            (ViewType::Float64, Bits::Fp(to)) => self.put(n::ldr_d_uxtw(to, data, index)),
            (_, Bits::Gp(to)) => {
                let form = match ty {
                    ViewType::Int8 => n::ldrsb_uxtw,
                    ViewType::Uint8 | ViewType::Uint8Clamped => n::ldrb_uxtw,
                    ViewType::Int16 => n::ldrsh_uxtw,
                    ViewType::Uint16 => n::ldrh_uxtw,
                    ViewType::Int32 | ViewType::Uint32 => n::ldr_w_uxtw,
                    ViewType::Float32 | ViewType::Float64 => return Err(MachError::Range),
                };
                self.put(form(to, data, index))
            }
            _ => Err(MachError::Range),
        }
    }

    fn view_store(&mut self, ty: ViewType, from: Bits, data: Gp, index: Index) -> MachResult {
        let index = index.reg;
        match (ty, from) {
            (ViewType::Float32, Bits::Fp(from)) => {
                self.put(n::fcvt_sd(F31, from))?;
                self.put(n::str_s_uxtw(F31, data, index))
            }
            (ViewType::Float64, Bits::Fp(from)) => self.put(n::str_d_uxtw(from, data, index)),
            (_, Bits::Gp(from)) => {
                let form = match ty.shift() {
                    0 => n::strb_uxtw,
                    1 => n::strh_uxtw,
                    2 if ty != ViewType::Float32 => n::str_w_uxtw,
                    _ => return Err(MachError::Range),
                };
                self.put(form(from, data, index))
            }
            _ => Err(MachError::Range),
        }
    }

    fn view_store_nan(&mut self, ty: ViewType, data: Gp, index: Index) -> MachResult {
        self.fimm(F30, f64::NAN.to_bits())?;
        self.view_store(ty, Bits::Fp(F30), data, index)
    }

    fn view_slice(&mut self, dst: Gp, data: Gp, base: Gp, shift: u8) -> MachResult {
        self.put(n::add_sxtw(dst, data, base, shift))
    }

    fn div_magic(&mut self, dst: Gp, u: Gp) -> MachResult {
        // `m = ((1u64 << 62) + (u as u64) - 1) / (u as u64)` for proven `u >= 1`.
        self.put(n::mov_w(G17, u))?;
        self.imm64(G16, (1u64 << 62) - 1)?;
        self.put(e::add(X16, X16, X17, Shift::NONE))?;
        self.put(n::udiv(dst, G16, G17))
    }

    fn mod_magic(&mut self, dst: Gp, j: Gp, u: Gp, m: Gp) -> MachResult {
        // `q = umulh((j as u64) << 2, m)`; `dst = j - q * u`.
        self.put(n::mov_w(G16, j))?;
        self.put(e::lsl_imm(X16, X16, 2))?;
        self.put(n::umulh(G16, G16, m))?;
        self.put(n::msub_w(dst, G16, u, j))
    }

    // ---- checks ----

    fn check_int32(&mut self, dst: Gp, src: Gp, leave: Label) -> MachResult {
        self.br_is_int32(src, false, leave)?;
        self.mov(dst, src)
    }

    fn check_number(&mut self, dst: Fp, src: Gp, leave: Label) -> MachResult {
        let done = self.new_label();
        // The sum is the bits of a double, and it has a carry for each number.
        self.tag()?;
        self.put(e::adds(X16, x(src)?, X17, Shift::NONE))?;
        self.b(Flag::Lo, leave)?;
        self.put(e::fmov_dx(d(dst)?, X16))?;
        self.put(e::cmp(x(src)?, X17, Shift::NONE))?;
        self.b(Flag::Lo, done)?;
        self.put(e::scvtf_dw(d(dst)?, x(src)?))?;
        self.bind(done)
    }

    fn check_bool(&mut self, dst: Gp, src: Gp, leave: Label) -> MachResult {
        let low = bool_base(&self.v)?;
        self.put(e::sub_imm(X17, x(src)?, low, false))?;
        self.put(e::cmp_imm(X17, 1, false))?;
        self.b(Flag::Hi, leave)?;
        self.put(e::mov(x(dst)?, X17))
    }

    fn check_cell(&mut self, src: Gp, leave: Label) -> MachResult {
        self.logic(ANDS, XZR, x(src)?, self.v.not_cell_mask, X17)?;
        self.b(Flag::Ne, leave)
    }

    fn truncate_number(&mut self, dst: Gp, src: Gp, leave: Label) -> MachResult {
        let (int, done) = (self.new_label(), self.new_label());
        self.tag()?;
        self.put(e::cmp(x(src)?, X17, Shift::NONE))?;
        self.b(Flag::Hs, int)?;
        self.put(e::adds(X16, x(src)?, X17, Shift::NONE))?;
        self.b(Flag::Lo, leave)?;
        self.put(e::fmov_dx(d(F31)?, X16))?;
        self.truncate_f64(dst, F31, leave)?;
        self.jmp(done)?;
        self.bind(int)?;
        self.mov(dst, src)?;
        self.bind(done)
    }

    // ---- compare ----

    fn br_int32(&mut self, cond: Cond, a: Gp, b: Src, yes: Label) -> MachResult {
        match (cond, b) {
            (Cond::Eq, Src::Imm(0)) => self.bz(e::cbz_w(x(a)?, 0), yes),
            (Cond::Ne, Src::Imm(0)) => self.bz(e::cbnz_w(x(a)?, 0), yes),
            _ => {
                self.cmp32(a, b)?;
                self.b(signed(cond), yes)
            }
        }
    }

    fn set_int32(&mut self, dst: Gp, cond: Cond, a: Gp, b: Src) -> MachResult {
        self.cmp32(a, b)?;
        self.put(n::cset_w(dst, signed(cond)))
    }

    fn br_f64(&mut self, cond: Cond, a: Fp, b: Fp, when: bool, to: Label) -> MachResult {
        self.fcmp(a, b)?;
        let c = ordered(cond);
        self.b(if when { c } else { not(c) }, to)
    }

    fn br_nan(&mut self, a: Fp, to: Label) -> MachResult {
        self.fcmp(a, a)?;
        self.b(Flag::Vs, to)
    }

    fn set_f64(&mut self, dst: Gp, cond: Cond, a: Fp, b: Fp) -> MachResult {
        self.fcmp(a, b)?;
        self.put(n::cset_w(dst, ordered(cond)))
    }

    fn br_eq64(&mut self, a: Gp, b: Src64, when: bool, to: Label) -> MachResult {
        if b == Src64::Imm(0) {
            let w = if when { e::cbz } else { e::cbnz };
            return self.bz(w(x(a)?, 0), to);
        }
        self.cmp64(a, b)?;
        self.b(if when { Flag::Eq } else { Flag::Ne }, to)
    }

    fn set_eq64(&mut self, dst: Gp, a: Gp, b: Src64) -> MachResult {
        self.cmp64(a, b)?;
        self.put(n::cset_w(dst, Flag::Eq))
    }

    fn br_bool(&mut self, a: Gp, when: bool, to: Label) -> MachResult {
        let w = if when { e::cbnz_w } else { e::cbz_w };
        self.bz(w(x(a)?, 0), to)
    }

    fn not_bool(&mut self, dst: Gp, a: Gp) -> MachResult {
        self.put(e::eor_imm(x(dst)?, x(a)?, 1))
    }

    fn set_truthy_f64(&mut self, dst: Gp, a: Fp) -> MachResult {
        // Below 0 or above 0; a NaN is neither.
        self.put(n::fcmp_zero(a))?;
        self.put(n::cset_w(G16, Flag::Mi))?;
        self.put(n::cset_w(G17, Flag::Gt))?;
        self.put(n::orr_w(dst, G16, G17))
    }

    fn br_is_int32(&mut self, v: Gp, when: bool, to: Label) -> MachResult {
        self.imm(X17, self.v.int32_tag)?;
        self.put(e::cmp(x(v)?, X17, Shift::NONE))?;
        self.b(if when { Flag::Hs } else { Flag::Lo }, to)
    }

    fn br_index(&mut self, index: Gp, limit: Gp, out: Label) -> MachResult {
        self.put(e::cmp_w(x(index)?, x(limit)?))?;
        self.b(Flag::Hs, out)
    }

    fn br_byte(&mut self, p: Place, v: u8, when: bool, to: Label) -> MachResult {
        self.load8(G17, p)?;
        self.put(e::cmp_imm(X17, u32::from(v), false))?;
        self.b(if when { Flag::Eq } else { Flag::Ne }, to)
    }

    fn br_byte_above(&mut self, p: Place, v: u8, when: bool, to: Label) -> MachResult {
        self.load8(G17, p)?;
        self.put(e::cmp_imm(X17, u32::from(v), false))?;
        self.b(if when { Flag::Hi } else { Flag::Ls }, to)
    }

    fn br_none32(&mut self, p: Place, any: &[u32], out: Label) -> MachResult {
        let (last, first) = any.split_last().ok_or(MachError::Range)?;
        self.load32(G16, p)?;
        let good = self.new_label();
        for &v in first {
            self.cmp32(G16, Src::Imm(v as i32))?;
            self.b(Flag::Eq, good)?;
        }
        self.cmp32(G16, Src::Imm(*last as i32))?;
        self.b(Flag::Ne, out)?;
        self.bind(good)
    }

    fn br_none_ic(&mut self, p: Place, any: &[u32], out: Label) -> MachResult {
        let (last, first) = any.split_last().ok_or(MachError::Range)?;
        self.load32(G16, p)?;
        let good = self.new_label();
        for &w in first {
            self.load_ic(G17, w)?;
            self.cmp32(G16, Src::Reg(G17))?;
            self.b(Flag::Eq, good)?;
        }
        self.load_ic(G17, *last)?;
        self.cmp32(G16, Src::Reg(G17))?;
        self.b(Flag::Ne, out)?;
        self.bind(good)
    }

    fn br_number(&mut self, v: Gp, when: bool, to: Label) -> MachResult {
        // The sum of [`Mach::check_number`]: it has a carry for each number.
        self.tag()?;
        self.put(e::adds(XZR, x(v)?, X17, Shift::NONE))?;
        self.b(if when { Flag::Hs } else { Flag::Lo }, to)
    }

    fn br_not_in_mask(&mut self, a: Gp, mask: u32, out: Label) -> MachResult {
        if mask.is_power_of_two() {
            self.put(e::cmp_w_imm(x(a)?, mask.trailing_zeros(), false))?;
            return self.b(Flag::Ne, out);
        }
        self.imm(X17, u64::from(mask))?;
        self.put(e::lsrv_w(X17, X17, x(a)?))?;
        self.put(e::tst_bit(X17, 0))?;
        self.b(Flag::Eq, out)
    }

    // ---- box ----

    fn box_int32(&mut self, dst: Gp, src: Gp) -> MachResult {
        self.put(n::mov_w(G17, src))?;
        self.box_low(x(dst)?, X17)
    }

    fn box_f64(&mut self, dst: Gp, src: Fp) -> MachResult {
        self.box_double(x(dst)?, src)
    }

    fn box_bool(&mut self, dst: Gp, src: Gp) -> MachResult {
        let low = bool_base(&self.v)?;
        self.put(e::adds_w_imm(x(dst)?, x(src)?, low, false))
    }

    fn store_boxed(&mut self, form: Repr, from: Bits, to: Place) -> MachResult {
        match (form, from) {
            (Repr::Tagged, Bits::Gp(r)) => return self.store64(r, to),
            (Repr::Tagged, Bits::At(p)) => return self.copy(to, p),
            (Repr::Int32, Bits::Gp(r)) => {
                self.put(n::mov_w(G16, r))?;
                self.logic(ORR, X16, X16, self.v.int32_tag, X17)?;
            }
            (Repr::Bool, Bits::Gp(r)) => self.box_bool(G16, r)?,
            (Repr::Int32 | Repr::Bool, Bits::At(p)) => {
                self.load32(G16, p)?;
                return self.store_boxed(form, Bits::Gp(G16), to);
            }
            (Repr::Float64, Bits::Fp(f)) => self.box_double(X16, f)?,
            (Repr::Float64, Bits::At(p)) => {
                self.fload(FSCRATCH[0], p)?;
                self.box_double(X16, FSCRATCH[0])?;
            }
            _ => return Err(MachError::Range),
        }
        self.store64(G16, to)
    }

    fn load_unboxed(&mut self, form: Repr, to: Bits, from: Place) -> MachResult {
        match (form, to) {
            (Repr::Tagged, Bits::Gp(r)) => self.load64(r, from),
            (Repr::Int32, Bits::Gp(r)) => self.load32(r, from),
            (Repr::Bool, Bits::Gp(r)) => {
                let low = bool_base(&self.v)?;
                self.load32(r, from)?;
                self.put(e::sub_imm(x(r)?, x(r)?, low, false))
            }
            (Repr::Float64, Bits::Fp(f)) => {
                self.load64(G16, from)?;
                self.number(f)
            }
            // The Value of an int32 is the int32 with junk in the high half (rule M4).
            (Repr::Tagged | Repr::Int32, Bits::At(p)) => self.copy(p, from),
            (Repr::Bool, Bits::At(p)) => {
                self.load_unboxed(form, Bits::Gp(G16), from)?;
                self.store64(G16, p)
            }
            (Repr::Float64, Bits::At(p)) => {
                self.load_unboxed(form, Bits::Fp(FSCRATCH[0]), from)?;
                self.fstore(FSCRATCH[0], p)
            }
            _ => Err(MachError::Range),
        }
    }

    // ---- address ----

    fn add_signed(&mut self, r: Gp, by: i32) -> MachResult {
        if by >= 0 {
            return if by == 0 {
                Ok(())
            } else {
                self.add_imm(r, by as u32)
            };
        }
        self.imm(X17, i64::from(by) as u64)?;
        let r = x(r)?;
        self.put(e::add(r, r, X17, Shift::NONE))
    }

    fn add_imm(&mut self, r: Gp, imm: u32) -> MachResult {
        let r = x(r)?;
        if imm <= 0xfff {
            return self.put(e::add_imm(r, r, imm, false));
        }
        self.imm(X17, u64::from(imm))?;
        self.put(e::add(r, r, X17, Shift::NONE))
    }

    fn shape(&mut self, dst: Gp, cell: Gp, id: u32, align: u64) -> MachResult {
        self.load32(G16, Place::At(cell, id as i32))?;
        self.logic(AND, X17, x(cell)?, align.wrapping_neg(), X17)?;
        self.put(e::orr(x(dst)?, X17, X16, Shift::NONE))
    }

    fn field32(&mut self, dst: Gp, a: Gp, shift: u32, bits: u32) -> MachResult {
        self.put(e::lsr_w_imm(x(dst)?, x(a)?, shift))?;
        if shift + bits < 32 {
            self.put(e::and_imm(x(dst)?, x(dst)?, (1 << bits) - 1))?;
        }
        Ok(())
    }

    // ---- the runtime table ----

    fn call_rt(&mut self, entry: u32, off: u32, arg: RtArg) -> MachResult<u32> {
        match arg {
            RtArg::None => {}
            RtArg::Reg(r) => self.copy_reg(X3, x(r)?)?,
            RtArg::Imm(v) => self.imm(X3, v)?,
            RtArg::Pair(a, b) => {
                // The second one may be in the register of the first.
                self.put(e::mov(X16, x(b)?))?;
                self.copy_reg(X3, x(a)?)?;
                self.put(e::mov(X4, X16))?;
            }
            RtArg::Doubles(a, b) => {
                self.put(e::fmov_xd(X3, d(a)?))?;
                if let Some(b) = b {
                    self.put(e::fmov_xd(X4, d(b)?))?;
                }
            }
        }
        self.put(e::mov(X0, XCX))?;
        self.put(e::mov(X1, XFP))?;
        self.imm(X2, u64::from(off))?;
        self.call_entry(entry)
    }

    fn budget_dec(&mut self, budget: u32, poll: Label) -> MachResult {
        self.mem(true, X17, XCX, i64::from(budget))?;
        self.put(e::subs_imm(X17, X17, 1, false))?;
        self.mem(false, X17, XCX, i64::from(budget))?;
        self.b(Flag::Le, poll)
    }

    fn alloc_cell(&mut self, room: &Room, dst: Gp, temps: (Gp, Gp), slow: Label) -> MachResult {
        let (rd, t, u) = (x(dst)?, x(temps.0)?, x(temps.1)?);
        self.put(e::ldr(X17, XCX, i64::from(room.heap)))?;
        self.put(e::ldr(t, X17, i64::from(room.cursor)))?;
        self.put(e::ldr(u, X17, i64::from(room.limit)))?;
        self.put(e::add_imm(X16, t, room.size, false))?;
        self.put(e::cmp(X16, u, Shift::NONE))?;
        self.b(Flag::Hi, slow)?;
        self.put(e::str(X16, X17, i64::from(room.cursor)))?;
        self.put(e::mov(rd, t))?;
        // The word of its bit: 64 bits stand for 512 bytes.
        let inside = (1u64 << room.page) - 1;
        self.put(e::and_imm(t, rd, !inside))?;
        self.put(e::lsr_imm(u, rd, 9))?;
        self.put(e::and_imm(u, u, inside >> 9))?;
        self.put(e::add(t, t, u, Shift::Lsl(3)))?;
        self.put(e::ldr(X16, t, i64::from(room.bits)))?;
        self.put(e::lsr_imm(u, rd, 3))?;
        self.imm(X17, 1)?;
        self.put(n::lslv(G17, G17, temps.1))?;
        self.put(e::orr(X16, X16, X17, Shift::NONE))?;
        self.put(e::str(X16, t, i64::from(room.bits)))
    }

    fn count_down(&mut self, dst: Gp, src: Gp, poll: Label) -> MachResult {
        self.put(e::subs_imm(x(dst)?, x(src)?, 1, false))?;
        self.b(Flag::Le, poll)
    }

    fn chunk_end(
        &mut self,
        dst: Gp,
        i: Gp,
        limit: Gp,
        budget: Gp,
        _temp: Option<Gp>,
    ) -> MachResult {
        let clamped = self.new_label();
        self.put(n::sxtw(G16, limit))?;
        self.put(n::sxtw(G17, i))?;
        self.put(e::sub(X16, X16, X17, Shift::NONE))?;
        // Clamp rem <= 4096 (H23 bounded stretch).
        self.put(e::movz(X17, 4096, 0))?;
        self.put(e::cmp(X16, X17, Shift::NONE))?;
        self.b(Flag::Le, clamped)?;
        self.put(e::mov(X16, X17))?;
        self.bind(clamped)?;
        // x17 = if budget > 0 { budget } else { 1 }
        self.put(e::movz(X17, 1, 0))?;
        self.put(e::cmp_imm(x(budget)?, 0, false))?;
        self.put(n::csel(G17, budget, G17, Flag::Gt))?;
        // x16 = min(x16, x17)
        self.put(e::cmp(X16, X17, Shift::NONE))?;
        self.put(n::csel(G16, G16, G17, Flag::Le))?;
        self.put(e::add_w(x(dst)?, x(i)?, X16))
    }

    fn chunk_budget(
        &mut self,
        dst: Gp,
        i: Gp,
        end: Gp,
        budget: Gp,
        _temp: Option<Gp>,
    ) -> MachResult {
        self.put(n::sxtw(G16, end))?;
        self.put(n::sxtw(G17, i))?;
        self.put(e::sub(X16, X16, X17, Shift::NONE))?;
        self.put(e::sub(x(dst)?, x(budget)?, X16, Shift::NONE))
    }

    fn chunk_poll(&mut self, dst: Gp, src: Gp, poll: Label) -> MachResult {
        self.mov(dst, src)?;
        self.put(e::cmp_imm(x(dst)?, 0, false))?;
        self.b(Flag::Le, poll)
    }

    fn chunk_base(&mut self, dst: Gp, i: Gp, budget: Gp) -> MachResult {
        self.put(n::sxtw(G16, i))?;
        self.put(e::add(x(dst)?, x(budget)?, X16, Shift::NONE))
    }

    fn chunk_store(&mut self, base: Gp, i: Gp, budget: u32, _temp: Option<Gp>) -> MachResult {
        self.put(n::sxtw(G16, i))?;
        self.put(e::sub(X16, x(base)?, X16, Shift::NONE))?;
        self.store64(G16, Place::Cx(budget))
    }

    fn exit_chunk_store(&mut self, base: ExitLoc, iv: ExitLoc, budget: u32) -> MachResult {
        match base {
            ExitLoc::Reg(r) => self.mov(G16, r)?,
            ExitLoc::Spill(k) => self.load64(G16, Place::Spill(k))?,
            ExitLoc::Frame(off) => self.load64(G16, Place::Frame(off))?,
        }
        match iv {
            ExitLoc::Reg(r) => self.put(n::sxtw(G17, r))?,
            ExitLoc::Spill(k) => {
                self.load32(G17, Place::Spill(k))?;
                self.put(n::sxtw(G17, G17))?;
            }
            ExitLoc::Frame(off) => {
                self.load32(G17, Place::Frame(off))?;
                self.put(n::sxtw(G17, G17))?;
            }
        }
        self.put(e::sub(X16, X16, X17, Shift::NONE))?;
        self.store64(G16, Place::Cx(budget))
    }

    fn simd_f64(
        &mut self,
        plan: SimdF64,
        iv: Gp,
        end: Gp,
        free_gp: &[Gp],
        free_fp: &[Fp],
        scalar: Label,
    ) -> MachResult {
        let need_gp = match plan {
            SimdF64::Binary { a, b, dst, .. } if a != dst && b != dst && a != b => 4,
            _ => 3,
        };
        if free_gp.len() < need_gp || free_fp.len() < 3 {
            return Ok(());
        }
        let (r_lim, p_dst, p_src) = (free_gp[0], free_gp[1], free_gp[2]);
        let (v0, v1, v_scale) = (free_fp[0], free_fp[1], free_fp[2]);
        let check_alias = |this: &mut Self, dst: Gp, src: Gp| -> MachResult {
            if dst == src {
                return Ok(());
            }
            let ok = this.new_label();
            this.put(e::cmp(x(dst)?, x(src)?, Shift::NONE))?;
            this.b(Flag::Eq, ok)?;
            this.put(e::sub(X16, x(dst)?, x(src)?, Shift::NONE))?;
            this.put(e::add_imm(X16, X16, 31, false))?;
            this.put(e::cmp_imm(X16, 63, false))?;
            this.b(Flag::Lo, scalar)?;
            this.bind(ok)
        };
        match plan {
            SimdF64::MulDstAddSrc { dst, src, .. }
            | SimdF64::AddDstMulSrc { dst, src, .. }
            | SimdF64::Scale { dst, src, .. } => check_alias(self, dst, src)?,
            SimdF64::Binary { dst, a, b, .. } => {
                check_alias(self, dst, a)?;
                check_alias(self, dst, b)?;
            }
        }
        // Require >= 4 elements remaining.
        self.put(n::sxtw(G16, end))?;
        self.put(n::sxtw(G17, iv))?;
        self.put(e::sub(X16, X16, X17, Shift::NONE))?;
        self.put(e::cmp_imm(X16, 4, false))?;
        self.b(Flag::Lt, scalar)?;
        self.put(n::mov_w(iv, iv))?;
        self.put(e::sub_w_imm(x(r_lim)?, x(end)?, 4, false))?;
        let sh3 = Shift::Lsl(3);
        let (dst_reg, src_a, src_b) = match plan {
            SimdF64::MulDstAddSrc {
                dst, src, scale, ..
            }
            | SimdF64::AddDstMulSrc {
                dst, src, scale, ..
            }
            | SimdF64::Scale {
                dst, src, scale, ..
            } => {
                self.put(n::dup_2d_v(v_scale, scale))?;
                self.put(e::add(x(p_dst)?, x(dst)?, x(iv)?, sh3))?;
                let ps = if src == dst {
                    p_dst
                } else {
                    self.put(e::add(x(p_src)?, x(src)?, x(iv)?, sh3))?;
                    p_src
                };
                (p_dst, ps, None)
            }
            SimdF64::Binary { dst, a, b, .. } => {
                self.put(e::add(x(p_dst)?, x(dst)?, x(iv)?, sh3))?;
                let pa = if a == dst {
                    p_dst
                } else {
                    self.put(e::add(x(p_src)?, x(a)?, x(iv)?, sh3))?;
                    p_src
                };
                let pb = if b == dst {
                    p_dst
                } else if b == a {
                    pa
                } else {
                    let p_b = if pa == p_src { free_gp[3] } else { p_src };
                    self.put(e::add(x(p_b)?, x(b)?, x(iv)?, sh3))?;
                    p_b
                };
                (p_dst, pa, Some(pb))
            }
        };
        let loop_top = self.new_label();
        self.bind(loop_top)?;
        match plan {
            SimdF64::MulDstAddSrc { sub, dst_first, .. } => {
                self.put(n::ldr_q(v0, dst_reg, 0))?;
                self.put(n::ldr_q(v1, dst_reg, 16))?;
                self.put(n::fmul_2d(v0, v0, v_scale))?;
                self.put(n::fmul_2d(v1, v1, v_scale))?;
                self.put(n::ldr_q(F30, src_a, 0))?;
                self.put(n::ldr_q(F31, src_a, 16))?;
                if !sub {
                    self.put(n::fadd_2d(v0, v0, F30))?;
                    self.put(n::fadd_2d(v1, v1, F31))?;
                } else if dst_first {
                    self.put(n::fsub_2d(v0, v0, F30))?;
                    self.put(n::fsub_2d(v1, v1, F31))?;
                } else {
                    self.put(n::fsub_2d(v0, F30, v0))?;
                    self.put(n::fsub_2d(v1, F31, v1))?;
                }
            }
            SimdF64::AddDstMulSrc { sub, dst_first, .. } => {
                self.put(n::ldr_q(v0, src_a, 0))?;
                self.put(n::ldr_q(v1, src_a, 16))?;
                self.put(n::fmul_2d(v0, v0, v_scale))?;
                self.put(n::fmul_2d(v1, v1, v_scale))?;
                self.put(n::ldr_q(F30, dst_reg, 0))?;
                self.put(n::ldr_q(F31, dst_reg, 16))?;
                if !sub {
                    self.put(n::fadd_2d(v0, F30, v0))?;
                    self.put(n::fadd_2d(v1, F31, v1))?;
                } else if dst_first {
                    self.put(n::fsub_2d(v0, F30, v0))?;
                    self.put(n::fsub_2d(v1, F31, v1))?;
                } else {
                    self.put(n::fsub_2d(v0, v0, F30))?;
                    self.put(n::fsub_2d(v1, v1, F31))?;
                }
            }
            SimdF64::Binary { op, .. } => {
                let pb = src_b.ok_or(MachError::Range)?;
                self.put(n::ldr_q(v0, src_a, 0))?;
                self.put(n::ldr_q(v1, src_a, 16))?;
                self.put(n::ldr_q(F30, pb, 0))?;
                self.put(n::ldr_q(F31, pb, 16))?;
                match op {
                    FloatOp::Add => {
                        self.put(n::fadd_2d(v0, v0, F30))?;
                        self.put(n::fadd_2d(v1, v1, F31))?;
                    }
                    FloatOp::Sub => {
                        self.put(n::fsub_2d(v0, v0, F30))?;
                        self.put(n::fsub_2d(v1, v1, F31))?;
                    }
                    FloatOp::Mul => {
                        self.put(n::fmul_2d(v0, v0, F30))?;
                        self.put(n::fmul_2d(v1, v1, F31))?;
                    }
                    _ => return Err(MachError::Range),
                }
            }
            SimdF64::Scale { op, src_first, .. } => {
                self.put(n::ldr_q(v0, src_a, 0))?;
                self.put(n::ldr_q(v1, src_a, 16))?;
                match op {
                    FloatOp::Add => {
                        self.put(n::fadd_2d(v0, v0, v_scale))?;
                        self.put(n::fadd_2d(v1, v1, v_scale))?;
                    }
                    FloatOp::Sub if src_first => {
                        self.put(n::fsub_2d(v0, v0, v_scale))?;
                        self.put(n::fsub_2d(v1, v1, v_scale))?;
                    }
                    FloatOp::Sub => {
                        self.put(n::fsub_2d(v0, v_scale, v0))?;
                        self.put(n::fsub_2d(v1, v_scale, v1))?;
                    }
                    FloatOp::Mul => {
                        self.put(n::fmul_2d(v0, v0, v_scale))?;
                        self.put(n::fmul_2d(v1, v1, v_scale))?;
                    }
                    _ => return Err(MachError::Range),
                }
            }
        }
        // Canonical NaN check across all 4 lanes before storing.
        self.put(n::fcmeq_2d(F30, v0, v0))?;
        self.put(n::fcmeq_2d(F31, v1, v1))?;
        self.put(n::and_16b(F30, F30, F31))?;
        self.put(n::fmov_xd(G16, F30))?;
        self.put(n::umov_d1(G17, F30))?;
        self.put(e::and(X16, X16, X17, Shift::NONE))?;
        self.put(e::cmp_imm(X16, 0, false))?;
        self.b(Flag::Eq, scalar)?;
        self.put(n::str_q(v0, dst_reg, 0))?;
        self.put(n::str_q(v1, dst_reg, 16))?;
        self.put(e::add_imm(x(dst_reg)?, x(dst_reg)?, 32, false))?;
        if src_a != dst_reg {
            self.put(e::add_imm(x(src_a)?, x(src_a)?, 32, false))?;
        }
        if let Some(pb) = src_b
            && pb != dst_reg
            && pb != src_a
        {
            self.put(e::add_imm(x(pb)?, x(pb)?, 32, false))?;
        }
        self.put(e::add_w_imm(x(iv)?, x(iv)?, 4, false))?;
        self.put(e::cmp_w(x(iv)?, x(r_lim)?))?;
        self.b(Flag::Le, loop_top)
    }

    fn simd_u8_reduce(
        &mut self,
        kind: U8Reduce,
        data: Gp,
        iv: Gp,
        end: Gp,
        acc: Bits,
        free_gp: &[Gp],
        _free_fp: &[Fp],
        scalar: Label,
    ) -> MachResult {
        let &[p_cur, r_lim, ..] = free_gp else {
            return Ok(());
        };
        // Require >= 16 bytes remaining.
        self.put(n::sxtw(G16, end))?;
        self.put(n::sxtw(G17, iv))?;
        self.put(e::sub(X16, X16, X17, Shift::NONE))?;
        self.put(e::cmp_imm(X16, 16, false))?;
        self.b(Flag::Lt, scalar)?;
        if let (U8Reduce::Sum { checked: true }, Bits::Gp(acc_gp)) = (kind, acc) {
            self.imm32(G16, i32::MAX - 4096 * 255)?;
            self.put(e::cmp_w(x(acc_gp)?, X16))?;
            self.b(Flag::Gt, scalar)?;
        }
        if let (U8Reduce::Sum { .. }, Bits::Fp(acc_fp)) = (kind, acc) {
            self.put(n::fmov_xd(G16, acc_fp))?;
            self.put(e::movz(X17, 0x8000, 48))?;
            self.put(e::cmp(X16, X17, Shift::NONE))?;
            self.b(Flag::Eq, scalar)?;
            self.put(n::fcvtzs_x(G16, acc_fp))?;
            self.put(n::scvtf_dx(F30, G16))?;
            self.fcmp(F30, acc_fp)?;
            self.b(Flag::Ne, scalar)?;
            self.put(e::movz(X17, 0x0010, 48))?; // 1 << 52
            self.put(e::add(X16, X16, X17, Shift::NONE))?;
            self.put(e::movz(X17, 0x0020, 48))?; // 1 << 53
            self.put(e::cmp(X16, X17, Shift::NONE))?;
            self.b(Flag::Hi, scalar)?;
        }
        self.put(n::mov_w(iv, iv))?;
        self.put(e::add(x(p_cur)?, x(data)?, x(iv)?, Shift::NONE))?;
        self.put(e::sub_w_imm(x(r_lim)?, x(end)?, 16, false))?;
        self.put(n::eor_16b(F30, F30, F30))?;
        let loop_top = self.new_label();
        match kind {
            U8Reduce::Xor => {
                let Bits::Gp(acc_gp) = acc else {
                    return Err(MachError::Range);
                };
                self.bind(loop_top)?;
                self.put(n::ldr_q(F31, p_cur, 0))?;
                self.put(n::eor_16b(F30, F30, F31))?;
                self.put(e::add_imm(x(p_cur)?, x(p_cur)?, 16, false))?;
                self.put(e::add_w_imm(x(iv)?, x(iv)?, 16, false))?;
                self.put(e::cmp_w(x(iv)?, x(r_lim)?))?;
                self.b(Flag::Le, loop_top)?;
                for shift in [8u8, 4, 2, 1] {
                    self.put(n::ext_16b(F31, F30, F30, shift))?;
                    self.put(n::eor_16b(F30, F30, F31))?;
                }
                self.put(n::umov_b0(G16, F30))?;
                self.put(n::eor_w(acc_gp, acc_gp, G16))
            }
            U8Reduce::Sum { .. } => {
                self.bind(loop_top)?;
                self.put(n::ldr_q(F31, p_cur, 0))?;
                self.put(n::uaddlp_8h(F31, F31))?;
                self.put(n::uadalp_4s(F30, F31))?;
                self.put(e::add_imm(x(p_cur)?, x(p_cur)?, 16, false))?;
                self.put(e::add_w_imm(x(iv)?, x(iv)?, 16, false))?;
                self.put(e::cmp_w(x(iv)?, x(r_lim)?))?;
                self.b(Flag::Le, loop_top)?;
                self.put(n::uaddlv_4s(F30, F30))?;
                self.put(n::fmov_xd(G16, F30))?;
                match acc {
                    Bits::Gp(acc_gp) => self.put(e::add_w(x(acc_gp)?, x(acc_gp)?, X16)),
                    Bits::Fp(acc_fp) => {
                        self.put(n::fcvtzs_x(G17, acc_fp))?;
                        self.put(e::add(X17, X17, X16, Shift::NONE))?;
                        self.put(n::scvtf_dx(acc_fp, G17))
                    }
                    Bits::At(_) => Err(MachError::Range),
                }
            }
        }
    }

    fn int53_iv_sum(
        &mut self,
        iv: Gp,
        end: Gp,
        acc: Fp,
        sub: bool,
        free_gp: &[Gp],
        scalar: Label,
    ) -> MachResult {
        let &[r_acc, r_i, r_lim, ..] = free_gp else {
            return Ok(());
        };
        // Require >= 4 iterations remaining.
        self.put(n::sxtw(r_lim, end))?;
        self.put(n::sxtw(r_i, iv))?;
        self.put(e::sub(X16, x(r_lim)?, x(r_i)?, Shift::NONE))?;
        self.put(e::cmp_imm(X16, 4, false))?;
        self.b(Flag::Lt, scalar)?;
        // Safe-Int53 pre-check on `acc`: exact integer, not -0.0, |acc| <= 2^52.
        self.put(n::fmov_xd(G16, acc))?;
        self.put(e::movz(X17, 0x8000, 48))?;
        self.put(e::cmp(X16, X17, Shift::NONE))?;
        self.b(Flag::Eq, scalar)?;
        self.put(n::fcvtzs_x(r_acc, acc))?;
        self.put(n::scvtf_dx(F30, r_acc))?;
        self.fcmp(F30, acc)?;
        self.b(Flag::Ne, scalar)?;
        self.put(e::movz(X17, 0x0010, 48))?; // 1 << 52
        self.put(e::add(X16, x(r_acc)?, X17, Shift::NONE))?;
        self.put(e::movz(X17, 0x0020, 48))?; // 1 << 53
        self.put(e::cmp(X16, X17, Shift::NONE))?;
        self.b(Flag::Hi, scalar)?;
        // 4x unrolled integer sum: sum_{k=0..3} (i + k) = 4*i + 6.
        self.put(e::sub_imm(x(r_lim)?, x(r_lim)?, 4, false))?;
        let loop_top = self.new_label();
        self.bind(loop_top)?;
        self.put(e::lsl_imm(X16, x(r_i)?, 2))?;
        self.put(e::add_imm(X16, X16, 6, false))?;
        if sub {
            self.put(e::sub(x(r_acc)?, x(r_acc)?, X16, Shift::NONE))?;
        } else {
            self.put(e::add(x(r_acc)?, x(r_acc)?, X16, Shift::NONE))?;
        }
        self.put(e::add_imm(x(r_i)?, x(r_i)?, 4, false))?;
        self.put(e::cmp(x(r_i)?, x(r_lim)?, Shift::NONE))?;
        self.b(Flag::Le, loop_top)?;
        self.put(n::mov_w(iv, r_i))?;
        self.put(n::scvtf_dx(acc, r_acc))
    }

    fn int53_mod_sum(
        &mut self,
        iv: Gp,
        end: Gp,
        u: Gp,
        acc: Fp,
        free_gp: &[Gp],
        scalar: Label,
    ) -> MachResult {
        let &[r_acc, r_rem, ..] = free_gp else {
            return Ok(());
        };
        // Require >= 1 iteration remaining (`iv < end`).
        self.put(e::cmp_w(x(iv)?, x(end)?))?;
        self.b(Flag::Ge, scalar)?;
        // Safe-Int53 pre-check on `acc`: exact integer, not -0.0, |acc| <= 2^52.
        self.put(n::fmov_xd(G16, acc))?;
        self.put(e::movz(X17, 0x8000, 48))?;
        self.put(e::cmp(X16, X17, Shift::NONE))?;
        self.b(Flag::Eq, scalar)?;
        self.put(n::fcvtzs_x(r_acc, acc))?;
        self.put(n::scvtf_dx(F30, r_acc))?;
        self.fcmp(F30, acc)?;
        self.b(Flag::Ne, scalar)?;
        self.put(e::movz(X17, 0x0010, 48))?; // 1 << 52
        self.put(e::add(X16, x(r_acc)?, X17, Shift::NONE))?;
        self.put(e::movz(X17, 0x0020, 48))?; // 1 << 53
        self.put(e::cmp(X16, X17, Shift::NONE))?;
        self.b(Flag::Hi, scalar)?;
        // Initial `r_rem = iv % u` (iv >= 0, u >= 1).
        self.put(n::mov_w(G16, iv))?;
        self.put(n::mov_w(G17, u))?;
        self.put(n::udiv(G16, G16, G17))?;
        self.put(n::msub_w(r_rem, G16, u, iv))?;
        self.put(e::movz(X16, 0, 0))?;
        let loop_top = self.new_label();
        let fast4 = self.new_label();
        let slow_one = self.new_label();
        let done = self.new_label();
        let finish = self.new_label();
        self.bind(loop_top)?;
        self.put(e::sub_w(X17, x(u)?, x(r_rem)?))?;
        self.put(e::cmp_w_imm(X17, 4, false))?;
        self.b(Flag::Lt, slow_one)?;
        self.put(e::sub_w(X17, x(end)?, x(iv)?))?;
        self.put(e::cmp_w_imm(X17, 4, false))?;
        self.b(Flag::Lt, slow_one)?;
        self.bind(fast4)?;
        self.put(e::lsl_imm(X17, x(r_rem)?, 2))?;
        self.put(e::add_imm(X17, X17, 6, false))?;
        self.put(e::add(x(r_acc)?, x(r_acc)?, X17, Shift::NONE))?;
        self.put(e::add_w_imm(x(r_rem)?, x(r_rem)?, 4, false))?;
        self.put(e::add_w_imm(x(iv)?, x(iv)?, 4, false))?;
        self.put(e::sub_w(X17, x(u)?, x(r_rem)?))?;
        self.put(e::cmp_w_imm(X17, 4, false))?;
        self.b(Flag::Lt, done)?;
        self.put(e::sub_w(X17, x(end)?, x(iv)?))?;
        self.put(e::cmp_w_imm(X17, 4, false))?;
        self.b(Flag::Ge, fast4)?;
        self.bind(done)?;
        self.put(e::cmp_w(x(r_rem)?, x(u)?))?;
        self.put(n::csel(r_rem, G16, r_rem, Flag::Eq))?;
        self.put(e::cmp_w(x(iv)?, x(end)?))?;
        self.b(Flag::Lt, loop_top)?;
        self.jmp(finish)?;
        self.bind(slow_one)?;
        self.put(e::add(x(r_acc)?, x(r_acc)?, x(r_rem)?, Shift::NONE))?;
        self.put(e::add_w_imm(x(r_rem)?, x(r_rem)?, 1, false))?;
        self.put(e::cmp_w(x(r_rem)?, x(u)?))?;
        self.put(n::csel(r_rem, G16, r_rem, Flag::Eq))?;
        self.put(e::add_w_imm(x(iv)?, x(iv)?, 1, false))?;
        self.put(e::cmp_w(x(iv)?, x(end)?))?;
        self.b(Flag::Lt, loop_top)?;
        self.bind(finish)?;
        self.put(n::scvtf_dx(acc, r_acc))
    }

    fn int32_elem_mod_sum(
        &mut self,
        cell: Gp,
        idx: Gp,
        iv: Gp,
        end: Gp,
        u: Gp,
        checked: bool,
        free_gp: &[Gp],
        scalar: Label,
    ) -> MachResult {
        let &[r_acc, r_rem, ..] = free_gp else {
            return Ok(());
        };
        // Require >= 1 iteration remaining (`iv < end`).
        self.put(e::cmp_w(x(iv)?, x(end)?))?;
        self.b(Flag::Ge, scalar)?;
        // Load boxed Int32 Value from `[cell + w_idx, uxtw #3]` (low 32 bits = i32 payload).
        self.put(n::ldr_uxtw(r_acc, cell, idx))?;
        if checked {
            // Chunk has <= 4096 iters and each `j % u < u`, so added sum < (u << 12).
            self.put(n::sxtw(G16, u))?;
            self.put(e::lsl_imm(X16, X16, 12))?;
            self.put(n::sxtw(G17, r_acc))?;
            self.put(e::add(X16, X16, X17, Shift::NONE))?;
            self.imm64(G17, i32::MAX as u64)?;
            self.put(e::cmp(X16, X17, Shift::NONE))?;
            self.b(Flag::Gt, scalar)?;
        }
        // Initial `r_rem = iv % u` (iv >= 0, u >= 1).
        self.put(n::mov_w(G16, iv))?;
        self.put(n::mov_w(G17, u))?;
        self.put(n::udiv(G16, G16, G17))?;
        self.put(n::msub_w(r_rem, G16, u, iv))?;
        self.put(e::movz(X16, 0, 0))?;
        let loop_top = self.new_label();
        let fast4 = self.new_label();
        let slow_one = self.new_label();
        let done = self.new_label();
        let finish = self.new_label();
        self.bind(loop_top)?;
        self.put(e::sub_w(X17, x(u)?, x(r_rem)?))?;
        self.put(e::cmp_w_imm(X17, 4, false))?;
        self.b(Flag::Lt, slow_one)?;
        self.put(e::sub_w(X17, x(end)?, x(iv)?))?;
        self.put(e::cmp_w_imm(X17, 4, false))?;
        self.b(Flag::Lt, slow_one)?;
        self.bind(fast4)?;
        self.put(e::lsl_w_imm(X17, x(r_rem)?, 2))?;
        self.put(e::add_w_imm(X17, X17, 6, false))?;
        self.put(e::add_w(x(r_acc)?, x(r_acc)?, X17))?;
        self.put(e::add_w_imm(x(r_rem)?, x(r_rem)?, 4, false))?;
        self.put(e::add_w_imm(x(iv)?, x(iv)?, 4, false))?;
        self.put(e::sub_w(X17, x(u)?, x(r_rem)?))?;
        self.put(e::cmp_w_imm(X17, 4, false))?;
        self.b(Flag::Lt, done)?;
        self.put(e::sub_w(X17, x(end)?, x(iv)?))?;
        self.put(e::cmp_w_imm(X17, 4, false))?;
        self.b(Flag::Ge, fast4)?;
        self.bind(done)?;
        self.put(e::cmp_w(x(r_rem)?, x(u)?))?;
        self.put(n::csel(r_rem, G16, r_rem, Flag::Eq))?;
        self.put(e::cmp_w(x(iv)?, x(end)?))?;
        self.b(Flag::Lt, loop_top)?;
        self.jmp(finish)?;
        self.bind(slow_one)?;
        self.put(e::add_w(x(r_acc)?, x(r_acc)?, x(r_rem)?))?;
        self.put(e::add_w_imm(x(r_rem)?, x(r_rem)?, 1, false))?;
        self.put(e::cmp_w(x(r_rem)?, x(u)?))?;
        self.put(n::csel(r_rem, G16, r_rem, Flag::Eq))?;
        self.put(e::add_w_imm(x(iv)?, x(iv)?, 1, false))?;
        self.put(e::cmp_w(x(iv)?, x(end)?))?;
        self.b(Flag::Lt, loop_top)?;
        self.bind(finish)?;
        // Box `r_acc` and store once back to `[cell + w_idx, uxtw #3]`.
        self.box_int32(r_acc, r_acc)?;
        self.put(n::str_uxtw(r_acc, cell, idx))
    }

    fn barrier(
        &mut self,
        host: Gp,
        state: u32,
        heap: u32,
        threshold: u32,
        slow: Label,
    ) -> MachResult {
        self.put(e::ldr(X17, XCX, i64::from(heap)))?;
        self.put(e::ldrb(X17, X17, i64::from(threshold)))?;
        self.put(e::ldrb(X16, x(host)?, i64::from(state)))?;
        self.put(e::cmp_w(X17, X16))?;
        self.b(Flag::Hs, slow)
    }

    // ---- the seams ----

    fn enter_record(&mut self) -> MachResult<Vec<UnwindRow>> {
        let rows = self.push_record()?;
        self.put(e::mov(XCX, X0))?;
        self.put(e::mov(XFP, X1))?;
        Ok(rows)
    }

    fn leave_record(&mut self) -> MachResult<Vec<UnwindRow>> {
        let rows = self.pop_record()?;
        Ok(self.last(e::ret(), rows))
    }

    fn enter_record_t(&mut self, resume: bool) -> MachResult<Vec<UnwindRow>> {
        let mut rows = Vec::new();
        if resume {
            // A T0 handler jumps here with the entry state: no record, the CFA at sp.
            let at = self.offset();
            rows.push(UnwindRow::Cfa {
                at,
                reg: UnwindReg::Sp,
                off: 0,
            });
            for reg in [
                UnwindReg::X29,
                UnwindReg::X30,
                UnwindReg::X26,
                UnwindReg::X27,
                UnwindReg::X28,
            ] {
                rows.push(UnwindRow::Restored { at, reg });
            }
        }
        rows.extend(self.push_record()?);
        self.put(e::mov(XCX, X0))?;
        self.put(e::mov(XFP, X2))?;
        self.put(e::mov(X0, X3))?;
        Ok(rows)
    }

    fn leave_t(&mut self, pc: Gp, fp: Gp, table: u32) -> MachResult<Vec<UnwindRow>> {
        // The arguments (cx, pc, fp, acc): the accumulator x0 first.
        if pc.0 <= 3 || fp.0 <= 3 || pc == fp {
            return Err(MachError::Range);
        }
        self.put(e::mov(X3, X0))?;
        self.put(e::mov(X1, x(pc)?))?;
        self.put(e::mov(X2, x(fp)?))?;
        self.put(e::mov(X0, XCX))?;
        // x16 = [cx + table + 8 * the byte at pc].
        self.put(e::ldrb(X17, X1, 0))?;
        self.put(e::add(X16, X0, X17, Shift::Lsl(3)))?;
        self.mem(true, X16, X16, i64::from(table))?;
        let rows = self.pop_record()?;
        Ok(self.last(e::br(X16)?, rows))
    }

    fn native_stack_check(&mut self, limit: u32, overflow: Label) -> MachResult {
        self.mem(true, X16, XCX, i64::from(limit))?;
        self.put(e::mov(X17, SP))?;
        self.put(e::cmp(X17, X16, Shift::NONE))?;
        self.b(Flag::Ls, overflow)
    }

    fn pad(&mut self) -> MachResult {
        self.asm.pad();
        Ok(())
    }

    fn pad_jc(&mut self) -> MachResult {
        self.asm.put32(e::bti_jc());
        Ok(())
    }

    fn marker(&mut self, vector: Option<u32>) -> MachResult {
        // `ldr x27, [x15, ..]` and `mov x27, x15` have the marker byte in front.
        match vector {
            Some(at) => self.mem(true, XDATA, X_BACK, i64::from(at)),
            None => self.put(e::mov(XDATA, X_BACK)),
        }
    }

    fn site_call(&mut self, s: &super::Site<'_>, way: Label) -> MachResult {
        // T1 has the place in x10, the callee in x13, the offset in x2 and the limit in x3.
        const PLACE: Gp = Gp(10);
        const TEMPS: [Gp; 2] = [Gp(9), Gp(11)];
        if let This::New(target, _) = s.this {
            self.mov(Gp(0), target)?;
        }
        self.put(e::mov(x(PLACE)?, XFP))?;
        self.add_imm(PLACE, u32::try_from(s.place).map_err(|_| MachError::Range)?)?;
        for (i, pair) in s.args.chunks(2).enumerate() {
            let low = s.first - 16 * i as i32;
            for (&t, &a) in TEMPS.iter().zip(pair) {
                self.load64(t, Place::Frame(a))?;
            }
            for (k, &t) in TEMPS.iter().enumerate().take(pair.len()) {
                self.store64(t, Place::At(PLACE, low - 8 * k as i32))?;
            }
        }
        self.load64(Gp(13), Place::Frame(s.callee))?;
        match s.this {
            This::At(at) => self.load64(Gp(0), Place::Frame(at))?,
            This::Bits(v) => self.imm64(Gp(0), v)?,
            This::New(_, slot) => self.imm64(Gp(9), slot.into())?,
        }
        self.imm(X2, u64::from(s.off))?;
        self.imm(X3, u64::from(s.limit))?;
        self.asm
            .a64(e::bl(0)?, Form::A64Branch26, Target::Local(way))?;
        self.marker(s.vector)
    }

    fn site_way(&mut self, entry: u32) -> MachResult {
        self.asm.a64(
            e::ldr(X16, XCX, 0)?,
            Form::A64Ldst64Imm12,
            Target::Runtime(entry),
        )?;
        self.put(e::br(X16))
    }

    fn direct_entry_off(&self, _limit: u32) -> u32 {
        // The pad 1, the record 4, the arguments 3, the stack check 4, the FunctionInfo 2 instructions, the
        // accumulator 1.
        4 * (1 + 4 + 3 + 4 + 2 + 1)
    }

    fn fill(&mut self, n: u32) -> MachResult {
        const V2: Fp = Fp(2);
        const ACC: Gp = Gp(0);
        let at = |i: u32| i64::from(8 * i);
        if n > 96 {
            // 4 for each pass, up to 3 past the end.
            let next = self.new_label();
            self.put(e::mov(X12, XFP))?;
            self.imm(X17, u64::from(8 * n))?;
            self.put(e::add(X17, XFP, X17, Shift::NONE))?;
            self.put(n::dup_2d(V2, ACC))?;
            self.bind(next)?;
            self.put(n::stp_q_post(V2, Gp(12)))?;
            self.put(e::cmp(X12, X17, Shift::NONE))?;
            return self.b(Flag::Lo, next);
        }
        if n <= 4 {
            for i in 0..n / 2 {
                self.put(e::stp(X0, X0, XFP, at(2 * i), PairMode::Offset))?;
            }
            if n % 2 != 0 {
                self.put(e::str(X0, XFP, at(n - 1)))?;
            }
            return Ok(());
        }
        // 2 in a register, up to 1 past the end.
        self.put(n::dup_2d(V2, ACC))?;
        let pairs = n.div_ceil(2);
        for i in 0..pairs / 2 {
            self.put(n::stp_q(V2, VM_FP, 32 * i))?;
        }
        if pairs % 2 != 0 {
            self.put(n::str_q(V2, VM_FP, 16 * (pairs - 1)))?;
        }
        Ok(())
    }

    fn to_site(&mut self, pc: Gp, _vector: u32) -> MachResult {
        // The instruction at the marker loads the data register.
        self.put(n::ret_to(pc))
    }

    fn spill_alloc(&mut self, slots: u32) -> MachResult<Vec<UnwindRow>> {
        if slots > 0 {
            self.move_sp(true, super::area(slots))?;
        }
        Ok(Vec::new())
    }

    fn spill_free(&mut self, slots: u32) -> MachResult {
        if slots > 0 {
            self.move_sp(false, super::area(slots))?;
        }
        Ok(())
    }

    // ---- the exits ----

    fn exit_stub(&mut self, shared: Label) -> MachResult<u32> {
        let at = self.offset();
        self.asm
            .a64(e::bl(0)?, Form::A64Branch26, Target::Local(shared))?;
        Ok(at)
    }

    fn dump(&mut self, text: Label) -> MachResult {
        self.move_sp(true, DUMPS)?;
        for (i, pair) in MACHINE.fp.chunks(2).enumerate() {
            let (a, b) = (pair[0], *pair.last().unwrap_or(&pair[0]));
            self.put(n::stp_d(a, b, GSP, 16 * i as i32))?;
        }
        for r in (0..30).step_by(2) {
            let (a, b) = (x(Gp(r))?, x(Gp(r + 1))?);
            let at = 128 + 8 * i64::from(r);
            self.put(e::stp(a, b, SP, at, PairMode::Offset))?;
        }
        self.asm
            .a64(e::adr(X16, 0)?, Form::A64Adr21, Target::Local(text))?;
        self.put(e::stp(X30, X16, SP, 128 + 240, PairMode::Offset))
    }

    fn deopt_call(&mut self, entry: u32) -> MachResult {
        // The return address of the stub less the stub (1 instruction) less the text start.
        self.put(e::ldr(X2, SP, 128 + 248))?;
        self.put(e::sub(X2, X30, X2, Shift::NONE))?;
        self.put(e::sub_imm(X2, X2, 4, false))?;
        self.put(e::add_imm(X3, SP, 128, false))?;
        self.put(e::mov(X4, SP))?;
        self.put(e::mov(X0, XCX))?;
        self.put(e::mov(X1, XFP))?;
        self.call_entry(entry)?;
        self.move_sp(false, DUMPS)
    }
}

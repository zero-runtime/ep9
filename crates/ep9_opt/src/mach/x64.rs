//! x86-64: the registers that the allocator may use, what the ops need of them, and the [`Mach`]
//! form of this CPU.
//!
//! ```text
//!  rax rcx rdx rsi rdi r8 r9 r10    allocatable    rax = the accumulator at each seam
//!                                                  rdi rsi edx rcx r8 = table arguments
//!  r11                              scratch of one Mach operation
//!  rbx r12                          never used: callee-saved, and no seam saves them
//!  r13 r14 r15                      the VM frame, the FEEDBACK cell, the isolate
//!  xmm0 .. xmm13                    allocatable
//!  xmm14, xmm15                     scratch of one Mach operation
//! ```
//!
//! The runtime table has the `sysv64` ABI on every OS, so all of these are caller-saved on Windows
//! too.
//!
//! | Rule | Text |
//! |---|---|
//! | X1 | There is one general scratch register. An operation that needs a constant and an index takes the constant through xmm15 |
//! | X2 | The native record is that of T1: rbp, r13, r14, r15 pushed, then 8 bytes. rsp is a multiple of 16 in the body, and the CFA is `rbp + 16` there. The Win64 codes start at rbp too ([`UnwindRow::Frame`]): the exits move rsp |
//! | X3 | A 64-bit immediate is in the text for the tag and the offset of a Value. No address is |

use ep9_masm::enc::x64::{
    self as e, Cond as Flag, EncError, Insn, Mem, MemX, R8, R11, R13, R14, R15, RBP, RCX as ARG3,
    RDI, RDX as ARG2, RSI, RSP, Reg, Xmm,
};
use ep9_masm::{Arch, Assembler, CodeDesc, Form, Label, Target};

use super::enc_x64 as n;
use super::{
    Bits, ExitLoc, Fp, Gp, Index, Mach, MachError, MachResult, Machine, Needs, Out, Place, Room,
    RtArg, SimdF64, Src, Src64, This, U8Reduce, ValueBits, bool_base,
};
use crate::ir::{Cond, FloatFn, FloatOp, Int32Op, Op, Repr, ViewType};
use crate::product::{UnwindReg, UnwindRow};

/// `rax`.
pub const RAX: Gp = Gp(0);
/// `rcx`.
pub const RCX: Gp = Gp(1);
/// `rdx`.
pub const RDX: Gp = Gp(2);
/// The scratch register of one operation.
pub const SCRATCH: Gp = Gp(11);
/// The double scratch registers of one operation.
pub const FSCRATCH: [Fp; 2] = [Fp(14), Fp(15)];
/// The VM frame pointer.
pub const VM_FP: Gp = Gp(13);
/// The FEEDBACK cell.
pub const DATA: Gp = Gp(14);
/// The isolate.
pub const CX: Gp = Gp(15);

/// The registers of x86-64.
pub static MACHINE: Machine = Machine {
    gp: &[Gp(0), Gp(1), Gp(2), Gp(6), Gp(7), Gp(8), Gp(9), Gp(10)],
    fp: &[
        Fp(0),
        Fp(1),
        Fp(2),
        Fp(3),
        Fp(4),
        Fp(5),
        Fp(6),
        Fp(7),
        Fp(8),
        Fp(9),
        Fp(10),
        Fp(11),
        Fp(12),
        Fp(13),
    ],
    loads_bound: false,
    acc: RAX,
    seam: [Gp(10), Gp(8)],
    info: Gp(9),
    back: Gp(9),
    vm_fp: VM_FP,
    call: [Gp(6), Gp(8), Gp(9), Gp(10), Gp(7)],
    spill_bias: 400,
    needs,
};

/// A shift by a register takes its count in `cl`; a division takes `eax` and `edx`.
fn needs(op: &Op) -> Needs {
    match op {
        Op::Int32(Int32Op::Shl | Int32Op::Sar | Int32Op::Shr | Int32Op::ShrIn) => Needs {
            fixed: Some((1, RCX)),
            ..Needs::NONE
        },
        Op::Int32(Int32Op::Div) | Op::DivMagic => Needs {
            fixed: Some((0, RAX)),
            clobbers: &[RAX, RDX],
            out: Out::Fixed(RAX),
            ..Needs::NONE
        },
        Op::Int32(Int32Op::Mod | Int32Op::ModIn) | Op::ModMagic => Needs {
            fixed: Some((0, RAX)),
            clobbers: &[RAX, RDX],
            out: Out::Fixed(RDX),
            ..Needs::NONE
        },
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
        // New objects.
        Op::NewObject { .. } | Op::CheckPrototype { .. } | Op::CodeUnit => Needs {
            gp_temps: 2,
            ..Needs::NONE
        },
        Op::InitField { .. }
        | Op::CheckKnown(_)
        | Op::CheckSlice
        | Op::ChunkEnd
        | Op::ChunkBudget
        | Op::ChunkStore => Needs {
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
            fixed: Some((0, RAX)),
            out: Out::Fixed(RAX),
            ..Needs::NONE
        },
        Op::CallAny => Needs {
            out: Out::Fixed(RAX),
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

const G11: Gp = SCRATCH;
const X14: Fp = FSCRATCH[0];
const X15: Fp = FSCRATCH[1];
const G_RSP: Gp = Gp(4);
/// The bytes of the two dumps of an exit, and of the 8 bytes that keep rsp a multiple of 16 below the
/// return address of the stub.
const DUMPS: i32 = 128 + 256;
const PAD: i32 = 8;

fn x(r: Gp) -> MachResult<Reg> {
    Reg::new(r.0).ok_or(MachError::Range)
}

fn d(r: Fp) -> MachResult<Xmm> {
    Xmm::new(r.0).ok_or(MachError::Range)
}

fn disp(o: u32) -> MachResult<i32> {
    i32::try_from(o).map_err(|_| MachError::Range)
}

/// The flags after `cmp a, b` on two signed numbers.
const fn signed(c: Cond) -> Flag {
    match c {
        Cond::Lt => Flag::L,
        Cond::Gt => Flag::G,
        Cond::Le => Flag::Le,
        Cond::Ge => Flag::Ge,
        Cond::Eq => Flag::E,
        Cond::Ne => Flag::Ne,
    }
}

/// The x86-64 form of [`Mach`].
#[derive(Debug)]
pub struct X64 {
    asm: Assembler,
    v: ValueBits,
}

impl X64 {
    fn put(&mut self, i: Insn) {
        self.asm.put(i.as_bytes());
    }

    fn put_r(&mut self, i: Result<Insn, EncError>) -> MachResult {
        self.put(i?);
        Ok(())
    }

    /// An instruction of the encoder of this crate.
    fn op(&mut self, i: Result<n::Code, n::Range>) -> MachResult {
        self.asm.put(i?.as_bytes());
        Ok(())
    }

    /// `rd = imm`: a sign-extended imm32, a zero-extended imm32, or 8 bytes.
    fn imm(&mut self, rd: Gp, imm: u64) -> MachResult {
        let r = x(rd)?;
        if let Ok(v) = i32::try_from(imm as i64) {
            self.put(e::mov_ri(r, v));
        } else if let Ok(v) = u32::try_from(imm) {
            self.put(e::mov_r32_imm(r, v));
        } else {
            self.op(n::movabs(rd, imm))?;
        }
        Ok(())
    }

    /// The memory operand of a place. An item takes r11.
    fn place(&mut self, p: Place) -> MachResult<n::Place> {
        Ok(match p {
            Place::At(r, o) => n::Place::Base(r, o),
            Place::Item { base, index, disp } => n::Place::Index(base, self.index(index)?, disp),
            Place::Cx(o) => n::Place::Base(CX, disp(o)?),
            Place::Frame(o) => n::Place::Base(VM_FP, o),
            Place::Spill(k) => n::Place::Base(G_RSP, disp(k)? * 8),
        })
    }

    /// The register of an index with a high half of 0: its own one or r11.
    fn index(&mut self, i: Index) -> MachResult<Gp> {
        if i.clean {
            return Ok(i.reg);
        }
        self.put(e::mov_r32(R11, x(i.reg)?));
        Ok(G11)
    }

    /// The memory operand of element `index` of type `ty` at `data`. It may take r11.
    fn view_place(&mut self, ty: ViewType, data: Gp, index: Index) -> MachResult<n::Place> {
        let index = self.index(index)?;
        Ok(n::Place::Scaled(data, index, ty.shift()))
    }

    /// The memory operand of a place that is no item, for the encoders of `ep9_masm`.
    fn mem(&mut self, p: Place) -> MachResult<Mem> {
        match (p, self.place(p)?) {
            (Place::Item { .. }, _) | (_, n::Place::Index(..) | n::Place::Scaled(..)) => {
                Err(MachError::Range)
            }
            (_, n::Place::Base(r, o)) => Ok(Mem::new(x(r)?, o)),
        }
    }

    fn j(&mut self, c: Flag, l: Label) -> MachResult {
        let i = e::jcc_rel32(c, 0)?;
        self.linked(i, Form::X64Rel32, Target::Local(l))
    }

    /// An instruction with a relocation field.
    fn linked(&mut self, i: Insn, form: Form, to: Target) -> MachResult {
        let field = i.field().ok_or(MachError::Range)?;
        self.asm.x64(i.as_bytes(), field, form, to)?;
        Ok(())
    }

    /// `dst = src`, the low half; nothing when they are 1 register.
    fn mov32(&mut self, dst: Gp, src: Gp) -> MachResult {
        if dst != src {
            let i = e::mov_r32(x(dst)?, x(src)?);
            self.put(i);
        }
        Ok(())
    }

    fn fcopy(&mut self, dst: Fp, src: Fp) -> MachResult {
        if dst != src {
            let i = e::movapd(d(dst)?, d(src)?);
            self.put(i);
        }
        Ok(())
    }

    /// The flags of the int32 compare `a - b`.
    fn cmp32(&mut self, a: Gp, b: Src) -> MachResult {
        let a = x(a)?;
        let i = match b {
            Src::Reg(b) => e::cmp_r32(a, x(b)?),
            Src::Imm(0) => e::test_r32(a, a),
            Src::Imm(i) => e::cmp_r32_ri(a, i),
        };
        self.put(i);
        Ok(())
    }

    /// The flags of the 64-bit compare `a - b`. It changes r11.
    fn cmp64(&mut self, a: Gp, b: Src64) -> MachResult {
        let a = x(a)?;
        let i = match b {
            Src64::Reg(b) => e::cmp(a, x(b)?),
            Src64::Imm(0) => e::test(a, a),
            Src64::Imm(v) => match i32::try_from(v as i64) {
                Ok(v) => e::cmp_ri(a, v),
                Err(_) => {
                    self.imm(G11, v)?;
                    e::cmp(a, R11)
                }
            },
        };
        self.put(i);
        Ok(())
    }

    fn ucomisd(&mut self, a: Fp, b: Fp) -> MachResult {
        let i = e::ucomisd(d(a)?, d(b)?);
        self.put(i);
        Ok(())
    }

    /// `dst` = the double of the int32 `src`. The `xorpd` ends the chain of the old value.
    fn convert_int32(&mut self, dst: Fp, src: Gp) -> MachResult {
        self.op(n::xorpd(dst, dst))?;
        let i = e::cvtsi2sd(d(dst)?, x(src)?);
        self.put(i);
        Ok(())
    }

    /// `dst = the low byte of dst, as 0 or 1` for the flags `c`.
    fn set(&mut self, dst: Gp, c: Flag) -> MachResult {
        self.op(n::setcc(c, dst))?;
        self.op(n::movzx_r8(dst, dst))
    }

    /// r11 = the tag of an int32, which is also what a double Value is above its bits.
    fn tag(&mut self) -> MachResult {
        if self.v.double_offset.wrapping_neg() != self.v.int32_tag {
            return Err(MachError::Range);
        }
        self.imm(G11, self.v.int32_tag)
    }

    /// The bit of the double offset. A turn by `64 - bit` makes the offset the number 1.
    fn offset_bit(&self) -> MachResult<u8> {
        let o = self.v.double_offset;
        if o.is_power_of_two() && o > 1 {
            Ok(o.trailing_zeros() as u8)
        } else {
            Err(MachError::Range)
        }
    }

    /// r11 = r11 | tag, for an int32 with 0 in its high half: a turn brings the ones of the tag into an
    /// immediate, so no second register is needed.
    fn tag_scratch(&mut self) -> MachResult {
        let ones = self.v.int32_tag.leading_ones();
        if self.v.int32_tag.trailing_zeros() != 64 - ones || !(1..=31).contains(&ones) {
            return Err(MachError::Range);
        }
        self.put_r(e::rol_ri(R11, ones as u8))?;
        self.put(e::or_ri(R11, (1i64 << ones) as i32 - 1));
        self.put_r(e::rol_ri(R11, 64 - ones as u8))
    }

    /// r11 = the Value of the double `src`. It changes xmm15.
    fn box_scratch(&mut self, src: Fp) -> MachResult {
        let (nan, double, turned) = (self.new_label(), self.new_label(), self.new_label());
        let (int, done) = (self.new_label(), self.new_label());
        let bit = self.offset_bit()?;
        self.put(e::cvttsd2si(R11, d(src)?));
        self.convert_int32(X15, G11)?;
        self.ucomisd(src, X15)?;
        self.j(Flag::P, nan)?;
        self.j(Flag::Ne, double)?;
        self.put(e::test_r32(R11, R11));
        self.j(Flag::Ne, int)?;
        // 0 or -0: the bits say which.
        self.put(e::movq_rx(R11, d(src)?));
        self.put(e::test(R11, R11));
        self.j(Flag::Ne, turned)?;
        self.bind(int)?;
        self.tag_scratch()?;
        self.jmp(done)?;
        self.bind(double)?;
        self.put(e::movq_rx(R11, d(src)?));
        self.bind(turned)?;
        self.put_r(e::rol_ri(R11, 64 - bit))?;
        self.put(e::add_ri(R11, 1));
        self.put_r(e::rol_ri(R11, bit))?;
        self.jmp(done)?;
        self.bind(nan)?;
        self.imm(G11, self.v.nan)?;
        self.bind(done)
    }

    /// xmm15 = the integer below, above or at the side of 0 of `a`, for any double, with the sign of `a`:
    /// `roundsd` is SSE4.1, which is not in the baseline of this CPU, and a call of `floor` is no
    /// instruction (H36). It changes xmm14 and r11.
    ///
    /// The conversion to 64 bits and back is exact: an integer part has at most 53 bits. A number of 2^63
    /// or more is an integer, and so is what an infinity and a NaN give: themselves.
    fn integral(&mut self, f: FloatFn, a: Fp) -> MachResult {
        let (near, done) = (self.new_label(), self.new_label());
        self.fcopy(X15, a)?;
        self.op(n::cvttsd2si_r64(G11, a))?;
        // -2^63 is the answer for a NaN and out of the range; no other number has the O flag here.
        self.put(e::cmp_ri(R11, 1));
        self.j(Flag::O, done)?;
        self.op(n::xorpd(X15, X15))?;
        self.op(n::cvtsi2sd_r64(X15, G11))?;
        match f {
            FloatFn::Floor => {
                self.ucomisd(a, X15)?;
                self.j(Flag::Ae, near)?;
                self.fimm(X14, (-1f64).to_bits())?;
                self.put(e::addsd(d(X15)?, d(X14)?));
            }
            FloatFn::Ceil => {
                self.ucomisd(X15, a)?;
                self.j(Flag::Ae, near)?;
                self.fimm(X14, 1f64.to_bits())?;
                self.put(e::addsd(d(X15)?, d(X14)?));
            }
            _ => {}
        }
        self.bind(near)?;
        // A 0 has the sign of `a`; any other result has it already.
        self.put(e::movq_rx(R11, d(a)?));
        self.put_r(e::shr_ri(R11, 63))?;
        self.put_r(e::shl_ri(R11, 63))?;
        self.put(e::movq_xr(d(X14)?, R11));
        self.op(n::orpd(X15, X14))?;
        self.bind(done)
    }

    /// `dst` = the larger or the smaller one of two doubles, as `Math.max` and `Math.min`: `maxsd` and
    /// `minsd` give the second input for two zeros and for a NaN.
    fn extreme(&mut self, max: bool, dst: Fp, a: Fp, b: Fp) -> MachResult {
        let (pick, nan, done) = (self.new_label(), self.new_label(), self.new_label());
        self.fcopy(X15, a)?;
        self.ucomisd(X15, b)?;
        self.j(Flag::Ne, pick)?;
        self.j(Flag::P, nan)?;
        // Two equal numbers: they differ only as 0 and -0.
        let zeros = if max { n::andpd } else { n::orpd };
        self.op(zeros(X15, b))?;
        self.jmp(done)?;
        self.bind(nan)?;
        self.put(e::addsd(d(X15)?, d(b)?));
        self.jmp(done)?;
        self.bind(pick)?;
        self.op(if max {
            n::maxsd(X15, b)
        } else {
            n::minsd(X15, b)
        })?;
        self.bind(done)?;
        self.fcopy(dst, X15)
    }

    /// `dst` = one of the two inputs of an operation that commutes; it gives the other one.
    fn commute(&mut self, dst: Gp, a: Gp, b: Gp) -> MachResult<Gp> {
        if dst == b {
            return Ok(a);
        }
        self.mov32(dst, a)?;
        Ok(b)
    }

    /// A product with the checks that `op` has.
    fn mul(&mut self, op: Int32Op, dst: Gp, a: Gp, b: Src, leave: Label) -> MachResult {
        let zero = op != Int32Op::MulWide;
        if op != Int32Op::MulZero && (!zero || matches!(b, Src::Imm(1..))) {
            self.int32(Int32Op::Imul, dst, a, b, None)?;
            return self.j(Flag::O, leave);
        }
        match b {
            Src::Reg(b) => {
                let ok = self.new_label();
                // The sign bit of r11 is set if a factor is negative: a product 0 is then -0.
                self.put(e::mov_r32(R11, x(a)?));
                self.op(n::or_r32(G11, b))?;
                let by = self.commute(dst, a, b)?;
                self.put(e::imul_r32(x(dst)?, x(by)?));
                if op == Int32Op::Mul {
                    self.j(Flag::O, leave)?;
                }
                self.put(e::test_r32(x(dst)?, x(dst)?));
                self.j(Flag::Ne, ok)?;
                self.put(e::test_r32(R11, R11));
                self.j(Flag::S, leave)?;
                self.bind(ok)
            }
            Src::Imm(0) => {
                self.put(e::test_r32(x(a)?, x(a)?));
                self.j(Flag::S, leave)?;
                self.op(n::xor_r32(dst, dst))
            }
            Src::Imm(i) => {
                self.op(n::imul_r32_ri(dst, a, i))?;
                if op == Int32Op::Mul {
                    self.j(Flag::O, leave)?;
                }
                if i < 0 {
                    self.put(e::test_r32(x(dst)?, x(dst)?));
                    self.j(Flag::E, leave)?;
                }
                Ok(())
            }
        }
    }

    /// eax = the quotient, edx = the remainder of eax. A divisor 0 leaves, and so does -2^31 / -1, which
    /// traps. A constant divisor goes to r11.
    fn divide(&mut self, b: Src, leave: Label) -> MachResult {
        let by = match b {
            Src::Imm(0) => return self.jmp(leave),
            Src::Imm(i) => {
                if i == -1 {
                    self.put(e::cmp_r32_ri(e::RAX, i32::MIN));
                    self.j(Flag::E, leave)?;
                }
                self.put(e::mov_r32_imm(R11, i as u32));
                G11
            }
            Src::Reg(b) => {
                let go = self.new_label();
                self.put(e::test_r32(x(b)?, x(b)?));
                self.j(Flag::E, leave)?;
                self.put(e::cmp_r32_ri(e::RAX, i32::MIN));
                self.j(Flag::Ne, go)?;
                self.put(e::cmp_r32_ri(x(b)?, -1));
                self.j(Flag::E, leave)?;
                self.bind(go)?;
                b
            }
        };
        self.op(Ok(n::cdq()))?;
        self.op(n::idiv_r32(by))
    }

    /// `eax / b`, in eax.
    fn div(&mut self, b: Src, leave: Label) -> MachResult {
        self.divide(b, leave)?;
        self.put(e::test_r32(ARG2, ARG2));
        self.j(Flag::Ne, leave)?;
        // A quotient 0 with a negative divisor is -0.
        match b {
            Src::Reg(b) => {
                let ok = self.new_label();
                self.put(e::test_r32(e::RAX, e::RAX));
                self.j(Flag::Ne, ok)?;
                self.put(e::test_r32(x(b)?, x(b)?));
                self.j(Flag::S, leave)?;
                self.bind(ok)
            }
            Src::Imm(i) if i < 0 => {
                self.put(e::test_r32(e::RAX, e::RAX));
                self.j(Flag::E, leave)
            }
            Src::Imm(_) => Ok(()),
        }
    }

    /// `eax % b`, in edx. A remainder 0 of a negative number is -0.
    fn rem(&mut self, b: Src, leave: Label) -> MachResult {
        let ok = self.new_label();
        match b {
            Src::Reg(_) => {
                self.put(e::mov_r32(R11, e::RAX));
                self.divide(b, leave)?;
                self.put(e::test_r32(ARG2, ARG2));
                self.j(Flag::Ne, ok)?;
                self.put(e::test_r32(R11, R11));
                self.j(Flag::S, leave)?;
            }
            Src::Imm(i) => {
                self.divide(b, leave)?;
                self.put(e::test_r32(ARG2, ARG2));
                self.j(Flag::Ne, ok)?;
                // The number was negative if the quotient has the other sign than the divisor.
                self.put(e::test_r32(e::RAX, e::RAX));
                self.j(if i > 0 { Flag::S } else { Flag::G }, leave)?;
            }
        }
        self.bind(ok)
    }

    fn shift(
        &mut self,
        dst: Gp,
        a: Gp,
        b: Src,
        by_cl: fn(Gp) -> Result<n::Code, n::Range>,
        by_imm: fn(Reg, u8) -> Result<Insn, EncError>,
    ) -> MachResult {
        match b {
            Src::Imm(i) => {
                self.mov32(dst, a)?;
                match i & 31 {
                    0 => Ok(()),
                    i => self.put_r(by_imm(x(dst)?, i as u8)),
                }
            }
            Src::Reg(b) if b != RCX => Err(MachError::Range),
            // The count is in the register that gets the result.
            Src::Reg(_) if dst == RCX => {
                self.put(e::mov_r32(R11, x(a)?));
                self.op(by_cl(G11))?;
                self.put(e::mov_r32(x(dst)?, R11));
                Ok(())
            }
            Src::Reg(_) => {
                self.mov32(dst, a)?;
                self.op(by_cl(dst))
            }
        }
    }

    /// Pushes the native frame record and the 3 fixed registers. `prolog`: also the Win64 codes.
    fn push_record(&mut self, prolog: bool) -> MachResult<Vec<UnwindRow>> {
        let mut rows = Vec::new();
        self.put(e::push(RBP));
        let at = self.offset();
        if prolog {
            rows.push(UnwindRow::Push {
                at,
                reg: UnwindReg::Rbp,
            });
        }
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
        rows.push(UnwindRow::Cfa {
            at: self.offset(),
            reg: UnwindReg::Rbp,
            off: 16,
        });
        for (r, reg, off) in [
            (R13, UnwindReg::R13, 24),
            (R14, UnwindReg::R14, 32),
            (R15, UnwindReg::R15, 40),
        ] {
            self.put(e::push(r));
            let at = self.offset();
            if prolog {
                rows.push(UnwindRow::Push { at, reg });
            }
            rows.push(UnwindRow::Saved { at, reg, off });
        }
        self.put(e::sub_ri(RSP, 8));
        if prolog {
            let at = self.offset();
            rows.push(UnwindRow::Alloc { at, size: 8 });
            // The 3 pushes and the 8 bytes are between rsp and rbp.
            rows.push(UnwindRow::Frame {
                at,
                reg: UnwindReg::Rbp,
                off: 32,
            });
        }
        Ok(rows)
    }

    /// Pops them: an epilogue after a remember row. The caller adds the last instruction and the restore
    /// row.
    fn pop_record(&mut self) -> Vec<UnwindRow> {
        let mut rows = vec![UnwindRow::Remember { at: self.offset() }];
        self.put(e::add_ri(RSP, 8));
        for (r, reg) in [
            (R15, UnwindReg::R15),
            (R14, UnwindReg::R14),
            (R13, UnwindReg::R13),
        ] {
            self.put(e::pop(r));
            rows.push(UnwindRow::Restored {
                at: self.offset(),
                reg,
            });
        }
        self.put(e::pop(RBP));
        let at = self.offset();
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

    /// The last instruction of an epilogue, then the state of the body again.
    fn last(&mut self, i: Insn, mut rows: Vec<UnwindRow>) -> Vec<UnwindRow> {
        self.put(i);
        rows.push(UnwindRow::RestoreState { at: self.offset() });
        rows
    }

    /// `r11 = rt[entry] ; call r11`.
    fn call_entry(&mut self, entry: u32) -> MachResult<u32> {
        let i = e::load_disp32(R11, Mem::new(R15, 0));
        self.linked(i, Form::X64Disp32, Target::Runtime(entry))?;
        self.put(e::call_r(R11));
        Ok(self.offset())
    }
}

impl Mach for X64 {
    fn new(values: ValueBits) -> X64 {
        X64 {
            asm: Assembler::new(Arch::X64),
            v: values,
        }
    }

    fn asm(&mut self) -> &mut Assembler {
        &mut self.asm
    }

    fn finish(self) -> MachResult<CodeDesc> {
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
        let i = e::jmp_rel32(0)?;
        self.linked(i, Form::X64Rel32, Target::Local(l))
    }

    fn brk(&mut self) -> MachResult {
        self.put(e::int3());
        Ok(())
    }

    // ---- moves ----

    fn mov(&mut self, dst: Gp, src: Gp) -> MachResult {
        if dst != src {
            let i = e::mov_rr(x(dst)?, x(src)?);
            self.put(i);
        }
        Ok(())
    }

    fn fmov(&mut self, dst: Fp, src: Fp) -> MachResult {
        self.fcopy(dst, src)
    }

    fn swap(&mut self, a: Gp, b: Gp) -> MachResult {
        self.mov(G11, a)?;
        self.mov(a, b)?;
        self.mov(b, G11)
    }

    fn fswap(&mut self, a: Fp, b: Fp) -> MachResult {
        self.fcopy(X15, a)?;
        self.fcopy(a, b)?;
        self.fcopy(b, X15)
    }

    fn imm64(&mut self, dst: Gp, v: u64) -> MachResult {
        self.imm(dst, v)
    }

    fn imm32(&mut self, dst: Gp, v: i32) -> MachResult {
        self.put(e::mov_r32_imm(x(dst)?, v as u32));
        Ok(())
    }

    fn fimm(&mut self, dst: Fp, bits: u64) -> MachResult {
        if bits == 0 {
            return self.op(n::xorpd(dst, dst));
        }
        self.imm(G11, bits)?;
        self.put(e::movq_xr(d(dst)?, R11));
        Ok(())
    }

    fn bits_to_f64(&mut self, dst: Fp, src: Gp) -> MachResult {
        self.put(e::movq_xr(d(dst)?, x(src)?));
        Ok(())
    }

    fn f64_to_bits(&mut self, dst: Gp, src: Fp) -> MachResult {
        self.put(e::movq_rx(x(dst)?, d(src)?));
        Ok(())
    }

    // ---- memory ----

    fn load64(&mut self, dst: Gp, p: Place) -> MachResult {
        let m = self.place(p)?;
        self.op(n::mov_load(dst, m))
    }

    fn store64(&mut self, src: Gp, p: Place) -> MachResult {
        let m = self.place(p)?;
        self.op(n::mov_store(m, src))
    }

    fn load32(&mut self, dst: Gp, p: Place) -> MachResult {
        let m = self.mem(p)?;
        self.put(e::mov_load32(x(dst)?, m));
        Ok(())
    }

    fn load8(&mut self, dst: Gp, p: Place) -> MachResult {
        let m = self.mem(p)?;
        self.put(e::movzx_load8(x(dst)?, m));
        Ok(())
    }

    fn load_unit(&mut self, dst: Gp, p: Place, index: Gp, wide: bool) -> MachResult {
        let Place::At(base, offset) = p else {
            return Err(MachError::Range);
        };
        self.put(e::mov_r32(R11, x(index)?));
        let m = MemX {
            base: x(base)?,
            index: R11,
            shift: u8::from(wide),
            disp: offset,
        };
        if wide {
            return self.put_r(e::movzx_load16_x(x(dst)?, m));
        }
        self.put_r(e::movzx_load8_x(x(dst)?, m))
    }

    fn fload(&mut self, dst: Fp, p: Place) -> MachResult {
        let m = self.place(p)?;
        self.op(n::movsd_load(dst, m))
    }

    fn fstore(&mut self, src: Fp, p: Place) -> MachResult {
        let m = self.place(p)?;
        self.op(n::movsd_store(m, src))
    }

    fn store_imm(&mut self, v: u64, p: Place) -> MachResult {
        if let Ok(v) = i32::try_from(v as i64) {
            let m = self.place(p)?;
            return self.op(n::mov_store_imm(m, v));
        }
        self.imm(G11, v)?;
        if matches!(p, Place::Item { .. }) {
            // The index takes r11.
            self.bits_to_f64(X15, G11)?;
            return self.fstore(X15, p);
        }
        self.store64(G11, p)
    }

    fn store32_imm(&mut self, v: u32, p: Place) -> MachResult {
        let m = self.mem(p)?;
        self.put(e::mov_store32_ri(m, v as i32));
        Ok(())
    }

    fn store32(&mut self, src: Gp, p: Place) -> MachResult {
        let m = self.place(p)?;
        self.op(n::mov_store32(m, src))
    }

    fn heap_const(&mut self, dst: Gp, index: u32) -> MachResult {
        let i = n::movabs(dst, 0)?;
        // REX.W, B8 + r, then the 8 bytes.
        self.asm
            .x64(i.as_bytes(), 2, Form::Abs64, Target::HeapConst(index))?;
        Ok(())
    }

    fn copy(&mut self, to: Place, from: Place) -> MachResult {
        let from = self.mem(from)?;
        self.put(e::mov_load(R11, from));
        let to = self.mem(to)?;
        self.put(e::mov_store(to, R11));
        Ok(())
    }

    fn load_ic(&mut self, dst: Gp, word: u32) -> MachResult {
        let i = e::load_disp32(x(dst)?, Mem::new(R14, 0));
        self.linked(i, Form::X64Disp32, Target::IcCell(word))
    }

    fn budget_inc(&mut self, budget: u32) -> MachResult {
        self.put(e::sub_m_ri8(Mem::new(R15, disp(budget)?), -1));
        Ok(())
    }
    fn br_above(&mut self, a: Gp, p: Place, to: Label) -> MachResult {
        let m = self.mem(p)?;
        self.put(e::cmp_load(x(a)?, m));
        self.j(Flag::A, to)
    }
    fn direct_call(&mut self, off: u32, _vector: Option<u32>, way: Label) -> MachResult {
        self.imm64(RAX, self.v.undefined)?;
        // As in `site_call`.
        self.put(e::mov_r32_imm(e::RDX, u32::from(super::RESUME) << 24 | off));
        let i = e::call_rel32(0)?;
        self.linked(i, Form::X64Rel32, Target::Local(way))
    }
    fn direct_way(&mut self, native: u64, [fp, pc]: [i32; 2], direct: u32) -> MachResult {
        let [_, place, _, t, entry] = MACHINE.call;
        // The return address: it is no use of the prediction of a `ret`, which the callee makes.
        self.put(e::pop(e::RDX));
        self.imm64(RCX, native)?;
        self.put(e::lea(x(t)?, Mem::new(R13, 0)));
        self.put(e::add(x(t)?, e::RCX));
        self.store64(t, Place::At(place, fp))?;
        // The marker is the last byte before the call of 5 bytes.
        self.put(e::add(e::RDX, e::RCX));
        self.put(e::sub_ri(e::RDX, 1 + 5));
        self.store64(RDX, Place::At(place, pc))?;
        self.mov(VM_FP, place)?;
        self.put(e::add_ri(x(entry)?, disp(direct)?));
        self.put(e::jmp_r(x(entry)?));
        Ok(())
    }
    fn untag_native(&mut self, r: Gp, offset: u64) -> MachResult {
        if offset.is_power_of_two() {
            return self.put_r(e::btc_ri(x(r)?, offset.trailing_zeros() as u8));
        }
        self.imm(G11, offset)?;
        self.put(e::xor(x(r)?, R11));
        Ok(())
    }

    fn load_data(&mut self, p: Place) -> MachResult {
        let m = self.mem(p)?;
        self.put(e::mov_load(R14, m));
        Ok(())
    }

    // ---- int32 ----

    fn int32(&mut self, op: Int32Op, dst: Gp, a: Gp, b: Src, leave: Option<Label>) -> MachResult {
        let leave = leave.ok_or(MachError::Range);
        match (op, b) {
            (Int32Op::And | Int32Op::Or | Int32Op::Xor, Src::Reg(b)) => {
                let form = match op {
                    Int32Op::And => n::and_r32,
                    Int32Op::Or => n::or_r32,
                    _ => n::xor_r32,
                };
                let by = self.commute(dst, a, b)?;
                self.op(form(dst, by))
            }
            (Int32Op::And | Int32Op::Or | Int32Op::Xor, Src::Imm(i)) => {
                self.mov32(dst, a)?;
                match op {
                    Int32Op::And => self.put(e::and_r32_ri(x(dst)?, i)),
                    Int32Op::Or => self.op(n::or_r32_ri(dst, i))?,
                    _ => self.op(n::xor_r32_ri(dst, i))?,
                }
                Ok(())
            }
            (Int32Op::Shl, _) => self.shift(dst, a, b, n::shl_cl, e::shl_r32_ri),
            (Int32Op::Sar, _) => self.shift(dst, a, b, n::sar_cl, e::sar_r32_ri),
            (Int32Op::Shr, _) => {
                self.shift(dst, a, b, n::shr_cl, e::shr_r32_ri)?;
                // Only a count of 0 keeps the sign bit.
                if matches!(b, Src::Imm(i) if i & 31 != 0) {
                    return Ok(());
                }
                self.put(e::test_r32(x(dst)?, x(dst)?));
                self.j(Flag::S, leave?)
            }
            (Int32Op::Add, _) => {
                match b {
                    Src::Reg(b) => {
                        let by = self.commute(dst, a, b)?;
                        self.put(e::add_r32(x(dst)?, x(by)?));
                    }
                    Src::Imm(i) => {
                        self.mov32(dst, a)?;
                        self.put(e::add_r32_ri(x(dst)?, i));
                    }
                }
                self.j(Flag::O, leave?)
            }
            (Int32Op::Sub, Src::Reg(b)) if dst == b && dst != a => {
                self.put(e::mov_r32(R11, x(a)?));
                self.put(e::sub_r32(R11, x(b)?));
                self.j(Flag::O, leave?)?;
                self.put(e::mov_r32(x(dst)?, R11));
                Ok(())
            }
            (Int32Op::Sub, _) => {
                self.mov32(dst, a)?;
                match b {
                    Src::Reg(b) => self.put(e::sub_r32(x(dst)?, x(b)?)),
                    Src::Imm(i) => self.op(n::sub_r32_ri(dst, i))?,
                }
                self.j(Flag::O, leave?)
            }
            (Int32Op::Min | Int32Op::Max, _) => {
                let by = match b {
                    Src::Reg(b) => self.commute(dst, a, b)?,
                    Src::Imm(i) => {
                        self.mov32(dst, a)?;
                        self.imm32(G11, i)?;
                        G11
                    }
                };
                self.cmp32(dst, Src::Reg(by))?;
                let other = if op == Int32Op::Min { Flag::G } else { Flag::L };
                self.op(n::cmovcc(other, dst, by))
            }
            (Int32Op::Imul, Src::Reg(b)) => {
                let by = self.commute(dst, a, b)?;
                self.put(e::imul_r32(x(dst)?, x(by)?));
                Ok(())
            }
            (Int32Op::Imul, Src::Imm(i)) => self.op(n::imul_r32_ri(dst, a, i)),
            (Int32Op::Mul | Int32Op::MulWide | Int32Op::MulZero, _) => {
                self.mul(op, dst, a, b, leave?)
            }
            (Int32Op::MulIn | Int32Op::MulLow, _) => self.int32(Int32Op::Imul, dst, a, b, None),
            (Int32Op::AddIn | Int32Op::AddLow, Src::Reg(b)) => {
                let by = self.commute(dst, a, b)?;
                self.put(e::add_r32(x(dst)?, x(by)?));
                Ok(())
            }
            (Int32Op::AddIn | Int32Op::AddLow, Src::Imm(i)) => {
                self.mov32(dst, a)?;
                self.put(e::add_r32_ri(x(dst)?, i));
                Ok(())
            }
            (Int32Op::SubIn | Int32Op::SubLow, Src::Reg(b)) if dst == b && dst != a => {
                self.put(e::mov_r32(R11, x(a)?));
                self.put(e::sub_r32(R11, x(b)?));
                self.put(e::mov_r32(x(dst)?, R11));
                Ok(())
            }
            (Int32Op::SubIn | Int32Op::SubLow, _) => {
                self.mov32(dst, a)?;
                match b {
                    Src::Reg(b) => self.put(e::sub_r32(x(dst)?, x(b)?)),
                    Src::Imm(i) => self.op(n::sub_r32_ri(dst, i))?,
                }
                Ok(())
            }
            (Int32Op::ShrIn, _) => self.shift(dst, a, b, n::shr_cl, e::shr_r32_ri),
            // Of a value that is not negative.
            (Int32Op::ModIn, Src::Imm(i)) if (i as u32).is_power_of_two() && i > 1 => {
                self.int32(Int32Op::And, dst, a, Src::Imm(i - 1), None)
            }
            (Int32Op::ModIn, _) if dst == RDX && a == RAX => {
                let by = match b {
                    Src::Reg(b) => b,
                    Src::Imm(i) => {
                        self.put(e::mov_r32_imm(R11, i as u32));
                        G11
                    }
                };
                self.op(Ok(n::cdq()))?;
                self.op(n::idiv_r32(by))
            }
            // The quotient by a power of 2 of a number that it divides is a shift.
            (Int32Op::Div, Src::Imm(i @ 2..)) if i & (i - 1) == 0 => {
                self.put(e::mov_r32(R11, x(a)?));
                self.put(e::and_r32_ri(R11, i - 1));
                self.j(Flag::Ne, leave?)?;
                self.int32(
                    Int32Op::Sar,
                    dst,
                    a,
                    Src::Imm(i.trailing_zeros() as i32),
                    None,
                )
            }
            (Int32Op::Div, _) if dst == RAX && a == RAX => self.div(b, leave?),
            (Int32Op::Mod, _) if dst == RDX && a == RAX => self.rem(b, leave?),
            (Int32Op::Div | Int32Op::Mod | Int32Op::ModIn, _) => Err(MachError::Range),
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
        // The sign bit of r11 is set if a factor is negative.
        self.put(e::mov_r32(R11, x(a)?));
        self.op(n::or_r32(G11, b))?;
        let by = self.commute(dst, a, b)?;
        self.put(e::imul_r32(x(dst)?, x(by)?));
        if let Some(wide) = wide {
            self.j(Flag::O, wide)?;
        }
        self.put(e::test_r32(x(dst)?, x(dst)?));
        self.j(Flag::E, zero)?;
        self.bind(back)
    }

    /// The factors can be gone: `mul_zero` left their sign in r11.
    fn br_negative(&mut self, _: Gp, _: Gp, to: Label) -> MachResult {
        self.put(e::test_r32(R11, R11));
        self.j(Flag::S, to)
    }

    fn clz32(&mut self, dst: Gp, a: Gp) -> MachResult {
        // The highest bit of 2a + 1 has the number 32 - clz(a), also for 0.
        self.put(e::mov_r32(R11, x(a)?));
        self.put(e::add(R11, R11));
        self.put(e::or_ri(R11, 1));
        self.op(n::bsr_r64(G11, G11))?;
        self.imm32(dst, 32)?;
        self.put(e::sub_r32(x(dst)?, R11));
        Ok(())
    }

    // ---- double ----

    fn float64(&mut self, op: FloatOp, dst: Fp, a: Fp, b: Fp) -> MachResult {
        let form = match op {
            FloatOp::Min | FloatOp::Max => return self.extreme(op == FloatOp::Max, dst, a, b),
            FloatOp::Add => e::addsd,
            FloatOp::Sub => e::subsd,
            FloatOp::Mul => e::mulsd,
            FloatOp::Div => e::divsd,
        };
        if dst != b || dst == a {
            self.fcopy(dst, a)?;
            self.put(form(d(dst)?, d(b)?));
        } else if matches!(op, FloatOp::Add | FloatOp::Mul) {
            self.put(form(d(dst)?, d(a)?));
        } else {
            self.fcopy(X15, a)?;
            self.put(form(d(X15)?, d(b)?));
            self.fcopy(dst, X15)?;
        }
        Ok(())
    }

    fn fneg(&mut self, dst: Fp, a: Fp) -> MachResult {
        self.imm(G11, 1 << 63)?;
        self.put(e::movq_xr(d(X15)?, R11));
        self.fcopy(dst, a)?;
        self.op(n::xorpd(dst, X15))
    }

    fn float_fn(&mut self, f: FloatFn, dst: Fp, a: Fp) -> MachResult {
        let done = self.new_label();
        match f {
            FloatFn::Sqrt => return self.op(n::sqrtsd(dst, a)),
            FloatFn::Abs => {
                self.fimm(X15, !(1 << 63))?;
                self.fcopy(dst, a)?;
                return self.op(n::andpd(dst, X15));
            }
            FloatFn::Fround => {
                self.op(n::cvtsd2ss(X15, a))?;
                return self.op(n::cvtss2sd(dst, X15));
            }
            FloatFn::Floor | FloatFn::Ceil | FloatFn::Trunc => self.integral(f, a)?,
            FloatFn::Round => {
                self.integral(FloatFn::Ceil, a)?;
                self.fimm(X14, (-0.5f64).to_bits())?;
                self.put(e::addsd(d(X14)?, d(X15)?));
                self.ucomisd(X14, a)?;
                // Not above `a`, or a NaN.
                self.j(Flag::Be, done)?;
                self.fimm(X14, (-1f64).to_bits())?;
                self.put(e::addsd(d(X15)?, d(X14)?));
            }
            FloatFn::Sign => {
                self.fcopy(X15, a)?;
                self.fimm(X14, 0)?;
                self.ucomisd(a, X14)?;
                // 0 and a NaN are their own sign. The constants keep the flags.
                self.j(Flag::E, done)?;
                self.fimm(X15, 1f64.to_bits())?;
                self.j(Flag::A, done)?;
                self.fimm(X15, (-1f64).to_bits())?;
            }
        }
        self.bind(done)?;
        self.fcopy(dst, X15)
    }

    fn int32_to_f64(&mut self, dst: Fp, src: Gp) -> MachResult {
        self.convert_int32(dst, src)
    }

    fn truncate_f64(&mut self, dst: Gp, src: Fp, leave: Label) -> MachResult {
        self.op(n::cvttsd2si_r64(G11, src))?;
        // A NaN and a number out of range give -2^63, the one number less 1 that has no 64-bit form.
        self.put(e::cmp_ri(R11, 1));
        self.j(Flag::O, leave)?;
        self.put(e::mov_r32(x(dst)?, R11));
        Ok(())
    }

    fn f64_to_int32(&mut self, dst: Gp, src: Fp, leave: Label) -> MachResult {
        let ok = self.new_label();
        self.put(e::cvttsd2si(R11, d(src)?));
        self.convert_int32(X15, G11)?;
        self.ucomisd(src, X15)?;
        self.j(Flag::P, leave)?;
        self.j(Flag::Ne, leave)?;
        self.put(e::test_r32(R11, R11));
        self.j(Flag::Ne, ok)?;
        // -0 is no int32.
        self.put(e::movq_rx(R11, d(src)?));
        self.put(e::test(R11, R11));
        self.j(Flag::Ne, leave)?;
        self.bind(ok)?;
        self.mov32(dst, G11)
    }

    // ---- typed arrays ----

    fn uint32_to_f64(&mut self, dst: Fp, src: Gp) -> MachResult {
        self.put(e::mov_r32(R11, x(src)?));
        self.op(n::xorpd(dst, dst))?;
        self.op(n::cvtsi2sd_r64(dst, G11))
    }

    fn view_slice(&mut self, dst: Gp, data: Gp, base: Gp, shift: u8) -> MachResult {
        self.op(n::movsxd(G11, base))?;
        let word = MemX {
            base: x(data)?,
            index: R11,
            shift,
            disp: 0,
        };
        self.put_r(e::lea_x(x(dst)?, word))
    }

    fn div_magic(&mut self, dst: Gp, u: Gp) -> MachResult {
        // `u` is in RAX (fixed), `dst` is RAX, RDX is clobbered.
        debug_assert_eq!(dst, RAX);
        debug_assert_eq!(u, RAX);
        self.put(e::mov_r32(R11, e::RAX));
        self.imm(RAX, (1u64 << 62) - 1)?;
        self.put(e::add(e::RAX, R11));
        self.op(n::xor_r32(RDX, RDX))?;
        self.op(n::div_r64(G11))
    }

    fn mod_magic(&mut self, dst: Gp, j: Gp, u: Gp, m: Gp) -> MachResult {
        // `j` is in RAX (fixed), `dst` is RDX, `u` and `m` are neither RAX nor RDX.
        debug_assert_eq!(dst, RDX);
        debug_assert_eq!(j, RAX);
        // Save zero-extended `j` in R11, shift RAX = j << 2, multiply by m -> RDX = q.
        self.put(e::mov_r32(R11, e::RAX));
        self.put(e::mov_r32(e::RAX, R11));
        self.put_r(e::shl_ri(e::RAX, 2))?;
        self.op(n::mul_r64(m))?;
        self.put(e::imul_r32(e::RDX, x(u)?));
        self.put(e::sub_r32(R11, e::RDX));
        self.put(e::mov_r32(e::RDX, R11));
        Ok(())
    }

    fn clamp_to_uint8(&mut self, dst: Gp, src: Fp) -> MachResult {
        self.fcopy(X15, src)?;
        // The second input for a NaN.
        self.op(n::xorpd(X14, X14))?;
        self.op(n::maxsd(X15, X14))?;
        self.fimm(X14, 255f64.to_bits())?;
        self.op(n::minsd(X15, X14))?;
        self.op(n::cvtsd2si_r32(dst, X15))
    }

    fn prove_clean(&mut self, index: Index) -> MachResult {
        if index.clean {
            let fine = self.new_label();
            self.put(e::mov_r32(R11, x(index.reg)?));
            self.put(e::cmp(R11, x(index.reg)?));
            self.j(Flag::E, fine)?;
            self.brk()?;
            self.bind(fine)?;
        }
        Ok(())
    }

    fn view_load(&mut self, ty: ViewType, to: Bits, data: Gp, index: Index) -> MachResult {
        let m = self.view_place(ty, data, index)?;
        match (ty, to) {
            (ViewType::Float32, Bits::Fp(to)) => {
                self.op(n::movss_load(to, m))?;
                self.op(n::cvtss2sd(to, to))
            }
            (ViewType::Float64, Bits::Fp(to)) => self.op(n::movsd_load(to, m)),
            (_, Bits::Gp(to)) => {
                let form = match ty {
                    ViewType::Int8 => n::movsx_load8,
                    ViewType::Uint8 | ViewType::Uint8Clamped => n::movzx_load8,
                    ViewType::Int16 => n::movsx_load16,
                    ViewType::Uint16 => n::movzx_load16,
                    ViewType::Int32 | ViewType::Uint32 => n::mov_load32,
                    ViewType::Float32 | ViewType::Float64 => return Err(MachError::Range),
                };
                self.op(form(to, m))
            }
            _ => Err(MachError::Range),
        }
    }

    fn view_store(&mut self, ty: ViewType, from: Bits, data: Gp, index: Index) -> MachResult {
        let m = self.view_place(ty, data, index)?;
        match (ty, from) {
            (ViewType::Float32, Bits::Fp(from)) => {
                // The `xorpd` ends the chain of the old value.
                self.op(n::xorpd(X15, X15))?;
                self.op(n::cvtsd2ss(X15, from))?;
                self.op(n::movss_store(m, X15))
            }
            (ViewType::Float64, Bits::Fp(from)) => self.op(n::movsd_store(m, from)),
            (_, Bits::Gp(from)) => {
                let form = match ty.shift() {
                    0 => n::mov_store8,
                    1 => n::mov_store16,
                    2 if ty != ViewType::Float32 => n::mov_store32,
                    _ => return Err(MachError::Range),
                };
                self.op(form(m, from))
            }
            _ => Err(MachError::Range),
        }
    }

    fn view_store_nan(&mut self, ty: ViewType, data: Gp, index: Index) -> MachResult {
        self.fimm(X14, f64::NAN.to_bits())?;
        self.view_store(ty, Bits::Fp(X14), data, index)
    }

    // ---- checks ----

    fn check_int32(&mut self, dst: Gp, src: Gp, leave: Label) -> MachResult {
        self.br_is_int32(src, false, leave)?;
        self.mov(dst, src)
    }

    fn check_number(&mut self, dst: Fp, src: Gp, leave: Label) -> MachResult {
        let (int, done) = (self.new_label(), self.new_label());
        self.tag()?;
        self.put(e::cmp(x(src)?, R11));
        self.j(Flag::Ae, int)?;
        self.put(e::test(x(src)?, R11));
        self.j(Flag::E, leave)?;
        self.put(e::add(R11, x(src)?));
        self.put(e::movq_xr(d(dst)?, R11));
        self.jmp(done)?;
        self.bind(int)?;
        self.convert_int32(dst, src)?;
        self.bind(done)
    }

    fn check_bool(&mut self, dst: Gp, src: Gp, leave: Label) -> MachResult {
        let low = bool_base(&self.v)? as i32;
        self.put(e::lea(R11, Mem::new(x(src)?, -low)));
        self.put(e::cmp_ri(R11, 1));
        self.j(Flag::A, leave)?;
        self.mov(dst, G11)
    }

    fn check_cell(&mut self, src: Gp, leave: Label) -> MachResult {
        self.imm(G11, self.v.not_cell_mask)?;
        self.put(e::test(x(src)?, R11));
        self.j(Flag::Ne, leave)
    }

    fn truncate_number(&mut self, dst: Gp, src: Gp, leave: Label) -> MachResult {
        let (int, done) = (self.new_label(), self.new_label());
        self.tag()?;
        self.put(e::cmp(x(src)?, R11));
        self.j(Flag::Ae, int)?;
        self.put(e::test(x(src)?, R11));
        self.j(Flag::E, leave)?;
        self.put(e::add(R11, x(src)?));
        self.put(e::movq_xr(d(X15)?, R11));
        self.truncate_f64(dst, X15, leave)?;
        self.jmp(done)?;
        self.bind(int)?;
        self.mov(dst, src)?;
        self.bind(done)
    }

    // ---- compare ----

    fn br_int32(&mut self, cond: Cond, a: Gp, b: Src, yes: Label) -> MachResult {
        self.cmp32(a, b)?;
        self.j(signed(cond), yes)
    }

    fn set_int32(&mut self, dst: Gp, cond: Cond, a: Gp, b: Src) -> MachResult {
        self.cmp32(a, b)?;
        self.set(dst, signed(cond))
    }

    fn br_f64(&mut self, cond: Cond, a: Fp, b: Fp, when: bool, to: Label) -> MachResult {
        // An unordered compare sets ZF, PF and CF: "above" is false for it, and so is "above or equal".
        let (a, b) = match cond {
            Cond::Lt | Cond::Le => (b, a),
            _ => (a, b),
        };
        self.ucomisd(a, b)?;
        match (cond, when) {
            (Cond::Lt | Cond::Gt, true) => self.j(Flag::A, to),
            (Cond::Lt | Cond::Gt, false) => self.j(Flag::Be, to),
            (Cond::Le | Cond::Ge, true) => self.j(Flag::Ae, to),
            (Cond::Le | Cond::Ge, false) => self.j(Flag::B, to),
            (Cond::Eq, true) | (Cond::Ne, false) => {
                let no = self.new_label();
                self.j(Flag::P, no)?;
                self.j(Flag::E, to)?;
                self.bind(no)
            }
            (Cond::Eq, false) | (Cond::Ne, true) => {
                self.j(Flag::P, to)?;
                self.j(Flag::Ne, to)
            }
        }
    }

    fn br_nan(&mut self, a: Fp, to: Label) -> MachResult {
        self.ucomisd(a, a)?;
        self.j(Flag::P, to)
    }

    fn set_f64(&mut self, dst: Gp, cond: Cond, a: Fp, b: Fp) -> MachResult {
        let (a, b) = match cond {
            Cond::Lt | Cond::Le => (b, a),
            _ => (a, b),
        };
        self.ucomisd(a, b)?;
        match cond {
            Cond::Lt | Cond::Gt => self.set(dst, Flag::A),
            Cond::Le | Cond::Ge => self.set(dst, Flag::Ae),
            Cond::Eq => {
                self.op(n::setcc(Flag::Np, G11))?;
                self.op(n::setcc(Flag::E, dst))?;
                self.op(n::and_r32(dst, G11))?;
                self.op(n::movzx_r8(dst, dst))
            }
            Cond::Ne => {
                self.op(n::setcc(Flag::P, G11))?;
                self.op(n::setcc(Flag::Ne, dst))?;
                self.op(n::or_r32(dst, G11))?;
                self.op(n::movzx_r8(dst, dst))
            }
        }
    }

    fn br_eq64(&mut self, a: Gp, b: Src64, when: bool, to: Label) -> MachResult {
        self.cmp64(a, b)?;
        self.j(if when { Flag::E } else { Flag::Ne }, to)
    }

    fn set_eq64(&mut self, dst: Gp, a: Gp, b: Src64) -> MachResult {
        self.cmp64(a, b)?;
        self.set(dst, Flag::E)
    }

    fn br_bool(&mut self, a: Gp, when: bool, to: Label) -> MachResult {
        self.put(e::test_r32(x(a)?, x(a)?));
        self.j(if when { Flag::Ne } else { Flag::E }, to)
    }

    fn not_bool(&mut self, dst: Gp, a: Gp) -> MachResult {
        self.mov32(dst, a)?;
        self.op(n::xor_r32_ri(dst, 1))
    }

    fn set_truthy_f64(&mut self, dst: Gp, a: Fp) -> MachResult {
        // Not equal to 0. An unordered compare says equal, so a NaN is false.
        self.op(n::xorpd(X15, X15))?;
        self.ucomisd(a, X15)?;
        self.set(dst, Flag::Ne)
    }

    fn br_is_int32(&mut self, v: Gp, when: bool, to: Label) -> MachResult {
        self.imm(G11, self.v.int32_tag)?;
        self.put(e::cmp(x(v)?, R11));
        self.j(if when { Flag::Ae } else { Flag::B }, to)
    }

    fn br_index(&mut self, index: Gp, limit: Gp, out: Label) -> MachResult {
        self.put(e::cmp_r32(x(index)?, x(limit)?));
        self.j(Flag::Ae, out)
    }

    fn br_index_at(&mut self, index: Gp, limit: Place, _: Gp, out: Label) -> MachResult {
        let m = self.place(limit)?;
        self.op(n::cmp_r32_m(index, m))?;
        self.j(Flag::Ae, out)
    }

    fn br_byte(&mut self, p: Place, v: u8, when: bool, to: Label) -> MachResult {
        let m = self.place(p)?;
        self.op(n::cmp_m8_imm(m, v))?;
        self.j(if when { Flag::E } else { Flag::Ne }, to)
    }

    fn br_byte_above(&mut self, p: Place, v: u8, when: bool, to: Label) -> MachResult {
        let m = self.place(p)?;
        self.op(n::cmp_m8_imm(m, v))?;
        self.j(if when { Flag::A } else { Flag::Be }, to)
    }

    fn br_none32(&mut self, p: Place, any: &[u32], out: Label) -> MachResult {
        let (last, first) = any.split_last().ok_or(MachError::Range)?;
        let m = self.mem(p)?;
        let good = self.new_label();
        for &v in first {
            self.put(e::cmp_m32_ri(m, v as i32));
            self.j(Flag::E, good)?;
        }
        self.put(e::cmp_m32_ri(m, *last as i32));
        self.j(Flag::Ne, out)?;
        self.bind(good)
    }

    fn br_none_ic(&mut self, p: Place, any: &[u32], out: Label) -> MachResult {
        let (last, first) = any.split_last().ok_or(MachError::Range)?;
        let m = self.place(p)?;
        let good = self.new_label();
        for &w in first {
            self.load_ic(G11, w)?;
            self.op(n::cmp_r32_m(G11, m))?;
            self.j(Flag::E, good)?;
        }
        self.load_ic(G11, *last)?;
        self.op(n::cmp_r32_m(G11, m))?;
        self.j(Flag::Ne, out)?;
        self.bind(good)
    }

    fn br_number(&mut self, v: Gp, when: bool, to: Label) -> MachResult {
        // A number has a bit of the tag; no other Value has one.
        self.tag()?;
        self.put(e::test(x(v)?, R11));
        self.j(if when { Flag::Ne } else { Flag::E }, to)
    }

    fn br_not_in_mask(&mut self, a: Gp, mask: u32, out: Label) -> MachResult {
        if mask.is_power_of_two() {
            self.put(e::cmp_r32_ri(x(a)?, mask.trailing_zeros() as i32));
            return self.j(Flag::Ne, out);
        }
        self.put(e::mov_r32_imm(R11, mask));
        self.put(e::bt_r32(R11, x(a)?));
        self.j(Flag::Ae, out)
    }

    // ---- box ----

    fn box_int32(&mut self, dst: Gp, src: Gp) -> MachResult {
        // Also for 1 register: the high half gets 0.
        self.put(e::mov_r32(x(dst)?, x(src)?));
        self.imm(G11, self.v.int32_tag)?;
        self.put(e::or(x(dst)?, R11));
        Ok(())
    }

    fn box_f64(&mut self, dst: Gp, src: Fp) -> MachResult {
        self.box_scratch(src)?;
        self.mov(dst, G11)
    }

    fn box_bool(&mut self, dst: Gp, src: Gp) -> MachResult {
        let low = bool_base(&self.v)? as i32;
        self.mov32(dst, src)?;
        self.put(e::add_r32_ri(x(dst)?, low));
        Ok(())
    }

    fn store_boxed(&mut self, form: Repr, from: Bits, to: Place) -> MachResult {
        match (form, from) {
            (Repr::Tagged, Bits::Gp(r)) => return self.store64(r, to),
            (Repr::Tagged, Bits::At(p)) => return self.copy(to, p),
            (Repr::Int32, Bits::Gp(r)) => {
                self.put(e::mov_r32(R11, x(r)?));
                self.tag_scratch()?;
            }
            (Repr::Bool, Bits::Gp(r)) => self.box_bool(G11, r)?,
            (Repr::Int32 | Repr::Bool, Bits::At(p)) => {
                self.load32(G11, p)?;
                return self.store_boxed(form, Bits::Gp(G11), to);
            }
            (Repr::Float64, Bits::Fp(f)) => self.box_scratch(f)?,
            (Repr::Float64, Bits::At(p)) => {
                self.fload(X14, p)?;
                self.box_scratch(X14)?;
            }
            _ => return Err(MachError::Range),
        }
        self.store64(G11, to)
    }

    fn load_unboxed(&mut self, form: Repr, to: Bits, from: Place) -> MachResult {
        match (form, to) {
            (Repr::Tagged, Bits::Gp(r)) => self.load64(r, from),
            (Repr::Int32, Bits::Gp(r)) => self.load32(r, from),
            (Repr::Bool, Bits::Gp(r)) => {
                let low = bool_base(&self.v)? as i32;
                self.load32(r, from)?;
                self.op(n::sub_r32_ri(r, low))
            }
            (Repr::Float64, Bits::Fp(f)) => {
                let (int, done) = (self.new_label(), self.new_label());
                let bit = self.offset_bit()?;
                let tag = self.v.int32_tag;
                if self.v.double_offset.wrapping_neg() != tag || tag as u32 != 0 {
                    return Err(MachError::Range);
                }
                let m = self.mem(from)?;
                // The high half says what the Value is: an int32 has the tag there.
                self.put(e::mov_load32(R11, Mem::new(m.base, m.disp + 4)));
                self.put(e::cmp_r32_ri(R11, (tag >> 32) as u32 as i32));
                self.j(Flag::Ae, int)?;
                self.put(e::mov_load(R11, m));
                self.put_r(e::rol_ri(R11, 64 - bit))?;
                self.put(e::sub_ri(R11, 1));
                self.put_r(e::rol_ri(R11, bit))?;
                self.put(e::movq_xr(d(f)?, R11));
                self.jmp(done)?;
                self.bind(int)?;
                self.put(e::mov_load32(R11, m));
                self.convert_int32(f, G11)?;
                self.bind(done)
            }
            (Repr::Tagged, Bits::At(p)) => self.copy(p, from),
            // A slot has the high half of the register that reads it: 0, as in a register (`lower/clean.rs`).
            (Repr::Int32, Bits::At(p)) => {
                self.load32(G11, from)?;
                self.store64(G11, p)
            }
            (Repr::Bool, Bits::At(p)) => {
                self.load_unboxed(form, Bits::Gp(G11), from)?;
                self.store64(G11, p)
            }
            (Repr::Float64, Bits::At(p)) => {
                self.load_unboxed(form, Bits::Fp(X14), from)?;
                self.fstore(X14, p)
            }
            _ => Err(MachError::Range),
        }
    }

    // ---- address ----

    fn add_signed(&mut self, r: Gp, by: i32) -> MachResult {
        if by != 0 {
            self.put(e::add_ri(x(r)?, by));
        }
        Ok(())
    }

    fn add_imm(&mut self, r: Gp, imm: u32) -> MachResult {
        self.put(e::add_ri(x(r)?, disp(imm)?));
        Ok(())
    }

    fn shape(&mut self, dst: Gp, cell: Gp, id: u32, align: u64) -> MachResult {
        if !align.is_power_of_two() {
            return Err(MachError::Range);
        }
        let low = align.trailing_zeros() as u8;
        self.load32(G11, Place::At(cell, disp(id)?))?;
        self.mov(dst, cell)?;
        self.put_r(e::shr_ri(x(dst)?, low))?;
        self.put_r(e::shl_ri(x(dst)?, low))?;
        self.put(e::or(x(dst)?, R11));
        Ok(())
    }

    fn field32(&mut self, dst: Gp, a: Gp, shift: u32, bits: u32) -> MachResult {
        self.mov32(dst, a)?;
        if shift > 0 {
            self.put_r(e::shr_r32_ri(x(dst)?, shift as u8))?;
        }
        if shift + bits < 32 {
            self.put(e::and_r32_ri(x(dst)?, (1 << bits) - 1));
        }
        Ok(())
    }

    // ---- the runtime table ----

    fn call_rt(&mut self, entry: u32, off: u32, arg: RtArg) -> MachResult<u32> {
        match arg {
            RtArg::None => {}
            RtArg::Reg(r) => self.mov(RCX, r)?,
            RtArg::Imm(v) => self.imm(RCX, v)?,
            RtArg::Pair(a, b) => {
                // The second one may be in the register of the first.
                self.put(e::mov_rr(R11, x(b)?));
                self.mov(RCX, a)?;
                self.put(e::mov_rr(R8, R11));
            }
            RtArg::Doubles(a, b) => {
                self.put(e::movq_rx(ARG3, d(a)?));
                if let Some(b) = b {
                    self.put(e::movq_rx(R8, d(b)?));
                }
            }
        }
        self.put(e::mov_rr(RDI, R15));
        self.put(e::mov_rr(RSI, R13));
        self.put(e::mov_r32_imm(ARG2, off));
        self.call_entry(entry)
    }

    fn budget_dec(&mut self, budget: u32, poll: Label) -> MachResult {
        let m = Mem::new(R15, disp(budget)?);
        self.put(e::mov_load(R11, m));
        self.put(e::sub_ri(R11, 1));
        // `mov` keeps the flags of the `sub`.
        self.put(e::mov_store(m, R11));
        self.j(Flag::Le, poll)
    }

    fn alloc_cell(&mut self, room: &Room, dst: Gp, temps: (Gp, Gp), slow: Label) -> MachResult {
        let (rd, t, u) = (x(dst)?, x(temps.0)?, x(temps.1)?);
        let cursor = Mem::new(R11, disp(room.cursor)?);
        self.put(e::mov_load(R11, Mem::new(R15, disp(room.heap)?)));
        self.put(e::mov_load(t, cursor));
        self.put(e::lea(u, Mem::new(t, disp(room.size)?)));
        self.put(e::cmp_load(u, Mem::new(R11, disp(room.limit)?)));
        self.j(Flag::A, slow)?;
        self.put(e::mov_store(cursor, u));
        self.put(e::mov_rr(rd, t));
        // The word of its bit: 64 bits stand for 512 bytes.
        let inside = disp((1u32 << room.page) - 1)?;
        self.put(e::mov_rr(u, t));
        self.put_r(e::shr_ri(u, 9))?;
        self.put(e::and_r32_ri(u, inside >> 9));
        self.put(e::and_ri(t, !inside));
        let word = MemX {
            base: t,
            index: u,
            shift: 3,
            disp: disp(room.bits)?,
        };
        self.put_r(e::lea_x(t, word))?;
        self.put(e::mov_load(R11, Mem::new(t, 0)));
        self.put(e::mov_rr(u, rd));
        self.put_r(e::shr_ri(u, 3))?;
        self.op(n::bts(G11, temps.1))?;
        self.put(e::mov_store(Mem::new(t, 0), R11));
        Ok(())
    }

    fn count_down(&mut self, dst: Gp, src: Gp, poll: Label) -> MachResult {
        self.mov(dst, src)?;
        self.put(e::sub_ri(x(dst)?, 1));
        self.j(Flag::Le, poll)
    }

    fn chunk_end(&mut self, dst: Gp, i: Gp, limit: Gp, budget: Gp, temp: Option<Gp>) -> MachResult {
        let t = temp.ok_or(MachError::Range)?;
        let clamped = self.new_label();
        self.op(n::movsxd(t, limit))?;
        self.op(n::movsxd(G11, i))?;
        self.put(e::sub(x(t)?, R11));
        self.put(e::cmp_ri(x(t)?, 4096));
        self.j(Flag::Le, clamped)?;
        self.imm32(t, 4096)?;
        self.bind(clamped)?;
        self.imm32(G11, 1)?;
        self.put(e::cmp_ri(x(budget)?, 0));
        self.op(n::cmovcc(Flag::G, G11, budget))?;
        self.put(e::cmp(x(t)?, R11));
        self.op(n::cmovcc(Flag::G, t, G11))?;
        self.mov32(dst, i)?;
        self.put(e::add_r32(x(dst)?, x(t)?));
        Ok(())
    }

    fn chunk_budget(
        &mut self,
        dst: Gp,
        i: Gp,
        end: Gp,
        budget: Gp,
        temp: Option<Gp>,
    ) -> MachResult {
        let t = temp.ok_or(MachError::Range)?;
        self.op(n::movsxd(G11, end))?;
        self.op(n::movsxd(t, i))?;
        self.put(e::sub(R11, x(t)?));
        self.mov(dst, budget)?;
        self.put(e::sub(x(dst)?, R11));
        Ok(())
    }

    fn chunk_poll(&mut self, dst: Gp, src: Gp, poll: Label) -> MachResult {
        self.mov(dst, src)?;
        self.put(e::cmp_ri(x(dst)?, 0));
        self.j(Flag::Le, poll)
    }

    fn chunk_base(&mut self, dst: Gp, i: Gp, budget: Gp) -> MachResult {
        self.op(n::movsxd(G11, i))?;
        self.mov(dst, budget)?;
        self.put(e::add(x(dst)?, R11));
        Ok(())
    }

    fn chunk_store(&mut self, base: Gp, i: Gp, budget: u32, temp: Option<Gp>) -> MachResult {
        let t = temp.ok_or(MachError::Range)?;
        self.op(n::movsxd(G11, i))?;
        self.mov(t, base)?;
        self.put(e::sub(x(t)?, R11));
        self.store64(t, Place::Cx(budget))
    }

    fn exit_chunk_store(&mut self, base: ExitLoc, iv: ExitLoc, budget: u32) -> MachResult {
        // Preserve RAX across the cold stub using scratch XMM15 so deopt dump sees every GP intact.
        self.put(e::movq_xr(d(X15)?, e::RAX));
        match base {
            ExitLoc::Reg(r) => self.mov(RAX, r)?,
            ExitLoc::Spill(k) => self.load64(RAX, Place::Spill(k))?,
            ExitLoc::Frame(off) => self.load64(RAX, Place::Frame(off))?,
        }
        match iv {
            ExitLoc::Reg(r) => {
                if r == RAX {
                    self.put(e::movq_rx(R11, d(X15)?));
                    self.op(n::movsxd(G11, G11))?;
                } else {
                    self.op(n::movsxd(G11, r))?;
                }
            }
            ExitLoc::Spill(k) => {
                self.load32(G11, Place::Spill(k))?;
                self.op(n::movsxd(G11, G11))?;
            }
            ExitLoc::Frame(off) => {
                self.load32(G11, Place::Frame(off))?;
                self.op(n::movsxd(G11, G11))?;
            }
        }
        self.put(e::sub(e::RAX, R11));
        self.store64(RAX, Place::Cx(budget))?;
        self.put(e::movq_rx(e::RAX, d(X15)?));
        Ok(())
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
        let (&[r_lim, ..], &[v0, v1, v_scale, ..]) = (free_gp, free_fp) else {
            return Ok(());
        };
        let check_alias = |this: &mut Self, dst: Gp, src: Gp| -> MachResult {
            if dst == src {
                return Ok(());
            }
            let ok = this.new_label();
            this.put(e::cmp(x(dst)?, x(src)?));
            this.j(Flag::E, ok)?;
            this.mov(G11, dst)?;
            this.put(e::sub(R11, x(src)?));
            this.put(e::add_ri(R11, 31));
            this.put(e::cmp_ri(R11, 63));
            this.j(Flag::B, scalar)?;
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
        // Require at least 4 elements remaining.
        self.op(n::movsxd(r_lim, end))?;
        self.op(n::movsxd(G11, iv))?;
        self.put(e::sub(x(r_lim)?, R11));
        self.put(e::cmp_ri(x(r_lim)?, 4));
        self.j(Flag::L, scalar)?;
        self.put(e::mov_r32(x(iv)?, x(iv)?));
        self.put(e::mov_r32(x(r_lim)?, x(end)?));
        self.op(n::sub_r32_ri(r_lim, 4))?;
        match plan {
            SimdF64::MulDstAddSrc { scale, .. }
            | SimdF64::AddDstMulSrc { scale, .. }
            | SimdF64::Scale { scale, .. } => {
                self.op(n::movapd(v_scale, scale))?;
                self.op(n::unpcklpd(v_scale, v_scale))?;
            }
            SimdF64::Binary { .. } => {}
        }
        let loop_top = self.new_label();
        self.bind(loop_top)?;
        let dst = match plan {
            SimdF64::MulDstAddSrc {
                dst,
                src,
                sub,
                dst_first,
                ..
            } => {
                self.op(n::movupd_load(v0, n::Place::Index(dst, iv, 0)))?;
                self.op(n::movupd_load(v1, n::Place::Index(dst, iv, 16)))?;
                self.op(n::mulpd(v0, v_scale))?;
                self.op(n::mulpd(v1, v_scale))?;
                self.op(n::movupd_load(X14, n::Place::Index(src, iv, 0)))?;
                self.op(n::movupd_load(X15, n::Place::Index(src, iv, 16)))?;
                if !sub {
                    self.op(n::addpd(v0, X14))?;
                    self.op(n::addpd(v1, X15))?;
                } else if dst_first {
                    self.op(n::subpd(v0, X14))?;
                    self.op(n::subpd(v1, X15))?;
                } else {
                    self.op(n::subpd(X14, v0))?;
                    self.op(n::subpd(X15, v1))?;
                    self.op(n::movapd(v0, X14))?;
                    self.op(n::movapd(v1, X15))?;
                }
                dst
            }
            SimdF64::AddDstMulSrc {
                dst,
                src,
                sub,
                dst_first,
                ..
            } => {
                self.op(n::movupd_load(v0, n::Place::Index(src, iv, 0)))?;
                self.op(n::movupd_load(v1, n::Place::Index(src, iv, 16)))?;
                self.op(n::mulpd(v0, v_scale))?;
                self.op(n::mulpd(v1, v_scale))?;
                self.op(n::movupd_load(X14, n::Place::Index(dst, iv, 0)))?;
                self.op(n::movupd_load(X15, n::Place::Index(dst, iv, 16)))?;
                if !sub {
                    self.op(n::addpd(v0, X14))?;
                    self.op(n::addpd(v1, X15))?;
                } else if dst_first {
                    self.op(n::subpd(X14, v0))?;
                    self.op(n::subpd(X15, v1))?;
                    self.op(n::movapd(v0, X14))?;
                    self.op(n::movapd(v1, X15))?;
                } else {
                    self.op(n::subpd(v0, X14))?;
                    self.op(n::subpd(v1, X15))?;
                }
                dst
            }
            SimdF64::Binary { dst, a, b, op } => {
                self.op(n::movupd_load(v0, n::Place::Index(a, iv, 0)))?;
                self.op(n::movupd_load(v1, n::Place::Index(a, iv, 16)))?;
                self.op(n::movupd_load(X14, n::Place::Index(b, iv, 0)))?;
                self.op(n::movupd_load(X15, n::Place::Index(b, iv, 16)))?;
                match op {
                    FloatOp::Add => {
                        self.op(n::addpd(v0, X14))?;
                        self.op(n::addpd(v1, X15))?;
                    }
                    FloatOp::Sub => {
                        self.op(n::subpd(v0, X14))?;
                        self.op(n::subpd(v1, X15))?;
                    }
                    FloatOp::Mul => {
                        self.op(n::mulpd(v0, X14))?;
                        self.op(n::mulpd(v1, X15))?;
                    }
                    _ => return Err(MachError::Range),
                }
                dst
            }
            SimdF64::Scale {
                dst,
                src,
                op,
                src_first,
                ..
            } => {
                if op == FloatOp::Sub && !src_first {
                    self.op(n::movapd(v0, v_scale))?;
                    self.op(n::movapd(v1, v_scale))?;
                    self.op(n::movupd_load(X14, n::Place::Index(src, iv, 0)))?;
                    self.op(n::movupd_load(X15, n::Place::Index(src, iv, 16)))?;
                    self.op(n::subpd(v0, X14))?;
                    self.op(n::subpd(v1, X15))?;
                } else {
                    self.op(n::movupd_load(v0, n::Place::Index(src, iv, 0)))?;
                    self.op(n::movupd_load(v1, n::Place::Index(src, iv, 16)))?;
                    match op {
                        FloatOp::Add => {
                            self.op(n::addpd(v0, v_scale))?;
                            self.op(n::addpd(v1, v_scale))?;
                        }
                        FloatOp::Sub => {
                            self.op(n::subpd(v0, v_scale))?;
                            self.op(n::subpd(v1, v_scale))?;
                        }
                        FloatOp::Mul => {
                            self.op(n::mulpd(v0, v_scale))?;
                            self.op(n::mulpd(v1, v_scale))?;
                        }
                        _ => return Err(MachError::Range),
                    }
                }
                dst
            }
        };
        // Canonical NaN safety: fall back to scalar before storing if any of the 4 lanes is NaN.
        self.op(n::movapd(X14, v0))?;
        self.op(n::cmpunordpd(X14, v0))?;
        self.op(n::movapd(X15, v1))?;
        self.op(n::cmpunordpd(X15, v1))?;
        self.op(n::orpd(X14, X15))?;
        self.op(n::movmskpd(G11, X14))?;
        self.put(e::cmp_r32_ri(R11, 0));
        self.j(Flag::Ne, scalar)?;
        self.op(n::movupd_store(n::Place::Index(dst, iv, 0), v0))?;
        self.op(n::movupd_store(n::Place::Index(dst, iv, 16), v1))?;
        self.put(e::add_r32_ri(x(iv)?, 4));
        self.put(e::cmp_r32(x(iv)?, x(r_lim)?));
        self.j(Flag::Le, loop_top)
    }

    fn simd_u8_reduce(
        &mut self,
        kind: U8Reduce,
        data: Gp,
        iv: Gp,
        end: Gp,
        acc: Bits,
        free_gp: &[Gp],
        free_fp: &[Fp],
        scalar: Label,
    ) -> MachResult {
        let &[r_ptr, r_lim, ..] = free_gp else {
            return Ok(());
        };
        if matches!(kind, U8Reduce::Sum { .. }) && free_fp.is_empty() {
            return Ok(());
        }
        // Require at least 16 bytes remaining.
        self.op(n::movsxd(r_lim, end))?;
        self.op(n::movsxd(G11, iv))?;
        self.put(e::sub(x(r_lim)?, R11));
        self.put(e::cmp_ri(x(r_lim)?, 16));
        self.j(Flag::L, scalar)?;
        // If summing into a checked Int32 accumulator, ensure a 4096-byte chunk (<= 1,044,480) cannot overflow i32.
        if let (U8Reduce::Sum { checked: true }, Bits::Gp(acc_gp)) = (kind, acc) {
            self.put(e::cmp_r32_ri(x(acc_gp)?, i32::MAX - 4096 * 255));
            self.j(Flag::G, scalar)?;
        }
        // If summing into a Float64 accumulator, require exact safe-int53 (`|acc| <= 2^52`, not -0.0).
        if let (U8Reduce::Sum { .. }, Bits::Fp(acc_fp)) = (kind, acc) {
            self.put(e::movq_rx(R11, d(acc_fp)?));
            self.imm(r_ptr, 1u64 << 63)?;
            self.put(e::cmp(R11, x(r_ptr)?));
            self.j(Flag::E, scalar)?;
            self.op(n::cvttsd2si_r64(r_ptr, acc_fp))?;
            self.op(n::cvtsi2sd_r64(X14, r_ptr))?;
            self.put(e::ucomisd(d(X14)?, d(acc_fp)?));
            self.j(Flag::P, scalar)?;
            self.j(Flag::Ne, scalar)?;
            self.imm(G11, 1u64 << 52)?;
            self.put(e::add(x(r_ptr)?, R11));
            self.imm(G11, 1u64 << 53)?;
            self.put(e::cmp(x(r_ptr)?, R11));
            self.j(Flag::A, scalar)?;
        }
        self.put(e::mov_r32(x(iv)?, x(iv)?));
        self.mov(r_ptr, data)?;
        self.put(e::add(x(r_ptr)?, x(iv)?));
        self.put(e::mov_r32(x(r_lim)?, x(end)?));
        self.op(n::sub_r32_ri(r_lim, 16))?;
        self.op(n::pxor(X14, X14))?;
        let loop_top = self.new_label();
        match kind {
            U8Reduce::Xor => {
                let Bits::Gp(acc_gp) = acc else {
                    return Err(MachError::Range);
                };
                self.bind(loop_top)?;
                self.op(n::movdqu_load(X15, n::Place::Base(r_ptr, 0)))?;
                self.op(n::pxor(X14, X15))?;
                self.put(e::add_ri(x(r_ptr)?, 16));
                self.put(e::add_r32_ri(x(iv)?, 16));
                self.put(e::cmp_r32(x(iv)?, x(r_lim)?));
                self.j(Flag::Le, loop_top)?;
                for shift in [8u8, 4, 2, 1] {
                    self.op(n::movapd(X15, X14))?;
                    self.op(n::psrldq(X15, shift))?;
                    self.op(n::pxor(X14, X15))?;
                }
                self.op(n::movd_to_gp(G11, X14))?;
                self.put(e::and_r32_ri(R11, 0xff));
                self.op(n::xor_r32(acc_gp, G11))
            }
            U8Reduce::Sum { .. } => {
                let v_zero = free_fp[0];
                self.op(n::pxor(v_zero, v_zero))?;
                self.bind(loop_top)?;
                self.op(n::movdqu_load(X15, n::Place::Base(r_ptr, 0)))?;
                self.op(n::psadbw(X15, v_zero))?;
                self.op(n::paddq(X14, X15))?;
                self.put(e::add_ri(x(r_ptr)?, 16));
                self.put(e::add_r32_ri(x(iv)?, 16));
                self.put(e::cmp_r32(x(iv)?, x(r_lim)?));
                self.j(Flag::Le, loop_top)?;
                self.op(n::pshufd(X15, X14, 0x4e))?;
                self.op(n::paddq(X14, X15))?;
                self.op(n::movq_to_gp(G11, X14))?;
                match acc {
                    Bits::Gp(acc_gp) => {
                        self.put(e::add_r32(x(acc_gp)?, R11));
                        Ok(())
                    }
                    Bits::Fp(acc_fp) => {
                        self.op(n::cvttsd2si_r64(r_ptr, acc_fp))?;
                        self.put(e::add(x(r_ptr)?, R11));
                        self.op(n::cvtsi2sd_r64(acc_fp, r_ptr))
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
        self.op(n::movsxd(r_lim, end))?;
        self.op(n::movsxd(r_i, iv))?;
        self.mov(G11, r_lim)?;
        self.put(e::sub(R11, x(r_i)?));
        self.put(e::cmp_ri(R11, 4));
        self.j(Flag::L, scalar)?;
        // Safe-Int53 pre-check on `acc`: exact integer, not -0.0, |acc| <= 2^52.
        self.put(e::movq_rx(R11, d(acc)?));
        self.imm(r_acc, 1u64 << 63)?;
        self.put(e::cmp(R11, x(r_acc)?));
        self.j(Flag::E, scalar)?;
        self.op(n::cvttsd2si_r64(r_acc, acc))?;
        self.op(n::cvtsi2sd_r64(X14, r_acc))?;
        self.put(e::ucomisd(d(X14)?, d(acc)?));
        self.j(Flag::P, scalar)?;
        self.j(Flag::Ne, scalar)?;
        self.mov(G11, r_acc)?;
        self.imm(r_lim, 1u64 << 52)?;
        self.put(e::add(R11, x(r_lim)?));
        self.imm(r_lim, 1u64 << 53)?;
        self.put(e::cmp(R11, x(r_lim)?));
        self.j(Flag::A, scalar)?;
        // 4x unrolled integer sum: sum_{k=0..3} (i + k) = 4*i + 6.
        self.op(n::movsxd(r_lim, end))?;
        self.put(e::sub_ri(x(r_lim)?, 4));
        let loop_top = self.new_label();
        self.bind(loop_top)?;
        self.mov(G11, r_i)?;
        self.put_r(e::shl_ri(R11, 2))?;
        self.put(e::add_ri(R11, 6));
        if sub {
            self.put(e::sub(x(r_acc)?, R11));
        } else {
            self.put(e::add(x(r_acc)?, R11));
        }
        self.put(e::add_ri(x(r_i)?, 4));
        self.put(e::cmp(x(r_i)?, x(r_lim)?));
        self.j(Flag::Le, loop_top)?;
        self.put(e::mov_r32(x(iv)?, x(r_i)?));
        self.op(n::cvtsi2sd_r64(acc, r_acc))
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
        self.put(e::cmp_r32(x(iv)?, x(end)?));
        self.j(Flag::Ge, scalar)?;
        // Safe-Int53 pre-check on `acc`: exact integer, not -0.0, |acc| <= 2^52.
        self.put(e::movq_rx(R11, d(acc)?));
        self.imm(r_acc, 1u64 << 63)?;
        self.put(e::cmp(R11, x(r_acc)?));
        self.j(Flag::E, scalar)?;
        self.op(n::cvttsd2si_r64(r_acc, acc))?;
        self.op(n::cvtsi2sd_r64(X14, r_acc))?;
        self.put(e::ucomisd(d(X14)?, d(acc)?));
        self.j(Flag::P, scalar)?;
        self.j(Flag::Ne, scalar)?;
        self.mov(G11, r_acc)?;
        self.imm(r_rem, 1u64 << 52)?;
        self.put(e::add(R11, x(r_rem)?));
        self.imm(r_rem, 1u64 << 53)?;
        self.put(e::cmp(R11, x(r_rem)?));
        self.j(Flag::A, scalar)?;
        // Compute initial `r_rem = iv % u` (iv >= 0, u >= 1). Save RAX/RDX in X15/X14 if live.
        let save_rax = !free_gp.contains(&RAX) || r_acc == RAX;
        let save_rdx = !free_gp.contains(&RDX) || r_acc == RDX;
        if save_rax {
            self.put(e::movq_xr(d(X15)?, e::RAX));
        }
        if save_rdx {
            self.put(e::movq_xr(d(X14)?, e::RDX));
        }
        self.put(e::mov_r32(R11, x(u)?));
        if iv != RAX {
            self.put(e::mov_r32(e::RAX, x(iv)?));
        }
        self.op(n::xor_r32(RDX, RDX))?;
        self.op(n::idiv_r32(G11))?;
        if r_rem != RDX {
            self.put(e::mov_r32(x(r_rem)?, e::RDX));
        }
        if save_rdx && r_rem != RDX {
            self.put(e::movq_rx(e::RDX, d(X14)?));
        }
        if save_rax {
            self.put(e::movq_rx(e::RAX, d(X15)?));
        }
        let loop_top = self.new_label();
        let fast4 = self.new_label();
        let slow_one = self.new_label();
        let done = self.new_label();
        self.bind(loop_top)?;
        self.put(e::mov_r32(R11, x(u)?));
        self.put(e::sub_r32(R11, x(r_rem)?));
        self.put(e::cmp_r32_ri(R11, 4));
        self.j(Flag::L, slow_one)?;
        self.put(e::mov_r32(R11, x(end)?));
        self.put(e::sub_r32(R11, x(iv)?));
        self.put(e::cmp_r32_ri(R11, 4));
        self.j(Flag::L, slow_one)?;
        self.bind(fast4)?;
        self.mov(G11, r_rem)?;
        self.put_r(e::shl_ri(R11, 2))?;
        self.put(e::add_ri(R11, 6));
        self.put(e::add(x(r_acc)?, R11));
        self.put(e::add_r32_ri(x(r_rem)?, 4));
        self.put(e::add_r32_ri(x(iv)?, 4));
        self.put(e::mov_r32(R11, x(u)?));
        self.put(e::sub_r32(R11, x(r_rem)?));
        self.put(e::cmp_r32_ri(R11, 4));
        self.j(Flag::L, done)?;
        self.put(e::mov_r32(R11, x(end)?));
        self.put(e::sub_r32(R11, x(iv)?));
        self.put(e::cmp_r32_ri(R11, 4));
        self.j(Flag::Ge, fast4)?;
        self.bind(done)?;
        self.op(n::xor_r32(G11, G11))?;
        self.put(e::cmp_r32(x(r_rem)?, x(u)?));
        self.op(n::cmovcc(Flag::E, r_rem, G11))?;
        self.put(e::cmp_r32(x(iv)?, x(end)?));
        self.j(Flag::L, loop_top)?;
        let finish = self.new_label();
        self.jmp(finish)?;
        self.bind(slow_one)?;
        self.put(e::add(x(r_acc)?, x(r_rem)?));
        self.put(e::add_r32_ri(x(r_rem)?, 1));
        self.op(n::xor_r32(G11, G11))?;
        self.put(e::cmp_r32(x(r_rem)?, x(u)?));
        self.op(n::cmovcc(Flag::E, r_rem, G11))?;
        self.put(e::add_r32_ri(x(iv)?, 1));
        self.put(e::cmp_r32(x(iv)?, x(end)?));
        self.j(Flag::L, loop_top)?;
        self.bind(finish)?;
        self.op(n::cvtsi2sd_r64(acc, r_acc))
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
        self.put(e::cmp_r32(x(iv)?, x(end)?));
        self.j(Flag::Ge, scalar)?;
        // Load unboxed i32 payload from `[cell + 8*idx]` (idx proven >= 0).
        self.put(e::mov_r32(R11, x(idx)?));
        self.op(n::mov_load32(r_acc, n::Place::Index(cell, G11, 0)))?;
        if checked {
            // Chunk has <= 4096 iters and each `j % u < u`, so added sum < (u << 12).
            self.op(n::movsxd(r_rem, u))?;
            self.put_r(e::shl_ri(x(r_rem)?, 12))?;
            self.op(n::movsxd(G11, r_acc))?;
            self.put(e::add(x(r_rem)?, R11));
            self.imm(G11, i32::MAX as u64)?;
            self.put(e::cmp(x(r_rem)?, R11));
            self.j(Flag::G, scalar)?;
        }
        // Compute initial `r_rem = iv % u` (iv >= 0, u >= 1). Save RAX/RDX in X15/X14 if live.
        let save_rax = !free_gp.contains(&RAX) || r_acc == RAX;
        let save_rdx = !free_gp.contains(&RDX) || r_acc == RDX;
        if save_rax {
            self.put(e::movq_xr(d(X15)?, e::RAX));
        }
        if save_rdx {
            self.put(e::movq_xr(d(X14)?, e::RDX));
        }
        self.put(e::mov_r32(R11, x(u)?));
        if iv != RAX {
            self.put(e::mov_r32(e::RAX, x(iv)?));
        }
        self.op(n::xor_r32(RDX, RDX))?;
        self.op(n::idiv_r32(G11))?;
        if r_rem != RDX {
            self.put(e::mov_r32(x(r_rem)?, e::RDX));
        }
        if save_rdx && r_rem != RDX {
            self.put(e::movq_rx(e::RDX, d(X14)?));
        }
        if save_rax {
            self.put(e::movq_rx(e::RAX, d(X15)?));
        }
        let loop_top = self.new_label();
        let fast4 = self.new_label();
        let slow_one = self.new_label();
        let done = self.new_label();
        let finish = self.new_label();
        self.bind(loop_top)?;
        self.put(e::mov_r32(R11, x(u)?));
        self.put(e::sub_r32(R11, x(r_rem)?));
        self.put(e::cmp_r32_ri(R11, 4));
        self.j(Flag::L, slow_one)?;
        self.put(e::mov_r32(R11, x(end)?));
        self.put(e::sub_r32(R11, x(iv)?));
        self.put(e::cmp_r32_ri(R11, 4));
        self.j(Flag::L, slow_one)?;
        self.bind(fast4)?;
        self.put(e::mov_r32(R11, x(r_rem)?));
        self.put_r(e::shl_r32_ri(R11, 2))?;
        self.put(e::add_r32_ri(R11, 6));
        self.put(e::add_r32(x(r_acc)?, R11));
        self.put(e::add_r32_ri(x(r_rem)?, 4));
        self.put(e::add_r32_ri(x(iv)?, 4));
        self.put(e::mov_r32(R11, x(u)?));
        self.put(e::sub_r32(R11, x(r_rem)?));
        self.put(e::cmp_r32_ri(R11, 4));
        self.j(Flag::L, done)?;
        self.put(e::mov_r32(R11, x(end)?));
        self.put(e::sub_r32(R11, x(iv)?));
        self.put(e::cmp_r32_ri(R11, 4));
        self.j(Flag::Ge, fast4)?;
        self.bind(done)?;
        self.op(n::xor_r32(G11, G11))?;
        self.put(e::cmp_r32(x(r_rem)?, x(u)?));
        self.op(n::cmovcc(Flag::E, r_rem, G11))?;
        self.put(e::cmp_r32(x(iv)?, x(end)?));
        self.j(Flag::L, loop_top)?;
        self.jmp(finish)?;
        self.bind(slow_one)?;
        self.put(e::add_r32(x(r_acc)?, x(r_rem)?));
        self.put(e::add_r32_ri(x(r_rem)?, 1));
        self.op(n::xor_r32(G11, G11))?;
        self.put(e::cmp_r32(x(r_rem)?, x(u)?));
        self.op(n::cmovcc(Flag::E, r_rem, G11))?;
        self.put(e::add_r32_ri(x(iv)?, 1));
        self.put(e::cmp_r32(x(iv)?, x(end)?));
        self.j(Flag::L, loop_top)?;
        self.bind(finish)?;
        // Box `r_acc` and store once back to `[cell + 8*idx]`.
        self.box_int32(r_acc, r_acc)?;
        self.put(e::mov_r32(R11, x(idx)?));
        self.op(n::mov_store(n::Place::Index(cell, G11, 0), r_acc))
    }

    fn barrier(
        &mut self,
        host: Gp,
        state: u32,
        heap: u32,
        threshold: u32,
        slow: Label,
    ) -> MachResult {
        self.put(e::mov_load(R11, Mem::new(R15, disp(heap)?)));
        self.put(e::movzx_load8(R11, Mem::new(R11, disp(threshold)?)));
        self.op(n::cmp_r8_m(G11, n::Place::Base(host, disp(state)?)))?;
        self.j(Flag::Ae, slow)
    }

    // ---- the seams ----

    fn enter_record(&mut self) -> MachResult<Vec<UnwindRow>> {
        let rows = self.push_record(true)?;
        self.put(e::mov_rr(R15, RDI));
        self.put(e::mov_rr(R13, RSI));
        Ok(rows)
    }

    fn leave_record(&mut self) -> MachResult<Vec<UnwindRow>> {
        let rows = self.pop_record();
        Ok(self.last(e::ret(), rows))
    }

    fn enter_record_t(&mut self, resume: bool) -> MachResult<Vec<UnwindRow>> {
        let mut rows = Vec::new();
        if resume {
            // A T0 handler jumps here with the entry state: no record, the CFA at rsp + 8.
            let at = self.offset();
            rows.push(UnwindRow::Cfa {
                at,
                reg: UnwindReg::Rsp,
                off: 8,
            });
            for reg in [
                UnwindReg::Rbp,
                UnwindReg::R13,
                UnwindReg::R14,
                UnwindReg::R15,
            ] {
                rows.push(UnwindRow::Restored { at, reg });
            }
        }
        // A pad P is no prolog: no Win64 codes for it.
        rows.extend(self.push_record(!resume)?);
        self.put(e::mov_rr(R15, RDI));
        self.put(e::mov_rr(R13, ARG2));
        self.put(e::mov_rr(e::RAX, ARG3));
        Ok(rows)
    }

    fn leave_t(&mut self, pc: Gp, fp: Gp, table: u32) -> MachResult<Vec<UnwindRow>> {
        // The arguments (cx, pc, fp, acc): each is written after its last read.
        let args = [RAX, RCX, RDX, Gp(6), Gp(7)];
        if args.contains(&pc) || args.contains(&fp) || pc == fp {
            return Err(MachError::Range);
        }
        self.put(e::mov_rr(ARG3, e::RAX));
        self.put(e::mov_rr(RSI, x(pc)?));
        self.put(e::mov_rr(ARG2, x(fp)?));
        self.put(e::mov_rr(RDI, R15));
        // r11 = [cx + table + 8 * the byte at pc].
        self.put(e::movzx_load8(R11, Mem::new(RSI, 0)));
        self.put_r(e::shl_ri(R11, 3))?;
        self.put(e::add(R11, RDI));
        self.put(e::mov_load(R11, Mem::new(R11, disp(table)?)));
        let rows = self.pop_record();
        // On Windows a jump with REX.W is the end of an epilogue: the walk then knows that the record is
        // gone.
        let jump = if cfg!(windows) {
            e::jmp_r_w(R11)
        } else {
            e::jmp_r(R11)
        };
        Ok(self.last(jump, rows))
    }

    fn native_stack_check(&mut self, limit: u32, overflow: Label) -> MachResult {
        self.put(e::mov_load(R11, Mem::new(R15, disp(limit)?)));
        self.put(e::cmp(RSP, R11));
        self.j(Flag::Be, overflow)
    }

    fn pad(&mut self) -> MachResult {
        self.asm.pad();
        Ok(())
    }

    fn pad_jc(&mut self) -> MachResult {
        self.put(e::endbr64());
        Ok(())
    }

    fn marker(&mut self, vector: Option<u32>) -> MachResult {
        let i = e::sti();
        debug_assert_eq!(i.as_bytes(), [super::RESUME]);
        self.put(i);
        // T0 goes on behind the marker and the call of a site: a `nop` of 5 bytes.
        self.asm.put(&[0x0f, 0x1f, 0x44, 0x00, 0x00]);
        match vector {
            Some(at) => self.load_data(Place::At(MACHINE.info, disp(at)?)),
            None => Ok(()),
        }
    }

    fn site_call(&mut self, s: &super::Site<'_>, way: Label) -> MachResult {
        // T1 has the place in r8, the callee in rsi, the offset in edx and the limit in ecx.
        const PLACE: Gp = Gp(8);
        if let This::New(target, _) = s.this {
            self.mov(RAX, target)?;
        }
        self.put(e::lea(x(PLACE)?, Mem::new(R13, s.place)));
        for (i, &a) in s.args.iter().enumerate() {
            self.load64(Gp(10), Place::Frame(a))?;
            self.store64(Gp(10), Place::At(PLACE, s.first - 8 * i as i32))?;
        }
        self.load64(Gp(6), Place::Frame(s.callee))?;
        match s.this {
            This::At(at) => self.load64(RAX, Place::Frame(at))?,
            This::Bits(v) => self.imm64(RAX, v)?,
            This::New(_, slot) => self.imm64(Gp(10), slot.into())?,
        }
        self.put(e::mov_r32_imm(e::RCX, s.limit));
        // The last byte of this instruction is the marker, right before the call.
        self.put(e::mov_r32_imm(
            e::RDX,
            u32::from(super::RESUME) << 24 | s.off,
        ));
        let i = e::call_rel32(0)?;
        // The return to a site loads the data register.
        self.linked(i, Form::X64Rel32, Target::Local(way))
    }

    fn site_way(&mut self, entry: u32) -> MachResult {
        let i = e::load_disp32(R11, Mem::new(R15, 0));
        self.linked(i, Form::X64Disp32, Target::Runtime(entry))?;
        self.put(e::jmp_r(R11));
        Ok(())
    }

    fn direct_entry_off(&self, limit: u32) -> u32 {
        // The pad 4, the record 14, the arguments 9, the stack check 12 bytes and the displacement of the
        // limit, the FunctionInfo 9, the accumulator 7.
        let disp = match limit {
            0 => 0,
            1..=127 => 1,
            _ => 4,
        };
        4 + 14 + 9 + 12 + disp + 9 + 7
    }

    fn fill(&mut self, n: u32) -> MachResult {
        const X2: Fp = Fp(2);
        if n < 4 {
            for i in 0..n {
                self.store64(RAX, Place::Frame(disp(8 * i)?))?;
            }
            return Ok(());
        }
        // 2 for each store, up to 1 past the end.
        self.put(e::movq_xr(d(X2)?, e::RAX));
        self.op(n::punpcklqdq(X2, X2))?;
        let pairs = n.div_ceil(2);
        if pairs > 32 {
            // 4 for each pass, up to 3 past the end.
            let next = self.new_label();
            self.put(e::mov_rr(R11, R13));
            self.put(e::lea(ARG3, Mem::new(R13, disp(8 * n)?)));
            self.bind(next)?;
            self.op(n::movups_store(n::Place::Base(G11, 0), X2))?;
            self.op(n::movups_store(n::Place::Base(G11, 16), X2))?;
            self.put(e::add_ri(R11, 32));
            self.put(e::cmp(R11, ARG3));
            return self.j(Flag::B, next);
        }
        for i in 0..pairs {
            self.op(n::movups_store(n::Place::Base(VM_FP, disp(16 * i)?), X2))?;
        }
        Ok(())
    }

    fn to_site(&mut self, pc: Gp, vector: u32) -> MachResult {
        // The site needs no load of its own. The marker is the byte before the call (5 bytes).
        self.load_data(Place::At(MACHINE.back, disp(vector)?))?;
        self.put(e::lea(R11, Mem::new(x(pc)?, 1 + 5)));
        self.put(e::push(R11));
        self.put(e::ret());
        Ok(())
    }

    fn spill_alloc(&mut self, slots: u32) -> MachResult<Vec<UnwindRow>> {
        if slots == 0 {
            return Ok(Vec::new());
        }
        let size = super::area(slots);
        self.put(e::sub_ri(RSP, disp(size)?));
        Ok(vec![UnwindRow::Alloc {
            at: self.offset(),
            size,
        }])
    }

    fn spill_free(&mut self, slots: u32) -> MachResult {
        if slots > 0 {
            self.put(e::add_ri(RSP, disp(super::area(slots))?));
        }
        Ok(())
    }

    // ---- the exits ----

    fn exit_stub(&mut self, shared: Label) -> MachResult<u32> {
        let at = self.offset();
        let i = e::call_rel32(0)?;
        self.linked(i, Form::X64Rel32, Target::Local(shared))?;
        Ok(at)
    }

    fn dump(&mut self, text: Label) -> MachResult {
        self.put(e::sub_ri(RSP, DUMPS + PAD));
        for (i, &f) in MACHINE.fp.iter().enumerate() {
            self.fstore(f, Place::At(G_RSP, 8 * i as i32))?;
        }
        for r in 0..16 {
            self.store64(Gp(r), Place::At(G_RSP, 128 + 8 * i32::from(r)))?;
        }
        let i = e::lea_rip(R11, 0);
        self.linked(i, Form::X64Rel32, Target::Local(text))?;
        self.store64(G11, Place::At(G_RSP, 128 + 248))
    }

    fn deopt_call(&mut self, entry: u32) -> MachResult {
        // The return address of the stub less the stub (5 bytes) less the text start.
        self.load64(RDX, Place::At(G_RSP, DUMPS + PAD))?;
        self.put(e::sub_ri(ARG2, 5));
        self.load64(G11, Place::At(G_RSP, 128 + 248))?;
        self.put(e::sub(ARG2, R11));
        self.put(e::lea(ARG3, Mem::new(RSP, 128)));
        self.put(e::mov_rr(R8, RSP));
        self.put(e::mov_rr(RDI, R15));
        self.put(e::mov_rr(RSI, R13));
        self.call_entry(entry)?;
        // The dumps, the pad and the return address of the stub.
        self.put(e::add_ri(RSP, DUMPS + PAD + 8));
        Ok(())
    }
}

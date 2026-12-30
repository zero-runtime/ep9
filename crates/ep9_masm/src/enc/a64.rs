//! The AArch64 encoder of the T1 subset: 64-bit integer forms, one 32-bit word per function.
//!
//! A register operand is an X register, [`XZR`] or [`SP`]. In each operand the Arm ARM gives
//! register number 31 one meaning: the zero register or the stack pointer. A function refuses
//! the other one ([`EncError::Sp`], [`EncError::Zr`]), so a word never means another register
//! than the one the caller named.
//!
//! A branch takes its byte distance from the branch word. A load or store takes its byte
//! offset. A field that a relocation writes later gets 0, and the emitter records it with
//! [`crate::Assembler::a64`]:
//!
//! | Function | Instruction | Field form |
//! |---|---|---|
//! | [`b`], [`bl`] | B, BL | [`crate::Form::A64Branch26`] |
//! | [`b_cond`], [`cbz`], [`cbnz`] | B.cond, CBZ, CBNZ | [`crate::Form::A64Branch19`] |
//! | [`tbz`], [`tbnz`] | TBZ, TBNZ | [`crate::Form::A64Branch14`] |
//! | [`ldr`], [`str()`] | LDR, STR (X register, unsigned scaled offset) | [`crate::Form::A64Ldst64Imm12`] |
//! | [`adr`] | ADR | [`crate::Form::A64Adr21`] |
//!
//! In unit text, a relocated [`crate::Form::A64Ldst64Imm12`] field must be in an [`ldr`] through
//! x27 (a RW word) or x28 (an isolate row): `finalize_unit` runs `check_register_loads`, which
//! refuses each other word. A [`str()`] with a relocated field is for JIT code only, because
//! `finalize_jit` does not run that check. T1 code must not use it: the T1 body is also the A3
//! body (H38 D13).
//!
//! The other functions have no field form. The words equal the `llvm-mc` words of
//! `tests/golden/a64-enc.txt` (H38 R8).

/// A 64-bit general register (X0-X30), the zero register [`XZR`] or the stack pointer [`SP`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Reg(u8);

impl Reg {
    /// The register Xn, n = 0 to 30; `None` for any other n.
    pub const fn x(n: u8) -> Option<Reg> {
        if n <= 30 { Some(Reg(n)) } else { None }
    }

    /// The register number in an instruction field: 0-30, or 31 for both [`XZR`] and [`SP`].
    pub const fn code(self) -> u32 {
        if self.0 >= 31 { 31 } else { self.0 as u32 }
    }
}

macro_rules! x_regs {
    ($($name:ident = $n:literal,)+) => {
        $(
            #[doc = concat!("The register X", stringify!($n), ".")]
            pub const $name: Reg = Reg($n);
        )+
    };
}

x_regs! {
    X0 = 0, X1 = 1, X2 = 2, X3 = 3, X4 = 4, X5 = 5, X6 = 6, X7 = 7, X8 = 8, X9 = 9, X10 = 10,
    X11 = 11, X12 = 12, X13 = 13, X14 = 14, X15 = 15, X16 = 16, X17 = 17, X18 = 18, X19 = 19,
    X20 = 20, X21 = 21, X22 = 22, X23 = 23, X24 = 24, X25 = 25, X26 = 26, X27 = 27, X28 = 28,
    X29 = 29, X30 = 30,
}

/// The zero register (number 31 in an operand that reads or writes a general register).
pub const XZR: Reg = Reg(31);
/// The stack pointer (number 31 in a base operand or an add/sub immediate operand).
pub const SP: Reg = Reg(32);
/// The frame pointer, X29.
pub const FP: Reg = X29;
/// The link register, X30.
pub const LR: Reg = X30;

/// A condition of [`b_cond`] (the Arm ARM condition codes; NV is not in the subset).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Cond {
    /// Equal (Z = 1).
    Eq = 0,
    /// Not equal.
    Ne = 1,
    /// Unsigned higher or same (carry set).
    Hs = 2,
    /// Unsigned lower (carry clear).
    Lo = 3,
    /// Negative.
    Mi = 4,
    /// Positive or zero.
    Pl = 5,
    /// Signed overflow.
    Vs = 6,
    /// No signed overflow.
    Vc = 7,
    /// Unsigned higher.
    Hi = 8,
    /// Unsigned lower or same.
    Ls = 9,
    /// Signed greater or equal.
    Ge = 10,
    /// Signed less.
    Lt = 11,
    /// Signed greater.
    Gt = 12,
    /// Signed less or equal.
    Le = 13,
    /// Always.
    Al = 14,
}

/// The shift of the second register of a shifted-register form; the amount is 0 to 63.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shift {
    /// Logical shift left.
    Lsl(u32),
    /// Logical shift right.
    Lsr(u32),
    /// Arithmetic shift right.
    Asr(u32),
}

impl Shift {
    /// No shift (`lsl #0`).
    pub const NONE: Shift = Shift::Lsl(0);
}

/// The addressing mode of [`ldp`] and [`stp`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PairMode {
    /// `[base, #offset]`: no writeback.
    Offset,
    /// `[base, #offset]!`: the base is written before the access.
    Pre,
    /// `[base], #offset`: the base is written after the access.
    Post,
}

/// Why a function gives no word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncError {
    /// [`SP`] in an operand where number 31 is the zero register (or in a branch register).
    Sp,
    /// [`XZR`] in an operand where number 31 is the stack pointer (or in a branch register).
    Zr,
    /// An immediate, offset, shift, bit number or distance out of the form's range.
    Range,
    /// An offset or distance that is not a multiple of the form's scale (4 or 8).
    Alignment,
    /// A form that the Arm ARM calls CONSTRAINED UNPREDICTABLE: a pair load into one register
    /// twice, or a pair access with writeback whose base is also a transfer register.
    Unpredictable,
}

/// An operand where 31 is the zero register.
const fn zr(r: Reg) -> Result<u32, EncError> {
    if r.0 == SP.0 {
        Err(EncError::Sp)
    } else {
        Ok(r.code())
    }
}

/// An operand where 31 is the stack pointer.
const fn sp(r: Reg) -> Result<u32, EncError> {
    if r.0 == XZR.0 {
        Err(EncError::Zr)
    } else {
        Ok(r.code())
    }
}

/// A branch register: X0-X30 only.
const fn xn(r: Reg) -> Result<u32, EncError> {
    match r.0 {
        31 => Err(EncError::Zr),
        32 => Err(EncError::Sp),
        n => Ok(n as u32),
    }
}

/// `value / scale` as a signed field of `bits` bits.
fn signed(value: i64, scale: i64, bits: u32) -> Result<u32, EncError> {
    if value % scale != 0 {
        return Err(EncError::Alignment);
    }
    let v = value / scale;
    if !(-(1i64 << (bits - 1))..1i64 << (bits - 1)).contains(&v) {
        return Err(EncError::Range);
    }
    Ok((v as u32) & ((1u32 << bits) - 1))
}

fn move_wide(op: u32, rd: Reg, imm: u16, shift: u32) -> Result<u32, EncError> {
    if !shift.is_multiple_of(16) || shift > 48 {
        return Err(EncError::Range);
    }
    Ok(op | (shift / 16) << 21 | u32::from(imm) << 5 | zr(rd)?)
}

/// `movz rd, #imm, lsl #shift`: rd = imm << shift (shift 0, 16, 32 or 48).
pub fn movz(rd: Reg, imm: u16, shift: u32) -> Result<u32, EncError> {
    move_wide(0xd280_0000, rd, imm, shift)
}

/// `movk rd, #imm, lsl #shift`: the 16 bits at `shift` of rd become imm.
pub fn movk(rd: Reg, imm: u16, shift: u32) -> Result<u32, EncError> {
    move_wide(0xf280_0000, rd, imm, shift)
}

/// `movn rd, #imm, lsl #shift`: rd = !(imm << shift).
pub fn movn(rd: Reg, imm: u16, shift: u32) -> Result<u32, EncError> {
    move_wide(0x9280_0000, rd, imm, shift)
}

/// `mov rd, rm`: `orr rd, xzr, rm`, or `add rd, rm, #0` when one of them is [`SP`].
pub fn mov(rd: Reg, rm: Reg) -> Result<u32, EncError> {
    if rd == SP || rm == SP {
        add_imm(rd, rm, 0, false)
    } else {
        orr(rd, XZR, rm, Shift::NONE)
    }
}

fn add_sub_imm(op: u32, rd: u32, rn: Reg, imm12: u32, lsl12: bool) -> Result<u32, EncError> {
    if imm12 > 0xfff {
        return Err(EncError::Range);
    }
    Ok(op | u32::from(lsl12) << 22 | imm12 << 10 | sp(rn)? << 5 | rd)
}

/// `add rd, rn, #imm12` (`lsl #12` when `lsl12`); rd and rn may be [`SP`].
pub fn add_imm(rd: Reg, rn: Reg, imm12: u32, lsl12: bool) -> Result<u32, EncError> {
    add_sub_imm(0x9100_0000, sp(rd)?, rn, imm12, lsl12)
}

/// `sub rd, rn, #imm12` (`lsl #12` when `lsl12`); rd and rn may be [`SP`].
pub fn sub_imm(rd: Reg, rn: Reg, imm12: u32, lsl12: bool) -> Result<u32, EncError> {
    add_sub_imm(0xd100_0000, sp(rd)?, rn, imm12, lsl12)
}

/// `adds rd, rn, #imm12`: sets the flags; rd may be [`XZR`], rn may be [`SP`].
pub fn adds_imm(rd: Reg, rn: Reg, imm12: u32, lsl12: bool) -> Result<u32, EncError> {
    add_sub_imm(0xb100_0000, zr(rd)?, rn, imm12, lsl12)
}

/// `subs rd, rn, #imm12`: sets the flags; rd may be [`XZR`], rn may be [`SP`].
pub fn subs_imm(rd: Reg, rn: Reg, imm12: u32, lsl12: bool) -> Result<u32, EncError> {
    add_sub_imm(0xf100_0000, zr(rd)?, rn, imm12, lsl12)
}

/// `cmp rn, #imm12`: `subs xzr, rn, #imm12`.
pub fn cmp_imm(rn: Reg, imm12: u32, lsl12: bool) -> Result<u32, EncError> {
    subs_imm(XZR, rn, imm12, lsl12)
}

/// A shifted-register form: every register operand is X0-X30 or [`XZR`].
fn shifted(op: u32, rd: Reg, rn: Reg, rm: Reg, sh: Shift) -> Result<u32, EncError> {
    let (kind, amount) = match sh {
        Shift::Lsl(a) => (0, a),
        Shift::Lsr(a) => (1, a),
        Shift::Asr(a) => (2, a),
    };
    if amount > 63 {
        return Err(EncError::Range);
    }
    Ok(op | kind << 22 | zr(rm)? << 16 | amount << 10 | zr(rn)? << 5 | zr(rd)?)
}

/// `add rd, rn, rm, <shift>`.
pub fn add(rd: Reg, rn: Reg, rm: Reg, sh: Shift) -> Result<u32, EncError> {
    shifted(0x8b00_0000, rd, rn, rm, sh)
}

/// `sub rd, rn, rm, <shift>`.
pub fn sub(rd: Reg, rn: Reg, rm: Reg, sh: Shift) -> Result<u32, EncError> {
    shifted(0xcb00_0000, rd, rn, rm, sh)
}

/// `adds rd, rn, rm, <shift>`: sets the flags.
pub fn adds(rd: Reg, rn: Reg, rm: Reg, sh: Shift) -> Result<u32, EncError> {
    shifted(0xab00_0000, rd, rn, rm, sh)
}

/// `subs rd, rn, rm, <shift>`: sets the flags.
pub fn subs(rd: Reg, rn: Reg, rm: Reg, sh: Shift) -> Result<u32, EncError> {
    shifted(0xeb00_0000, rd, rn, rm, sh)
}

/// `cmp rn, rm, <shift>`: `subs xzr, rn, rm, <shift>`.
pub fn cmp(rn: Reg, rm: Reg, sh: Shift) -> Result<u32, EncError> {
    subs(XZR, rn, rm, sh)
}

/// `and rd, rn, rm, <shift>`.
pub fn and(rd: Reg, rn: Reg, rm: Reg, sh: Shift) -> Result<u32, EncError> {
    shifted(0x8a00_0000, rd, rn, rm, sh)
}

/// `orr rd, rn, rm, <shift>`.
pub fn orr(rd: Reg, rn: Reg, rm: Reg, sh: Shift) -> Result<u32, EncError> {
    shifted(0xaa00_0000, rd, rn, rm, sh)
}

/// `eor rd, rn, rm, <shift>`.
pub fn eor(rd: Reg, rn: Reg, rm: Reg, sh: Shift) -> Result<u32, EncError> {
    shifted(0xca00_0000, rd, rn, rm, sh)
}

/// `ands rd, rn, rm, <shift>`: sets the flags.
pub fn ands(rd: Reg, rn: Reg, rm: Reg, sh: Shift) -> Result<u32, EncError> {
    shifted(0xea00_0000, rd, rn, rm, sh)
}

/// `tst rn, rm, <shift>`: `ands xzr, rn, rm, <shift>`.
pub fn tst(rn: Reg, rm: Reg, sh: Shift) -> Result<u32, EncError> {
    ands(XZR, rn, rm, sh)
}

/// UBFM or SBFM with `immr`, `imms` (checked by the caller: each 0 to 63, and 0 to 31 in a W form).
fn bitfield(op: u32, rd: Reg, rn: Reg, immr: u32, imms: u32) -> Result<u32, EncError> {
    Ok(op | immr << 16 | imms << 10 | zr(rn)? << 5 | zr(rd)?)
}

/// `lsl rd, rn, #shift` (shift 0 to 63): `ubfm rd, rn, #(-shift mod 64), #(63 - shift)`.
pub fn lsl_imm(rd: Reg, rn: Reg, shift: u32) -> Result<u32, EncError> {
    if shift > 63 {
        return Err(EncError::Range);
    }
    bitfield(0xd340_0000, rd, rn, (64 - shift) % 64, 63 - shift)
}

/// `lsr rd, rn, #shift` (shift 0 to 63): `ubfm rd, rn, #shift, #63`.
pub fn lsr_imm(rd: Reg, rn: Reg, shift: u32) -> Result<u32, EncError> {
    if shift > 63 {
        return Err(EncError::Range);
    }
    bitfield(0xd340_0000, rd, rn, shift, 63)
}

/// `asr rd, rn, #shift` (shift 0 to 63): `sbfm rd, rn, #shift, #63`.
pub fn asr_imm(rd: Reg, rn: Reg, shift: u32) -> Result<u32, EncError> {
    if shift > 63 {
        return Err(EncError::Range);
    }
    bitfield(0x9340_0000, rd, rn, shift, 63)
}

/// LDR or STR of an X register, unsigned offset 0 to 32,760, a multiple of 8.
fn ldst_uimm(op: u32, rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    if offset % 8 != 0 {
        return Err(EncError::Alignment);
    }
    if !(0..=8 * 0xfff).contains(&offset) {
        return Err(EncError::Range);
    }
    Ok(op | ((offset / 8) as u32) << 10 | sp(rn)? << 5 | zr(rt)?)
}

/// `ldr rt, [rn, #offset]`: offset 0 to 32,760, a multiple of 8 ([`crate::Form::A64Ldst64Imm12`]).
pub fn ldr(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    ldst_uimm(0xf940_0000, rt, rn, offset)
}

/// `str rt, [rn, #offset]`: offset 0 to 32,760, a multiple of 8 ([`crate::Form::A64Ldst64Imm12`]).
///
/// A relocated offset field is for JIT code only: unit text takes a relocated field only in an
/// [`ldr`] (`check_register_loads` in `finalize_unit`), and `finalize_jit` does not check it.
pub fn str(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    ldst_uimm(0xf900_0000, rt, rn, offset)
}

/// LDUR or STUR of an X register, signed offset -256 to 255.
fn ldst_unscaled(op: u32, rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    if !(-256..=255).contains(&offset) {
        return Err(EncError::Range);
    }
    Ok(op | ((offset as u32) & 0x1ff) << 12 | sp(rn)? << 5 | zr(rt)?)
}

/// `ldur rt, [rn, #offset]`: offset -256 to 255 (a frame slot below fp, such as fp-72).
pub fn ldur(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    ldst_unscaled(0xf840_0000, rt, rn, offset)
}

/// `stur rt, [rn, #offset]`: offset -256 to 255.
pub fn stur(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    ldst_unscaled(0xf800_0000, rt, rn, offset)
}

/// LDP or STP of 2 X registers, offset -512 to 504, a multiple of 8.
fn pair(
    load: bool,
    rt1: Reg,
    rt2: Reg,
    rn: Reg,
    offset: i64,
    mode: PairMode,
) -> Result<u32, EncError> {
    let imm7 = signed(offset, 8, 7)?;
    let (t1, t2, n) = (zr(rt1)?, zr(rt2)?, sp(rn)?);
    let writeback = mode != PairMode::Offset;
    if (load && rt1 == rt2) || (writeback && (rn == rt1 || rn == rt2)) {
        return Err(EncError::Unpredictable);
    }
    let mode = match mode {
        PairMode::Post => 1,
        PairMode::Offset => 2,
        PairMode::Pre => 3,
    };
    Ok(0xa800_0000 | mode << 23 | u32::from(load) << 22 | imm7 << 15 | t2 << 10 | n << 5 | t1)
}

/// `ldp rt1, rt2, [rn, #offset]` (with `!` for [`PairMode::Pre`]; `[rn], #offset` for
/// [`PairMode::Post`]): offset -512 to 504, a multiple of 8.
pub fn ldp(rt1: Reg, rt2: Reg, rn: Reg, offset: i64, mode: PairMode) -> Result<u32, EncError> {
    pair(true, rt1, rt2, rn, offset, mode)
}

/// `stp rt1, rt2, [rn, #offset]` (the modes of [`ldp`]).
pub fn stp(rt1: Reg, rt2: Reg, rn: Reg, offset: i64, mode: PairMode) -> Result<u32, EncError> {
    pair(false, rt1, rt2, rn, offset, mode)
}

/// `b <distance>`: +-128 MiB, a multiple of 4 ([`crate::Form::A64Branch26`]).
pub fn b(distance: i64) -> Result<u32, EncError> {
    Ok(0x1400_0000 | signed(distance, 4, 26)?)
}

/// `bl <distance>`: +-128 MiB, a multiple of 4 ([`crate::Form::A64Branch26`]).
pub fn bl(distance: i64) -> Result<u32, EncError> {
    Ok(0x9400_0000 | signed(distance, 4, 26)?)
}

/// `b.<cond> <distance>`: +-1 MiB, a multiple of 4 ([`crate::Form::A64Branch19`]).
pub fn b_cond(cond: Cond, distance: i64) -> Result<u32, EncError> {
    Ok(0x5400_0000 | signed(distance, 4, 19)? << 5 | cond as u32)
}

/// `cbz rt, <distance>`: +-1 MiB, a multiple of 4 ([`crate::Form::A64Branch19`]).
pub fn cbz(rt: Reg, distance: i64) -> Result<u32, EncError> {
    Ok(0xb400_0000 | signed(distance, 4, 19)? << 5 | zr(rt)?)
}

/// `cbnz rt, <distance>`: +-1 MiB, a multiple of 4 ([`crate::Form::A64Branch19`]).
pub fn cbnz(rt: Reg, distance: i64) -> Result<u32, EncError> {
    Ok(0xb500_0000 | signed(distance, 4, 19)? << 5 | zr(rt)?)
}

fn test_bit(op: u32, rt: Reg, bit: u32, distance: i64) -> Result<u32, EncError> {
    if bit > 63 {
        return Err(EncError::Range);
    }
    Ok(op | (bit >> 5) << 31 | (bit & 31) << 19 | signed(distance, 4, 14)? << 5 | zr(rt)?)
}

/// `tbz rt, #bit, <distance>`: bit 0 to 63; +-32 KiB, a multiple of 4
/// ([`crate::Form::A64Branch14`]).
pub fn tbz(rt: Reg, bit: u32, distance: i64) -> Result<u32, EncError> {
    test_bit(0x3600_0000, rt, bit, distance)
}

/// `tbnz rt, #bit, <distance>`: bit 0 to 63; +-32 KiB, a multiple of 4
/// ([`crate::Form::A64Branch14`]).
pub fn tbnz(rt: Reg, bit: u32, distance: i64) -> Result<u32, EncError> {
    test_bit(0x3700_0000, rt, bit, distance)
}

/// `br rn`: an indirect jump (rn = X0-X30).
pub fn br(rn: Reg) -> Result<u32, EncError> {
    Ok(0xd61f_0000 | xn(rn)? << 5)
}

/// `blr rn`: an indirect call (rn = X0-X30).
pub fn blr(rn: Reg) -> Result<u32, EncError> {
    Ok(0xd63f_0000 | xn(rn)? << 5)
}

/// `ret` (through X30).
pub const fn ret() -> u32 {
    0xd65f_03c0
}

/// `bti c`: the landing pad of an indirect call (a `nop` on a page without BTI).
pub const fn bti_c() -> u32 {
    0xd503_245f
}

/// `nop`.
pub const fn nop() -> u32 {
    0xd503_201f
}

/// `brk #imm`: a breakpoint trap.
pub const fn brk(imm: u16) -> u32 {
    0xd420_0000 | (imm as u32) << 5
}

// ---- T1 form T (the CALL car) ----

/// `adr rd, <distance>`: rd = the address of the byte `distance` bytes from this word, +-1 MiB
/// ([`crate::Form::A64Adr21`]). rd is X0-X30 or [`XZR`].
pub fn adr(rd: Reg, distance: i64) -> Result<u32, EncError> {
    if !(-(1i64 << 20)..1i64 << 20).contains(&distance) {
        return Err(EncError::Range);
    }
    let v = distance as u32;
    Ok(0x1000_0000 | (v & 3) << 29 | ((v >> 2) & 0x7_ffff) << 5 | zr(rd)?)
}

/// `udf #imm`: a permanently undefined word (it traps). Its low byte is the low byte of `imm`,
/// so `udf #0xfb` is the T1 resume marker (the first byte of the word in memory is 0xFB).
pub const fn udf(imm: u16) -> u32 {
    imm as u32
}

/// `bti jc`: the landing pad of an indirect call and of an indirect jump through any register
/// (a `nop` on a page without BTI). T1 form T puts it at its entry and at each resume point.
pub const fn bti_jc() -> u32 {
    0xd503_24df
}

/// `ldrb wt, [rn, #offset]`: the byte at `rn + offset` (offset 0 to 4095), zero-extended into
/// the 32-bit (and so the 64-bit) register t.
pub fn ldrb(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    if !(0..=0xfff).contains(&offset) {
        return Err(EncError::Range);
    }
    Ok(0x3940_0000 | (offset as u32) << 10 | sp(rn)? << 5 | zr(rt)?)
}

// ---- the number paths of T1 (S6 head 2) ----

/// A floating-point register, used as a double (`d0` to `d31`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FReg(u8);

impl FReg {
    /// `d<n>`; `None` above 31.
    pub const fn d(n: u8) -> Option<FReg> {
        if n < 32 { Some(FReg(n)) } else { None }
    }

    const fn code(self) -> u32 {
        self.0 as u32
    }
}

/// `d0`.
pub const D0: FReg = FReg(0);
/// `d1`.
pub const D1: FReg = FReg(1);
/// `d2`.
pub const D2: FReg = FReg(2);

/// `fmov dd, xn`: the 64 bits of `xn`.
pub fn fmov_dx(dd: FReg, rn: Reg) -> Result<u32, EncError> {
    Ok(0x9e67_0000 | zr(rn)? << 5 | dd.code())
}

/// `fmov xd, dn`: the 64 bits of `dn`.
pub fn fmov_xd(rd: Reg, dn: FReg) -> Result<u32, EncError> {
    Ok(0x9e66_0000 | dn.code() << 5 | zr(rd)?)
}

/// `scvtf dd, wn`: the int32 in the low half of `xn` as a double.
pub fn scvtf_dw(dd: FReg, rn: Reg) -> Result<u32, EncError> {
    Ok(0x1e62_0000 | zr(rn)? << 5 | dd.code())
}

/// `fcvtzs wd, dn`: `dn` rounded to zero as an int32 (saturating; a NaN gives 0), zero-extended
/// into `xd`.
pub fn fcvtzs_wd(rd: Reg, dn: FReg) -> Result<u32, EncError> {
    Ok(0x1e78_0000 | dn.code() << 5 | zr(rd)?)
}

/// A 2-source double operation.
const fn fp2(op: u32, dd: FReg, dn: FReg, dm: FReg) -> u32 {
    op | dm.code() << 16 | dn.code() << 5 | dd.code()
}

/// `fadd dd, dn, dm`.
pub const fn fadd(dd: FReg, dn: FReg, dm: FReg) -> u32 {
    fp2(0x1e60_2800, dd, dn, dm)
}

/// `fsub dd, dn, dm`.
pub const fn fsub(dd: FReg, dn: FReg, dm: FReg) -> u32 {
    fp2(0x1e60_3800, dd, dn, dm)
}

/// `fmul dd, dn, dm`.
pub const fn fmul(dd: FReg, dn: FReg, dm: FReg) -> u32 {
    fp2(0x1e60_0800, dd, dn, dm)
}

/// `fdiv dd, dn, dm`.
pub const fn fdiv(dd: FReg, dn: FReg, dm: FReg) -> u32 {
    fp2(0x1e60_1800, dd, dn, dm)
}

/// `fcmp dn, dm`. Unordered (a NaN): N = 0, Z = 0, C = 1, V = 1.
pub const fn fcmp(dn: FReg, dm: FReg) -> u32 {
    0x1e60_2000 | dm.code() << 16 | dn.code() << 5
}

/// `smull xd, wn, wm`: the 64-bit product of 2 int32.
pub fn smull(rd: Reg, rn: Reg, rm: Reg) -> Result<u32, EncError> {
    Ok(0x9b20_7c00 | zr(rm)? << 16 | zr(rn)? << 5 | zr(rd)?)
}

/// `tst xn, #(1 << bit)`.
pub fn tst_bit(rn: Reg, bit: u32) -> Result<u32, EncError> {
    if bit > 63 {
        return Err(EncError::Range);
    }
    Ok(0xf240_001f | ((64 - bit) & 63) << 16 | zr(rn)? << 5)
}

// ---- the short forms of T1 (S6 head 3b) ----

/// The fields `N:immr:imms` (bits 10 to 22) of the 64-bit logical immediate `v`: a run of ones,
/// rotated, in an element of 2 to 64 bits that repeats. [`EncError::Range`] for another value,
/// also for 0 and for all ones.
fn logical(v: u64) -> Result<u32, EncError> {
    if v == 0 || v == u64::MAX {
        return Err(EncError::Range);
    }
    let mut size = 64;
    while size > 2 {
        let half = size / 2;
        let mask = (1u64 << half) - 1;
        if v & mask != (v >> half) & mask {
            break;
        }
        size = half;
    }
    let mask = u64::MAX >> (64 - size);
    let e = v & mask;
    let ones = e.count_ones();
    // The bit where the run of ones starts. (With the bits 0 and `size - 1` set it goes over the top: it
    // starts above the zeros, which are the run then.)
    let top = e >> (size - 1) != 0;
    let first = if top && e & 1 != 0 {
        (!e).trailing_zeros() + size - ones
    } else {
        e.trailing_zeros()
    };
    // The right rotation of the run from bit 0 that gives the element, if it has 1 run only.
    let immr = (size - first) % size;
    let run = (1u64 << ones) - 1;
    if ((run >> immr) | (run << ((size - immr) % size))) & mask != e {
        return Err(EncError::Range);
    }
    let n = u32::from(size == 64);
    let imms = (!(2 * size - 1) & 0x3f) | (ones - 1);
    Ok(n << 22 | immr << 16 | imms << 10)
}

/// `and rd, rn, #imm` (a logical immediate, else [`EncError::Range`]); rd may be [`SP`].
pub fn and_imm(rd: Reg, rn: Reg, imm: u64) -> Result<u32, EncError> {
    Ok(0x9200_0000 | logical(imm)? | zr(rn)? << 5 | sp(rd)?)
}

/// `orr rd, rn, #imm` (a logical immediate, else [`EncError::Range`]); rd may be [`SP`].
pub fn orr_imm(rd: Reg, rn: Reg, imm: u64) -> Result<u32, EncError> {
    Ok(0xb200_0000 | logical(imm)? | zr(rn)? << 5 | sp(rd)?)
}

/// `eor rd, rn, #imm` (a logical immediate, else [`EncError::Range`]); rd may be [`SP`].
pub fn eor_imm(rd: Reg, rn: Reg, imm: u64) -> Result<u32, EncError> {
    Ok(0xd200_0000 | logical(imm)? | zr(rn)? << 5 | sp(rd)?)
}

/// `ands rd, rn, #imm` (a logical immediate, else [`EncError::Range`]): sets the flags.
pub fn ands_imm(rd: Reg, rn: Reg, imm: u64) -> Result<u32, EncError> {
    Ok(0xf200_0000 | logical(imm)? | zr(rn)? << 5 | zr(rd)?)
}

/// `tst rn, #imm`: `ands xzr, rn, #imm`.
pub fn tst_imm(rn: Reg, imm: u64) -> Result<u32, EncError> {
    ands_imm(XZR, rn, imm)
}

/// The 32-bit form of a data-processing word: bit 31 clear. The upper half of rd gets 0.
fn w(word: Result<u32, EncError>) -> Result<u32, EncError> {
    word.map(|w| w & 0x7fff_ffff)
}

/// `cmp wn, wm`.
pub fn cmp_w(rn: Reg, rm: Reg) -> Result<u32, EncError> {
    w(cmp(rn, rm, Shift::NONE))
}

/// `cmp wn, #imm12` (`lsl #12` when `lsl12`).
pub fn cmp_w_imm(rn: Reg, imm12: u32, lsl12: bool) -> Result<u32, EncError> {
    w(cmp_imm(rn, imm12, lsl12))
}

/// `adds wd, wn, wm`: sets the 32-bit flags.
pub fn adds_w(rd: Reg, rn: Reg, rm: Reg) -> Result<u32, EncError> {
    w(adds(rd, rn, rm, Shift::NONE))
}

/// `adds wd, wn, #imm12` (`lsl #12` when `lsl12`): sets the 32-bit flags.
pub fn adds_w_imm(rd: Reg, rn: Reg, imm12: u32, lsl12: bool) -> Result<u32, EncError> {
    w(adds_imm(rd, rn, imm12, lsl12))
}

/// `subs wd, wn, wm`: sets the 32-bit flags.
pub fn subs_w(rd: Reg, rn: Reg, rm: Reg) -> Result<u32, EncError> {
    w(subs(rd, rn, rm, Shift::NONE))
}

/// `subs wd, wn, #imm12` (`lsl #12` when `lsl12`): sets the 32-bit flags.
pub fn subs_w_imm(rd: Reg, rn: Reg, imm12: u32, lsl12: bool) -> Result<u32, EncError> {
    w(subs_imm(rd, rn, imm12, lsl12))
}

/// `lsl wd, wn, #shift` (shift 0 to 31).
pub fn lsl_w_imm(rd: Reg, rn: Reg, shift: u32) -> Result<u32, EncError> {
    if shift > 31 {
        return Err(EncError::Range);
    }
    bitfield(0x5300_0000, rd, rn, (32 - shift) % 32, 31 - shift)
}

/// `lsr wd, wn, #shift` (shift 0 to 31).
pub fn lsr_w_imm(rd: Reg, rn: Reg, shift: u32) -> Result<u32, EncError> {
    if shift > 31 {
        return Err(EncError::Range);
    }
    bitfield(0x5300_0000, rd, rn, shift, 31)
}

/// `asr wd, wn, #shift` (shift 0 to 31).
pub fn asr_w_imm(rd: Reg, rn: Reg, shift: u32) -> Result<u32, EncError> {
    if shift > 31 {
        return Err(EncError::Range);
    }
    bitfield(0x1300_0000, rd, rn, shift, 31)
}

/// `lsr wd, wn, wm` (LSRV): the count is the low 5 bits of wm.
pub fn lsrv_w(rd: Reg, rn: Reg, rm: Reg) -> Result<u32, EncError> {
    Ok(0x1ac0_2400 | zr(rm)? << 16 | zr(rn)? << 5 | zr(rd)?)
}

/// `add rd, rn, wm, uxtw #shift` (shift 0 to 4): the low half of rm, zero-extended and shifted.
/// rd and rn may be [`SP`].
pub fn add_uxtw(rd: Reg, rn: Reg, rm: Reg, shift: u32) -> Result<u32, EncError> {
    if shift > 4 {
        return Err(EncError::Range);
    }
    Ok(0x8b20_4000 | zr(rm)? << 16 | shift << 10 | sp(rn)? << 5 | sp(rd)?)
}

/// `cbz wt, <distance>`: the reach of [`cbz`] ([`crate::Form::A64Branch19`]).
pub fn cbz_w(rt: Reg, distance: i64) -> Result<u32, EncError> {
    w(cbz(rt, distance))
}

/// `cbnz wt, <distance>`: the reach of [`cbnz`] ([`crate::Form::A64Branch19`]).
pub fn cbnz_w(rt: Reg, distance: i64) -> Result<u32, EncError> {
    w(cbnz(rt, distance))
}

/// `ldr rt, [rn, rm]`.
pub fn ldr_x(rt: Reg, rn: Reg, rm: Reg) -> Result<u32, EncError> {
    Ok(0xf860_6800 | zr(rm)? << 16 | sp(rn)? << 5 | zr(rt)?)
}

/// `str rt, [rn, rm]`.
pub fn str_x(rt: Reg, rn: Reg, rm: Reg) -> Result<u32, EncError> {
    Ok(0xf820_6800 | zr(rm)? << 16 | sp(rn)? << 5 | zr(rt)?)
}

// ---- the RegExp machine code (RX2) ----

/// A load or store of 1, 2 or 4 bytes with an unsigned offset, a multiple of `size`, up to
/// 4,095 times `size`.
fn ldst_small(op: u32, size: i64, rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    if offset % size != 0 {
        return Err(EncError::Alignment);
    }
    if !(0..=size * 0xfff).contains(&offset) {
        return Err(EncError::Range);
    }
    Ok(op | ((offset / size) as u32) << 10 | sp(rn)? << 5 | zr(rt)?)
}

/// `ldrh wt, [rn, #offset]`: 2 bytes, zero-extended (offset 0 to 8,190, a multiple of 2).
pub fn ldrh(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    ldst_small(0x7940_0000, 2, rt, rn, offset)
}

/// `ldr wt, [rn, #offset]`: 4 bytes, zero-extended (offset 0 to 16,380, a multiple of 4).
pub fn ldr_w(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    ldst_small(0xb940_0000, 4, rt, rn, offset)
}

/// `str wt, [rn, #offset]` (offset 0 to 16,380, a multiple of 4).
pub fn str_w(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    ldst_small(0xb900_0000, 4, rt, rn, offset)
}

/// `ldurb wt, [rn, #offset]`: 1 byte, zero-extended (offset -256 to 255).
pub fn ldurb(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    ldst_unscaled(0x3840_0000, rt, rn, offset)
}

/// `ldurh wt, [rn, #offset]`: 2 bytes, zero-extended (offset -256 to 255).
pub fn ldurh(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    ldst_unscaled(0x7840_0000, rt, rn, offset)
}

/// `ldur wt, [rn, #offset]`: 4 bytes, zero-extended (offset -256 to 255).
pub fn ldur_w(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    ldst_unscaled(0xb840_0000, rt, rn, offset)
}

/// `ldr wt, [rn, #offset]!`: rn moves by the offset, then 4 bytes, zero-extended (offset -256 to
/// 255; rt and rn are 2 registers).
pub fn ldr_w_pre(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    if rt == rn {
        return Err(EncError::Unpredictable);
    }
    ldst_unscaled(0xb840_0c00, rt, rn, offset)
}

/// `str wt, [rn], #offset`: 4 bytes, then rn moves by the offset (-256 to 255; rt and rn are 2
/// registers).
pub fn str_w_post(rt: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    if rt == rn {
        return Err(EncError::Unpredictable);
    }
    ldst_unscaled(0xb800_0400, rt, rn, offset)
}

/// `ldrb wt, [rn, rm]`: 1 byte, zero-extended.
pub fn ldrb_x(rt: Reg, rn: Reg, rm: Reg) -> Result<u32, EncError> {
    Ok(0x3860_6800 | zr(rm)? << 16 | sp(rn)? << 5 | zr(rt)?)
}

/// `ldrh wt, [rn, rm, lsl #1]`: 2 bytes, zero-extended.
pub fn ldrh_x(rt: Reg, rn: Reg, rm: Reg) -> Result<u32, EncError> {
    Ok(0x7860_7800 | zr(rm)? << 16 | sp(rn)? << 5 | zr(rt)?)
}

/// `ldr wt, [rn, rm]`: 4 bytes, zero-extended.
pub fn ldr_w_x(rt: Reg, rn: Reg, rm: Reg) -> Result<u32, EncError> {
    Ok(0xb860_6800 | zr(rm)? << 16 | sp(rn)? << 5 | zr(rt)?)
}

/// `mov wd, wm`: the upper half of rd gets 0.
pub fn mov_w(rd: Reg, rm: Reg) -> Result<u32, EncError> {
    w(orr(rd, XZR, rm, Shift::NONE))
}

/// `add wd, wn, wm`.
pub fn add_w(rd: Reg, rn: Reg, rm: Reg) -> Result<u32, EncError> {
    w(add(rd, rn, rm, Shift::NONE))
}

/// `sub wd, wn, wm`.
pub fn sub_w(rd: Reg, rn: Reg, rm: Reg) -> Result<u32, EncError> {
    w(sub(rd, rn, rm, Shift::NONE))
}

/// `add wd, wn, #imm12` (`lsl #12` when `lsl12`).
pub fn add_w_imm(rd: Reg, rn: Reg, imm12: u32, lsl12: bool) -> Result<u32, EncError> {
    w(add_imm(rd, rn, imm12, lsl12))
}

/// `sub wd, wn, #imm12` (`lsl #12` when `lsl12`).
pub fn sub_w_imm(rd: Reg, rn: Reg, imm12: u32, lsl12: bool) -> Result<u32, EncError> {
    w(sub_imm(rd, rn, imm12, lsl12))
}

/// `and wd, wn, wm`.
pub fn and_w(rd: Reg, rn: Reg, rm: Reg) -> Result<u32, EncError> {
    w(and(rd, rn, rm, Shift::NONE))
}

/// `tst wn, wm`.
pub fn tst_w(rn: Reg, rm: Reg) -> Result<u32, EncError> {
    w(tst(rn, rm, Shift::NONE))
}

/// Twice the word `imm`: the 64-bit value whose `N:immr:imms` are those of the 32-bit form (N is
/// 0, as the value repeats).
const fn twice(imm: u32) -> u64 {
    (imm as u64) << 32 | imm as u64
}

/// `and wd, wn, #imm` (a 32-bit logical immediate, else [`EncError::Range`]); rd may be [`SP`].
pub fn and_w_imm(rd: Reg, rn: Reg, imm: u32) -> Result<u32, EncError> {
    w(and_imm(rd, rn, twice(imm)))
}

/// `tst wn, #imm` (a 32-bit logical immediate, else [`EncError::Range`]).
pub fn tst_w_imm(rn: Reg, imm: u32) -> Result<u32, EncError> {
    w(tst_imm(rn, twice(imm)))
}

/// `ucvtf dd, wn`: the u32 in the low half of `xn` as a double.
pub fn ucvtf_dw(dd: FReg, rn: Reg) -> Result<u32, EncError> {
    Ok(0x1e63_0000 | zr(rn)? << 5 | dd.code())
}

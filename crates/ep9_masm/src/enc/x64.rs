//! The x86-64 encoder of the T1 subset: 64-bit integer forms, one [`Insn`] per function.
//!
//! Where `llvm-mc` has a shorter form of the same instruction, the encoder writes that form
//! (an imm8 for a small immediate, the `rax` short form of an ALU immediate, `d1` for a shift
//! by 1, no displacement for `[base]`), so each case equals its `llvm-mc` golden line
//! (`tests/golden/x64-enc.txt`, H38 R8). The forms with a relocation field have one fixed
//! form, with the field at the end of the instruction ([`Insn::field`]):
//!
//! | Function | Instruction | Field form |
//! |---|---|---|
//! | [`jmp_rel32`], [`jcc_rel32`], [`call_rel32`] | `e9`, `0f 8x`, `e8` with a rel32 | [`crate::Form::X64Rel32`] |
//! | [`load_disp32`] | `REX.W 8b /r`, mod = 10, a disp32 (the one load form the unit check decodes) | [`crate::Form::X64Disp32`] |
//! | [`lea_rip`] | `REX.W 8d /r`, mod = 00, rm = 101: `lea r, [rip + disp32]` (T1 form T) | [`crate::Form::X64Rel32`] |
//!
//! A rel32 is the distance from the end of the instruction, as [`crate::Form::X64Rel32`]
//! stores it; an emitter passes 0 for a field that a relocation writes, and emits the
//! instruction with [`crate::Assembler::x64`]. A call out through the isolate register is
//! `load_disp32(R11, Mem::new(R15, slot))`, then `call_r(R11)`: there is no `call [r15 +
//! disp32]` form, and no `movabs` (T1 code holds no absolute address, H38 R3).

/// A 64-bit general register, RAX to R15 (number 0 to 15).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Reg(u8);

impl Reg {
    /// The register of number n (0 = RAX, 15 = R15); `None` for n > 15.
    pub const fn new(n: u8) -> Option<Reg> {
        if n <= 15 { Some(Reg(n)) } else { None }
    }

    /// The register number, 0 to 15 (bit 3 goes into a REX bit).
    pub const fn code(self) -> u8 {
        self.0
    }

    const fn low(self) -> u8 {
        self.0 & 7
    }

    const fn high(self) -> u8 {
        self.0 >> 3
    }
}

macro_rules! regs {
    ($($name:ident = $n:literal,)+) => {
        $(
            #[doc = concat!("The register ", stringify!($name), " (number ", stringify!($n), ").")]
            pub const $name: Reg = Reg($n);
        )+
    };
}

regs! {
    RAX = 0, RCX = 1, RDX = 2, RBX = 3, RSP = 4, RBP = 5, RSI = 6, RDI = 7,
    R8 = 8, R9 = 9, R10 = 10, R11 = 11, R12 = 12, R13 = 13, R14 = 14, R15 = 15,
}

/// A condition of [`jcc_rel32`] (the `tttn` code of `0f 80+cc`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Cond {
    /// Overflow.
    O = 0,
    /// No overflow.
    No = 1,
    /// Unsigned below (carry).
    B = 2,
    /// Unsigned above or equal (no carry).
    Ae = 3,
    /// Equal (zero).
    E = 4,
    /// Not equal.
    Ne = 5,
    /// Unsigned below or equal.
    Be = 6,
    /// Unsigned above.
    A = 7,
    /// Sign.
    S = 8,
    /// No sign.
    Ns = 9,
    /// Parity.
    P = 10,
    /// No parity.
    Np = 11,
    /// Signed less.
    L = 12,
    /// Signed greater or equal.
    Ge = 13,
    /// Signed less or equal.
    Le = 14,
    /// Signed greater.
    G = 15,
}

/// A memory operand `[base + disp]` (no index register in the subset).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Mem {
    /// The base register.
    pub base: Reg,
    /// The displacement.
    pub disp: i32,
}

impl Mem {
    /// `[base + disp]`.
    pub const fn new(base: Reg, disp: i32) -> Mem {
        Mem { base, disp }
    }
}

/// One encoded instruction: 1 to 15 bytes, and the offset of its relocation field, if the
/// form has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Insn {
    bytes: [u8; 15],
    len: u8,
    field: Option<u8>,
}

impl Insn {
    /// The bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    /// The offset of the relocation field in the bytes (the rel32 of [`jmp_rel32`],
    /// [`jcc_rel32`] and [`call_rel32`], the disp32 of [`load_disp32`]); `None` for the
    /// other forms. The field is the last 4 bytes. It is the `field` argument of
    /// [`crate::Assembler::x64`].
    pub fn field(&self) -> Option<u32> {
        self.field.map(u32::from)
    }

    const fn empty() -> Insn {
        Insn {
            bytes: [0; 15],
            len: 0,
            field: None,
        }
    }

    fn push(mut self, b: u8) -> Insn {
        self.bytes[usize::from(self.len)] = b;
        self.len += 1;
        self
    }

    fn push32(mut self, v: u32) -> Insn {
        for b in v.to_le_bytes() {
            self = self.push(b);
        }
        self
    }

    /// The rel32 or disp32 field, at the current end.
    fn field32(mut self, v: i32) -> Insn {
        self.field = Some(self.len);
        self.push32(v as u32)
    }
}

/// Why a function gives no instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncError {
    /// A shift count above 63, or a rel32 distance out of the i32 range.
    Range,
}

/// A REX byte with W = 1: `reg` gives R, `base` gives B.
const fn rex_w(reg: u8, base: u8) -> u8 {
    0x48 | (reg >> 3) << 2 | (base >> 3)
}

/// ModRM with mod = 11.
const fn modrm_reg(reg: u8, rm: u8) -> u8 {
    0xc0 | (reg & 7) << 3 | (rm & 7)
}

/// `REX.W op ModRM(11, reg, rm)`.
fn rr(op: u8, rm: Reg, reg: Reg) -> Insn {
    Insn::empty()
        .push(rex_w(reg.0, rm.0))
        .push(op)
        .push(modrm_reg(reg.0, rm.0))
}

/// `REX.W op ModRM(mem)`: mod = 00 for `[base]` (not rbp or r13), mod = 01 for a disp8,
/// mod = 10 for a disp32; a SIB byte `24` for an rsp or r12 base. With `field`, mod = 10
/// always, and the disp32 is the relocation field.
fn rm(op: u8, reg: Reg, m: Mem, field: bool) -> Insn {
    let base = m.base.low();
    let md = if field {
        2
    } else if m.disp == 0 && base != 5 {
        0
    } else if i8::try_from(m.disp).is_ok() {
        1
    } else {
        2
    };
    let mut i = Insn::empty()
        .push(rex_w(reg.0, m.base.0))
        .push(op)
        .push(md << 6 | reg.low() << 3 | base);
    if base == 4 {
        i = i.push(0x24);
    }
    match md {
        0 => i,
        1 => i.push(m.disp as u8),
        _ if field => i.field32(m.disp),
        _ => i.push32(m.disp as u32),
    }
}

/// A one-byte opcode plus the low register bits, with REX.B (41) for r8-r15 and no REX.W.
fn op_plus_r(op: u8, r: Reg) -> Insn {
    let i = Insn::empty();
    let i = if r.high() == 1 { i.push(0x41) } else { i };
    i.push(op | r.low())
}

/// `push r`.
pub fn push(r: Reg) -> Insn {
    op_plus_r(0x50, r)
}

/// `pop r`.
pub fn pop(r: Reg) -> Insn {
    op_plus_r(0x58, r)
}

/// `mov dst, src` (`REX.W 89 /r`).
pub fn mov_rr(dst: Reg, src: Reg) -> Insn {
    rr(0x89, dst, src)
}

/// `mov dst, qword ptr [base + disp]` (`REX.W 8b /r`, the shortest displacement).
pub fn mov_load(dst: Reg, m: Mem) -> Insn {
    rm(0x8b, dst, m, false)
}

/// `mov qword ptr [base + disp], src` (`REX.W 89 /r`, the shortest displacement).
pub fn mov_store(m: Mem, src: Reg) -> Insn {
    rm(0x89, src, m, false)
}

/// `mov dst, qword ptr [base + disp32]` with mod = 10 always: the load form of a relocated
/// register-relative field ([`crate::Form::X64Disp32`]; [`Insn::field`] is the disp32).
pub fn load_disp32(dst: Reg, m: Mem) -> Insn {
    rm(0x8b, dst, m, true)
}

/// `lea dst, [base + disp]` (`REX.W 8d /r`, the shortest displacement).
pub fn lea(dst: Reg, m: Mem) -> Insn {
    rm(0x8d, dst, m, false)
}

/// `mov dst, imm` (`REX.W c7 /0 id`): imm is sign-extended to 64 bits.
pub fn mov_ri(dst: Reg, imm: i32) -> Insn {
    Insn::empty()
        .push(rex_w(0, dst.0))
        .push(0xc7)
        .push(modrm_reg(0, dst.0))
        .push32(imm as u32)
}

/// `mov dst32, imm` (`b8+r id`): imm is zero-extended to 64 bits.
pub fn mov_r32_imm(dst: Reg, imm: u32) -> Insn {
    op_plus_r(0xb8, dst).push32(imm)
}

/// `add dst, src` (`REX.W 01 /r`).
pub fn add(dst: Reg, src: Reg) -> Insn {
    rr(0x01, dst, src)
}

/// `sub dst, src` (`REX.W 29 /r`).
pub fn sub(dst: Reg, src: Reg) -> Insn {
    rr(0x29, dst, src)
}

/// `and dst, src` (`REX.W 21 /r`).
pub fn and(dst: Reg, src: Reg) -> Insn {
    rr(0x21, dst, src)
}

/// `or dst, src` (`REX.W 09 /r`).
pub fn or(dst: Reg, src: Reg) -> Insn {
    rr(0x09, dst, src)
}

/// `xor dst, src` (`REX.W 31 /r`).
pub fn xor(dst: Reg, src: Reg) -> Insn {
    rr(0x31, dst, src)
}

/// `cmp dst, src` (`REX.W 39 /r`): the flags of dst - src.
pub fn cmp(dst: Reg, src: Reg) -> Insn {
    rr(0x39, dst, src)
}

/// `test dst, src` (`REX.W 85 /r`): the flags of dst & src.
pub fn test(dst: Reg, src: Reg) -> Insn {
    rr(0x85, dst, src)
}

/// An ALU operation with an immediate (group 1, `/ext`): `83 /ext ib` when imm fits in an
/// i8; else the `rax` form `05 + 8 * ext` for rax, or `81 /ext id`.
fn alu_ri(ext: u8, dst: Reg, imm: i32) -> Insn {
    if let Ok(imm8) = i8::try_from(imm) {
        Insn::empty()
            .push(rex_w(0, dst.0))
            .push(0x83)
            .push(modrm_reg(ext, dst.0))
            .push(imm8 as u8)
    } else if dst == RAX {
        Insn::empty()
            .push(0x48)
            .push(0x05 | ext << 3)
            .push32(imm as u32)
    } else {
        Insn::empty()
            .push(rex_w(0, dst.0))
            .push(0x81)
            .push(modrm_reg(ext, dst.0))
            .push32(imm as u32)
    }
}

/// `add dst, imm` (imm8 if it fits, else imm32; sign-extended).
pub fn add_ri(dst: Reg, imm: i32) -> Insn {
    alu_ri(0, dst, imm)
}

/// `or dst, imm` (imm8 if it fits, else imm32; sign-extended).
pub fn or_ri(dst: Reg, imm: i32) -> Insn {
    alu_ri(1, dst, imm)
}

/// `and dst, imm` (imm8 if it fits, else imm32; sign-extended).
pub fn and_ri(dst: Reg, imm: i32) -> Insn {
    alu_ri(4, dst, imm)
}

/// `sub dst, imm` (imm8 if it fits, else imm32; sign-extended).
pub fn sub_ri(dst: Reg, imm: i32) -> Insn {
    alu_ri(5, dst, imm)
}

/// `xor dst, imm` (imm8 if it fits, else imm32; sign-extended).
pub fn xor_ri(dst: Reg, imm: i32) -> Insn {
    alu_ri(6, dst, imm)
}

/// `cmp dst, imm` (imm8 if it fits, else imm32; sign-extended).
pub fn cmp_ri(dst: Reg, imm: i32) -> Insn {
    alu_ri(7, dst, imm)
}

/// A shift by an immediate (group 2, `/ext`): `d1 /ext` for a count of 1, else
/// `c1 /ext ib`; the count is 0 to 63.
fn shift_ri(ext: u8, dst: Reg, count: u8) -> Result<Insn, EncError> {
    if count > 63 {
        return Err(EncError::Range);
    }
    let i = Insn::empty().push(rex_w(0, dst.0));
    Ok(if count == 1 {
        i.push(0xd1).push(modrm_reg(ext, dst.0))
    } else {
        i.push(0xc1).push(modrm_reg(ext, dst.0)).push(count)
    })
}

/// `shl dst, count` (count 0 to 63).
pub fn shl_ri(dst: Reg, count: u8) -> Result<Insn, EncError> {
    shift_ri(4, dst, count)
}

/// `shr dst, count` (count 0 to 63).
pub fn shr_ri(dst: Reg, count: u8) -> Result<Insn, EncError> {
    shift_ri(5, dst, count)
}

/// `sar dst, count` (count 0 to 63).
pub fn sar_ri(dst: Reg, count: u8) -> Result<Insn, EncError> {
    shift_ri(7, dst, count)
}

fn rel32(i: Insn, distance: i64) -> Result<Insn, EncError> {
    let d = i32::try_from(distance).map_err(|_| EncError::Range)?;
    Ok(i.field32(d))
}

/// `jmp rel32` (`e9`): `distance` from the end of the instruction
/// ([`crate::Form::X64Rel32`]).
pub fn jmp_rel32(distance: i64) -> Result<Insn, EncError> {
    rel32(Insn::empty().push(0xe9), distance)
}

/// `j<cond> rel32` (`0f 80+cc`): `distance` from the end of the instruction
/// ([`crate::Form::X64Rel32`]).
pub fn jcc_rel32(cond: Cond, distance: i64) -> Result<Insn, EncError> {
    rel32(Insn::empty().push(0x0f).push(0x80 | cond as u8), distance)
}

/// `call rel32` (`e8`): `distance` from the end of the instruction
/// ([`crate::Form::X64Rel32`]).
pub fn call_rel32(distance: i64) -> Result<Insn, EncError> {
    rel32(Insn::empty().push(0xe8), distance)
}

/// `ff /ext` with a register operand, REX.B (41) for r8-r15.
fn ff_r(ext: u8, r: Reg) -> Insn {
    let i = Insn::empty();
    let i = if r.high() == 1 { i.push(0x41) } else { i };
    i.push(0xff).push(modrm_reg(ext, r.0))
}

/// `call r` (`ff /2`).
pub fn call_r(r: Reg) -> Insn {
    ff_r(2, r)
}

/// `jmp r` (`ff /4`).
pub fn jmp_r(r: Reg) -> Insn {
    ff_r(4, r)
}

/// `rex.w jmp r` (`REX.W ff /4`): the jump of [`jmp_r`], in the form that the Win64 unwinder takes
/// as the end of an epilogue. It takes a register jump with no REX.W as code of the body.
pub fn jmp_r_w(r: Reg) -> Insn {
    let i = Insn::empty().push(rex_w(0, r.0));
    i.push(0xff).push(modrm_reg(4, r.0))
}

/// `ret` (`c3`).
pub fn ret() -> Insn {
    Insn::empty().push(0xc3)
}

/// `nop` (`90`).
pub fn nop() -> Insn {
    Insn::empty().push(0x90)
}

/// `int3` (`cc`).
pub fn int3() -> Insn {
    Insn::empty().push(0xcc)
}

/// `ud2` (`0f 0b`).
pub fn ud2() -> Insn {
    Insn::empty().push(0x0f).push(0x0b)
}

// ---- T1 form T (the CALL car) ----

/// `lea dst, [rip + disp32]` (`REX.W 8d /r`, mod = 00, rm = 101): `disp32` from the end of the
/// instruction ([`crate::Form::X64Rel32`]; [`Insn::field`] is the disp32).
pub fn lea_rip(dst: Reg, disp: i32) -> Insn {
    Insn::empty()
        .push(rex_w(dst.0, 0))
        .push(0x8d)
        .push(dst.low() << 3 | 0b101)
        .field32(disp)
}

/// `movzx dst, byte ptr [base + disp]` (`REX.W 0f b6 /r`, the shortest displacement): the byte,
/// zero-extended into the 64-bit register.
pub fn movzx_load8(dst: Reg, m: Mem) -> Insn {
    let base = m.base.low();
    let md = if m.disp == 0 && base != 5 {
        0
    } else if i8::try_from(m.disp).is_ok() {
        1
    } else {
        2
    };
    let mut i = Insn::empty()
        .push(rex_w(dst.0, m.base.0))
        .push(0x0f)
        .push(0xb6)
        .push(md << 6 | dst.low() << 3 | base);
    if base == 4 {
        i = i.push(0x24);
    }
    match md {
        0 => i,
        1 => i.push(m.disp as u8),
        _ => i.push32(m.disp as u32),
    }
}

/// `sti` (`fb`): one byte. T1 form T writes it as the resume marker, which never runs: the
/// return pc of a call is its address, and the T0 handler of byte 0xFB jumps past it.
pub fn sti() -> Insn {
    Insn::empty().push(0xfb)
}

/// `endbr64` (`f3 0f 1e fa`): the CET landing pad of an indirect branch (a `nop` where CET IBT
/// is off). T1 form T puts it at its entry and at each resume point.
pub fn endbr64() -> Insn {
    Insn::empty().push(0xf3).push(0x0f).push(0x1e).push(0xfa)
}

// ---- the number paths of T1 (S6 head 2) ----

/// An SSE2 register, used as a double (`xmm0` to `xmm15`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Xmm(u8);

impl Xmm {
    /// `xmm<n>`; `None` above 15.
    pub const fn new(n: u8) -> Option<Xmm> {
        if n < 16 { Some(Xmm(n)) } else { None }
    }
}

/// `xmm0`.
pub const XMM0: Xmm = Xmm(0);
/// `xmm1`.
pub const XMM1: Xmm = Xmm(1);
/// `xmm2`.
pub const XMM2: Xmm = Xmm(2);

/// `[prefix] [REX] 0f op ModRM(11, reg, rm)`: the REX byte only with W or a register above 7.
fn op_0f(prefix: Option<u8>, w: bool, op: u8, reg: u8, rm: u8) -> Insn {
    let mut i = Insn::empty();
    if let Some(p) = prefix {
        i = i.push(p);
    }
    let rex = 0x40 | u8::from(w) << 3 | (reg >> 3) << 2 | (rm >> 3);
    if rex != 0x40 {
        i = i.push(rex);
    }
    i.push(0x0f).push(op).push(modrm_reg(reg, rm))
}

/// `movq dst, src` (`66 REX.W 0f 6e /r`): the 64 bits of `src`.
pub fn movq_xr(dst: Xmm, src: Reg) -> Insn {
    op_0f(Some(0x66), true, 0x6e, dst.0, src.0)
}

/// `movq dst, src` (`66 REX.W 0f 7e /r`): the 64 bits of `src`.
pub fn movq_rx(dst: Reg, src: Xmm) -> Insn {
    op_0f(Some(0x66), true, 0x7e, src.0, dst.0)
}

/// `cvtsi2sd dst, src32` (`f2 0f 2a /r`): the int32 in the low half of `src`.
pub fn cvtsi2sd(dst: Xmm, src: Reg) -> Insn {
    op_0f(Some(0xf2), false, 0x2a, dst.0, src.0)
}

/// `cvttsd2si dst32, src` (`f2 0f 2c /r`): `src` rounded to zero as an int32, zero-extended;
/// `0x80000000` for a NaN and a value outside int32.
pub fn cvttsd2si(dst: Reg, src: Xmm) -> Insn {
    op_0f(Some(0xf2), false, 0x2c, dst.0, src.0)
}

/// `addsd dst, src` (`f2 0f 58 /r`).
pub fn addsd(dst: Xmm, src: Xmm) -> Insn {
    op_0f(Some(0xf2), false, 0x58, dst.0, src.0)
}

/// `mulsd dst, src` (`f2 0f 59 /r`).
pub fn mulsd(dst: Xmm, src: Xmm) -> Insn {
    op_0f(Some(0xf2), false, 0x59, dst.0, src.0)
}

/// `subsd dst, src` (`f2 0f 5c /r`).
pub fn subsd(dst: Xmm, src: Xmm) -> Insn {
    op_0f(Some(0xf2), false, 0x5c, dst.0, src.0)
}

/// `divsd dst, src` (`f2 0f 5e /r`).
pub fn divsd(dst: Xmm, src: Xmm) -> Insn {
    op_0f(Some(0xf2), false, 0x5e, dst.0, src.0)
}

/// `movapd dst, src` (`66 0f 28 /r`).
pub fn movapd(dst: Xmm, src: Xmm) -> Insn {
    op_0f(Some(0x66), false, 0x28, dst.0, src.0)
}

/// `ucomisd a, b` (`66 0f 2e /r`). Unordered (a NaN): ZF = PF = CF = 1.
pub fn ucomisd(a: Xmm, b: Xmm) -> Insn {
    op_0f(Some(0x66), false, 0x2e, a.0, b.0)
}

/// `imul dst32, src32` (`0f af /r`): the low 32 bits of the product, zero-extended; OF is set
/// when the int32 product does not fit.
pub fn imul_r32(dst: Reg, src: Reg) -> Insn {
    op_0f(None, false, 0xaf, dst.0, src.0)
}

// ---- the short forms of T1 (S6 head 3b) ----

/// A 32-bit register-to-register form `[REX] op /r`: the REX byte only for r8 to r15. The upper
/// half of a written register gets 0.
fn rr32(op: u8, rm: Reg, reg: Reg) -> Insn {
    rex32(reg.0, rm.0).push(op).push(modrm_reg(reg.0, rm.0))
}

/// A REX byte with W = 0, if `reg` or `rm` is above 7.
fn rex32(reg: u8, rm: u8) -> Insn {
    match 0x40 | (reg >> 3) << 2 | (rm >> 3) {
        0x40 => Insn::empty(),
        rex => Insn::empty().push(rex),
    }
}

/// `mov dst32, src32` (`89 /r`): zero-extends the low half of `src`.
pub fn mov_r32(dst: Reg, src: Reg) -> Insn {
    rr32(0x89, dst, src)
}

/// `add dst32, src32` (`01 /r`).
pub fn add_r32(dst: Reg, src: Reg) -> Insn {
    rr32(0x01, dst, src)
}

/// `sub dst32, src32` (`29 /r`).
pub fn sub_r32(dst: Reg, src: Reg) -> Insn {
    rr32(0x29, dst, src)
}

/// `cmp a32, b32` (`39 /r`): the flags of a - b.
pub fn cmp_r32(a: Reg, b: Reg) -> Insn {
    rr32(0x39, a, b)
}

/// `test a32, b32` (`85 /r`): the flags of a & b.
pub fn test_r32(a: Reg, b: Reg) -> Insn {
    rr32(0x85, a, b)
}

/// `bt bits32, n32` (`0f a3 /r`): CF = the bit of `bits` with the number in the low 5 bits of
/// `n`.
pub fn bt_r32(bits: Reg, n: Reg) -> Insn {
    op_0f(None, false, 0xa3, n.0, bits.0)
}

/// [`alu_ri`] without REX.W: the 32-bit operation.
fn alu_r32_ri(ext: u8, dst: Reg, imm: i32) -> Insn {
    if let Ok(imm8) = i8::try_from(imm) {
        rex32(0, dst.0)
            .push(0x83)
            .push(modrm_reg(ext, dst.0))
            .push(imm8 as u8)
    } else if dst == RAX {
        Insn::empty().push(0x05 | ext << 3).push32(imm as u32)
    } else {
        rex32(0, dst.0)
            .push(0x81)
            .push(modrm_reg(ext, dst.0))
            .push32(imm as u32)
    }
}

/// `add dst32, imm` (imm8 if it fits, else imm32).
pub fn add_r32_ri(dst: Reg, imm: i32) -> Insn {
    alu_r32_ri(0, dst, imm)
}

/// `and dst32, imm` (imm8 if it fits, else imm32).
pub fn and_r32_ri(dst: Reg, imm: i32) -> Insn {
    alu_r32_ri(4, dst, imm)
}

/// `cmp a32, imm` (imm8 if it fits, else imm32).
pub fn cmp_r32_ri(a: Reg, imm: i32) -> Insn {
    alu_r32_ri(7, a, imm)
}

/// `test a32, imm` (`f7 /0 id`, or `a9 id` for eax).
pub fn test_r32_ri(a: Reg, imm: i32) -> Insn {
    let i = if a == RAX {
        Insn::empty().push(0xa9)
    } else {
        rex32(0, a.0).push(0xf7).push(modrm_reg(0, a.0))
    };
    i.push32(imm as u32)
}

/// [`shift_ri`] without REX.W (count 0 to 31).
fn shift_r32_ri(ext: u8, dst: Reg, count: u8) -> Result<Insn, EncError> {
    if count > 31 {
        return Err(EncError::Range);
    }
    let i = rex32(0, dst.0);
    Ok(if count == 1 {
        i.push(0xd1).push(modrm_reg(ext, dst.0))
    } else {
        i.push(0xc1).push(modrm_reg(ext, dst.0)).push(count)
    })
}

/// `shl dst32, count` (count 0 to 31).
pub fn shl_r32_ri(dst: Reg, count: u8) -> Result<Insn, EncError> {
    shift_r32_ri(4, dst, count)
}

/// `shr dst32, count` (count 0 to 31).
pub fn shr_r32_ri(dst: Reg, count: u8) -> Result<Insn, EncError> {
    shift_r32_ri(5, dst, count)
}

/// `sar dst32, count` (count 0 to 31).
pub fn sar_r32_ri(dst: Reg, count: u8) -> Result<Insn, EncError> {
    shift_r32_ri(7, dst, count)
}

/// `rol dst, count` (count 0 to 63).
pub fn rol_ri(dst: Reg, count: u8) -> Result<Insn, EncError> {
    shift_ri(0, dst, count)
}

/// `btc dst, bit` (`REX.W 0f ba /7 ib`, bit 0 to 63): changes the bit.
pub fn btc_ri(dst: Reg, bit: u8) -> Result<Insn, EncError> {
    if bit > 63 {
        return Err(EncError::Range);
    }
    Ok(op_0f(None, true, 0xba, 7, dst.0).push(bit))
}

/// A memory operand `[base + index * 2^shift + disp]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MemX {
    /// The base register.
    pub base: Reg,
    /// The index register (not rsp).
    pub index: Reg,
    /// The scale as a shift, 0 to 3.
    pub shift: u8,
    /// The displacement.
    pub disp: i32,
}

/// `[REX] op ModRM(mem) SIB`: rm = 100, the displacement rule of [`rm`]. [`EncError::Range`] for
/// an rsp index or a shift above 3.
fn rm_x(w: bool, op: u8, reg: Reg, m: MemX) -> Result<Insn, EncError> {
    if m.index == RSP || m.shift > 3 {
        return Err(EncError::Range);
    }
    let md = if m.disp == 0 && m.base.low() != 5 {
        0
    } else if i8::try_from(m.disp).is_ok() {
        1
    } else {
        2
    };
    let rex = 0x40 | u8::from(w) << 3 | reg.high() << 2 | m.index.high() << 1 | m.base.high();
    let i = if rex == 0x40 {
        Insn::empty()
    } else {
        Insn::empty().push(rex)
    };
    let i = i
        .push(op)
        .push(md << 6 | reg.low() << 3 | 4)
        .push(m.shift << 6 | m.index.low() << 3 | m.base.low());
    Ok(match md {
        0 => i,
        1 => i.push(m.disp as u8),
        _ => i.push32(m.disp as u32),
    })
}

/// `mov dst, qword ptr [base + index * scale + disp]`.
pub fn mov_load_x(dst: Reg, m: MemX) -> Result<Insn, EncError> {
    rm_x(true, 0x8b, dst, m)
}

/// `mov qword ptr [base + index * scale + disp], src`.
pub fn mov_store_x(m: MemX, src: Reg) -> Result<Insn, EncError> {
    rm_x(true, 0x89, src, m)
}

/// `lea dst, [base + index * scale + disp]`.
pub fn lea_x(dst: Reg, m: MemX) -> Result<Insn, EncError> {
    rm_x(true, 0x8d, dst, m)
}

/// `mov dst32, dword ptr [base + disp]` (`8b /r`): zero-extended.
pub fn mov_load32(dst: Reg, m: Mem) -> Insn {
    let long = rm(0x8b, dst, m, false);
    // The 64-bit form with REX.W clear, and no REX byte if no other bit is in it.
    let rex = long.bytes[0] & !8;
    let i = if rex == 0x40 {
        Insn::empty()
    } else {
        Insn::empty().push(rex)
    };
    long.as_bytes()[1..].iter().fold(i, |i, &b| i.push(b))
}

// ---- the RegExp machine code (RX2) ----

/// `[REX] op.. ModRM(mem) [SIB] [disp]` with no index: the REX byte only with W or a register
/// above 7, the displacement rule of [`rm`]. `reg` is a register or an opcode extension.
fn op_mem(w: bool, op: &[u8], reg: u8, m: Mem) -> Insn {
    let base = m.base.low();
    let md = if m.disp == 0 && base != 5 {
        0
    } else if i8::try_from(m.disp).is_ok() {
        1
    } else {
        2
    };
    let rex = 0x40 | u8::from(w) << 3 | (reg >> 3) << 2 | m.base.high();
    let mut i = Insn::empty();
    if rex != 0x40 {
        i = i.push(rex);
    }
    for &b in op {
        i = i.push(b);
    }
    i = i.push(md << 6 | (reg & 7) << 3 | base);
    if base == 4 {
        i = i.push(0x24);
    }
    match md {
        0 => i,
        1 => i.push(m.disp as u8),
        _ => i.push32(m.disp as u32),
    }
}

/// [`rm_x`] of a 32-bit operation with an opcode of one or more bytes.
fn op_mem_x(op: &[u8], reg: u8, m: MemX) -> Result<Insn, EncError> {
    if m.index == RSP || m.shift > 3 {
        return Err(EncError::Range);
    }
    let md = if m.disp == 0 && m.base.low() != 5 {
        0
    } else if i8::try_from(m.disp).is_ok() {
        1
    } else {
        2
    };
    let rex = 0x40 | (reg >> 3) << 2 | m.index.high() << 1 | m.base.high();
    let mut i = Insn::empty();
    if rex != 0x40 {
        i = i.push(rex);
    }
    for &b in op {
        i = i.push(b);
    }
    i = i
        .push(md << 6 | (reg & 7) << 3 | 4)
        .push(m.shift << 6 | m.index.low() << 3 | m.base.low());
    Ok(match md {
        0 => i,
        1 => i.push(m.disp as u8),
        _ => i.push32(m.disp as u32),
    })
}

/// An ALU operation of group 1 (`/ext`) on 32 bits of memory: `83 /ext ib` when imm fits in an
/// i8, else `81 /ext id`.
fn alu_m32_ri(ext: u8, m: Mem, imm: i32) -> Insn {
    match i8::try_from(imm) {
        Ok(imm8) => op_mem(false, &[0x83], ext, m).push(imm8 as u8),
        Err(_) => op_mem(false, &[0x81], ext, m).push32(imm as u32),
    }
}

/// `movzx dst32, byte ptr [base + index * scale + disp]`: zero-extended.
pub fn movzx_load8_x(dst: Reg, m: MemX) -> Result<Insn, EncError> {
    op_mem_x(&[0x0f, 0xb6], dst.0, m)
}

/// `movzx dst32, word ptr [base + index * scale + disp]`: zero-extended.
pub fn movzx_load16_x(dst: Reg, m: MemX) -> Result<Insn, EncError> {
    op_mem_x(&[0x0f, 0xb7], dst.0, m)
}

/// `mov dst32, dword ptr [base + index * scale + disp]`: zero-extended.
pub fn mov_load32_x(dst: Reg, m: MemX) -> Result<Insn, EncError> {
    op_mem_x(&[0x8b], dst.0, m)
}

/// `cmp byte ptr [base + index * scale + disp], imm`.
pub fn cmp_m8_ri_x(m: MemX, imm: i8) -> Result<Insn, EncError> {
    Ok(op_mem_x(&[0x80], 7, m)?.push(imm as u8))
}

/// `mov dword ptr [base + disp], src32`.
pub fn mov_store32(m: Mem, src: Reg) -> Insn {
    op_mem(false, &[0x89], src.0, m)
}

/// `mov dword ptr [base + disp], imm` (`c7 /0 id`).
pub fn mov_store32_ri(m: Mem, imm: i32) -> Insn {
    op_mem(false, &[0xc7], 0, m).push32(imm as u32)
}

/// `mov qword ptr [base + disp], imm` (`REX.W c7 /0 id`): imm is sign-extended to 64 bits.
pub fn mov_store_ri(m: Mem, imm: i32) -> Insn {
    op_mem(true, &[0xc7], 0, m).push32(imm as u32)
}

/// `cmp a, qword ptr [base + disp]` (`REX.W 3b /r`): the flags of a - memory.
pub fn cmp_load(a: Reg, m: Mem) -> Insn {
    op_mem(true, &[0x3b], a.0, m)
}

/// `cmp a32, dword ptr [base + disp]` (`3b /r`): the flags of a - memory.
pub fn cmp_r32_load(a: Reg, m: Mem) -> Insn {
    op_mem(false, &[0x3b], a.0, m)
}

/// `cmp dword ptr [base + disp], imm` (imm8 if it fits, else imm32).
pub fn cmp_m32_ri(m: Mem, imm: i32) -> Insn {
    alu_m32_ri(7, m, imm)
}

/// `add dword ptr [base + disp], imm` (imm8 if it fits, else imm32).
pub fn add_m32_ri(m: Mem, imm: i32) -> Insn {
    alu_m32_ri(0, m, imm)
}

/// `cvtsi2sd dst, src64` (`f2 REX.W 0f 2a /r`): the i64 in `src`.
pub fn cvtsi2sd64(dst: Xmm, src: Reg) -> Insn {
    op_0f(Some(0xf2), true, 0x2a, dst.0, src.0)
}

/// `sub qword ptr [base + disp], imm8` (`REX.W 83 /5 ib`): imm is sign-extended.
pub fn sub_m_ri8(m: Mem, imm: i8) -> Insn {
    op_mem(true, &[0x83], 5, m).push(imm as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = include_str!("../../tests/golden/x64-enc.s");
    const TXT: &str = include_str!("../../tests/golden/x64-enc.txt");

    /// One case per instruction line of `tests/golden/x64-enc.s`, in its order.
    fn cases() -> Vec<(&'static str, Insn)> {
        use Cond::*;
        let m = Mem::new;
        let mx = |base, index, shift, disp| MemX {
            base,
            index,
            shift,
            disp,
        };
        let ok = |r: Result<Insn, EncError>| r.expect("encodes");
        vec![
            ("push rbp", push(RBP)),
            ("push rax", push(RAX)),
            ("push r12", push(R12)),
            ("push r15", push(R15)),
            ("pop rbp", pop(RBP)),
            ("pop rdi", pop(RDI)),
            ("pop r13", pop(R13)),
            ("pop r15", pop(R15)),
            ("mov rbp, rsp", mov_rr(RBP, RSP)),
            ("mov rsp, rbp", mov_rr(RSP, RBP)),
            ("mov r13, rdi", mov_rr(R13, RDI)),
            ("mov rax, r8", mov_rr(RAX, R8)),
            ("mov r15, r14", mov_rr(R15, R14)),
            ("mov rax, qword ptr [rbp - 8]", mov_load(RAX, m(RBP, -8))),
            ("mov rax, qword ptr [rbp]", mov_load(RAX, m(RBP, 0))),
            ("mov rax, qword ptr [r13]", mov_load(RAX, m(R13, 0))),
            (
                "mov rax, qword ptr [r13 + 0x7f]",
                mov_load(RAX, m(R13, 0x7f)),
            ),
            ("mov rax, qword ptr [rsp]", mov_load(RAX, m(RSP, 0))),
            ("mov rcx, qword ptr [rsp + 8]", mov_load(RCX, m(RSP, 8))),
            ("mov rax, qword ptr [r12 + 16]", mov_load(RAX, m(R12, 16))),
            (
                "mov r11, qword ptr [rcx + 0x1000]",
                mov_load(R11, m(RCX, 0x1000)),
            ),
            (
                "mov r9, qword ptr [rax - 0x80]",
                mov_load(R9, m(RAX, -0x80)),
            ),
            ("mov r9, qword ptr [rax + 0x80]", mov_load(R9, m(RAX, 0x80))),
            (
                "mov r8, qword ptr [r15 - 0x81]",
                mov_load(R8, m(R15, -0x81)),
            ),
            ("mov rdx, qword ptr [rbx]", mov_load(RDX, m(RBX, 0))),
            ("mov qword ptr [r13 - 8], rax", mov_store(m(R13, -8), RAX)),
            ("mov qword ptr [rsp + 8], r10", mov_store(m(RSP, 8), R10)),
            ("mov qword ptr [rbx], rcx", mov_store(m(RBX, 0), RCX)),
            ("mov qword ptr [r12], r12", mov_store(m(R12, 0), R12)),
            (
                "mov qword ptr [rbp + 0x12345678], rsi",
                mov_store(m(RBP, 0x1234_5678), RSI),
            ),
            (
                "{disp32} mov r11, qword ptr [r15 + 8]",
                load_disp32(R11, m(R15, 8)),
            ),
            (
                "{disp32} mov r11, qword ptr [r15]",
                load_disp32(R11, m(R15, 0)),
            ),
            (
                "{disp32} mov rax, qword ptr [r12]",
                load_disp32(RAX, m(R12, 0)),
            ),
            (
                "{disp32} mov rcx, qword ptr [rsp + 0x7fffffff]",
                load_disp32(RCX, m(RSP, i32::MAX)),
            ),
            (
                "{disp32} mov r10, qword ptr [rbp - 0x100]",
                load_disp32(R10, m(RBP, -0x100)),
            ),
            (
                "{disp32} mov rdi, qword ptr [r13 - 0x80000000]",
                load_disp32(RDI, m(R13, i32::MIN)),
            ),
            ("mov rax, 5", mov_ri(RAX, 5)),
            ("mov r10, -1", mov_ri(R10, -1)),
            ("mov rcx, 0x7fffffff", mov_ri(RCX, i32::MAX)),
            ("mov r15, -0x80000000", mov_ri(R15, i32::MIN)),
            ("mov eax, 5", mov_r32_imm(RAX, 5)),
            ("mov edi, 0", mov_r32_imm(RDI, 0)),
            ("mov r8d, 0xffffffff", mov_r32_imm(R8, u32::MAX)),
            ("mov r15d, 0x12345678", mov_r32_imm(R15, 0x1234_5678)),
            ("lea rsp, [rbp - 8]", lea(RSP, m(RBP, -8))),
            ("lea rax, [r12 + 0x100]", lea(RAX, m(R12, 0x100))),
            ("lea r11, [rsp]", lea(R11, m(RSP, 0))),
            ("lea rdi, [r13]", lea(RDI, m(R13, 0))),
            ("add rax, rcx", add(RAX, RCX)),
            ("add r8, r9", add(R8, R9)),
            ("sub r8, r9", sub(R8, R9)),
            ("sub rsp, rax", sub(RSP, RAX)),
            ("and rdx, r15", and(RDX, R15)),
            ("or rax, rax", or(RAX, RAX)),
            ("xor r12, rbx", xor(R12, RBX)),
            ("cmp rsi, rdi", cmp(RSI, RDI)),
            ("cmp r13, r14", cmp(R13, R14)),
            ("test rax, rcx", test(RAX, RCX)),
            ("test r9, rcx", test(R9, RCX)),
            ("add rax, 5", add_ri(RAX, 5)),
            ("add rax, 0x12345", add_ri(RAX, 0x12345)),
            ("add rcx, 0x12345", add_ri(RCX, 0x12345)),
            ("add r15, -0x80", add_ri(R15, -0x80)),
            ("add rax, -0x81", add_ri(RAX, -0x81)),
            ("sub rsp, 8", sub_ri(RSP, 8)),
            ("sub rax, 0x1000", sub_ri(RAX, 0x1000)),
            ("sub r12, 0x80", sub_ri(R12, 0x80)),
            ("and rcx, -1", and_ri(RCX, -1)),
            ("and rax, 0x12345", and_ri(RAX, 0x12345)),
            ("and r9, 0x7fffffff", and_ri(R9, i32::MAX)),
            ("or r8, 1", or_ri(R8, 1)),
            ("or rax, 0x100", or_ri(RAX, 0x100)),
            ("xor rax, -0x80", xor_ri(RAX, -0x80)),
            ("xor r10, 0x1000", xor_ri(R10, 0x1000)),
            ("cmp rax, 0x7fffffff", cmp_ri(RAX, i32::MAX)),
            ("cmp r15, -0x81", cmp_ri(R15, -0x81)),
            ("cmp rbx, 0", cmp_ri(RBX, 0)),
            ("cmp rax, 1", cmp_ri(RAX, 1)),
            ("shl rax, 1", ok(shl_ri(RAX, 1))),
            ("shl r11, 3", ok(shl_ri(R11, 3))),
            ("shl rcx, 0", ok(shl_ri(RCX, 0))),
            ("shl rdx, 63", ok(shl_ri(RDX, 63))),
            ("shr rax, 63", ok(shr_ri(RAX, 63))),
            ("shr r9, 1", ok(shr_ri(R9, 1))),
            ("sar r11, 63", ok(sar_ri(R11, 63))),
            ("sar rcx, 1", ok(sar_ri(RCX, 1))),
            ("sar rax, 32", ok(sar_ri(RAX, 32))),
            ("j0: {disp32} jmp j0 + 0x100", ok(jmp_rel32(0x100 - 5))),
            ("j1: {disp32} jmp j1 - 0x1000", ok(jmp_rel32(-0x1000 - 5))),
            ("j2: {disp32} jmp j2 + 5", ok(jmp_rel32(0))),
            (
                "j3: {disp32} jmp j3 + 0x80000004",
                ok(jmp_rel32(i64::from(i32::MAX))),
            ),
            (
                "j4: {disp32} jmp j4 - 0x7ffffffb",
                ok(jmp_rel32(i64::from(i32::MIN))),
            ),
            ("jmp ext", ok(jmp_rel32(0))),
            ("jo ext", ok(jcc_rel32(O, 0))),
            ("jno ext", ok(jcc_rel32(No, 0))),
            ("jb ext", ok(jcc_rel32(B, 0))),
            ("jae ext", ok(jcc_rel32(Ae, 0))),
            ("je ext", ok(jcc_rel32(E, 0))),
            ("jne ext", ok(jcc_rel32(Ne, 0))),
            ("jbe ext", ok(jcc_rel32(Be, 0))),
            ("ja ext", ok(jcc_rel32(A, 0))),
            ("js ext", ok(jcc_rel32(S, 0))),
            ("jns ext", ok(jcc_rel32(Ns, 0))),
            ("jp ext", ok(jcc_rel32(P, 0))),
            ("jnp ext", ok(jcc_rel32(Np, 0))),
            ("jl ext", ok(jcc_rel32(L, 0))),
            ("jge ext", ok(jcc_rel32(Ge, 0))),
            ("jle ext", ok(jcc_rel32(Le, 0))),
            ("jg ext", ok(jcc_rel32(G, 0))),
            ("cc0: {disp32} je cc0 - 0x80", ok(jcc_rel32(E, -0x80 - 6))),
            ("cc1: {disp32} jne cc1 + 0x1006", ok(jcc_rel32(Ne, 0x1000))),
            ("cc2: {disp32} jl cc2 + 6", ok(jcc_rel32(L, 0))),
            ("c0: call c0 + 0x12345", ok(call_rel32(0x12345 - 5))),
            ("c1: call c1 - 0x10", ok(call_rel32(-0x10 - 5))),
            ("call ext", ok(call_rel32(0))),
            ("call r11", call_r(R11)),
            ("call rax", call_r(RAX)),
            ("call r8", call_r(R8)),
            ("jmp rax", jmp_r(RAX)),
            ("jmp r10", jmp_r(R10)),
            ("jmp r15", jmp_r(R15)),
            ("ret", ret()),
            ("nop", nop()),
            ("int3", int3()),
            ("ud2", ud2()),
            // T1 form T (the CALL car).
            ("lea rcx, [rip + 0x10]", lea_rip(RCX, 0x10)),
            ("lea rax, [rip - 0x80]", lea_rip(RAX, -0x80)),
            ("lea r11, [rip + 0x7fffffff]", lea_rip(R11, i32::MAX)),
            ("lea r9, [rip]", lea_rip(R9, 0)),
            ("movzx r11, byte ptr [rsi]", movzx_load8(R11, m(RSI, 0))),
            ("movzx rax, byte ptr [r13 + 8]", movzx_load8(RAX, m(R13, 8))),
            (
                "movzx rcx, byte ptr [rsp + 0x100]",
                movzx_load8(RCX, m(RSP, 0x100)),
            ),
            (
                "movzx r12, byte ptr [r12 - 1]",
                movzx_load8(R12, m(R12, -1)),
            ),
            ("sti", sti()),
            ("endbr64", endbr64()),
            // The number paths of T1 (S6 head 2).
            ("movq xmm0, r11", movq_xr(XMM0, R11)),
            ("movq xmm2, rax", movq_xr(XMM2, RAX)),
            ("movq rcx, xmm0", movq_rx(RCX, XMM0)),
            ("movq r11, xmm1", movq_rx(R11, XMM1)),
            ("movq r8, xmm9", movq_rx(R8, Xmm::new(9).expect("xmm9"))),
            ("cvtsi2sd xmm0, r10d", cvtsi2sd(XMM0, R10)),
            ("cvtsi2sd xmm1, eax", cvtsi2sd(XMM1, RAX)),
            ("cvttsd2si r11d, xmm0", cvttsd2si(R11, XMM0)),
            ("cvttsd2si ecx, xmm2", cvttsd2si(RCX, XMM2)),
            ("addsd xmm0, xmm1", addsd(XMM0, XMM1)),
            ("mulsd xmm1, xmm0", mulsd(XMM1, XMM0)),
            ("subsd xmm0, xmm1", subsd(XMM0, XMM1)),
            ("divsd xmm2, xmm1", divsd(XMM2, XMM1)),
            ("addsd xmm8, xmm1", addsd(Xmm::new(8).expect("xmm8"), XMM1)),
            ("movapd xmm2, xmm0", movapd(XMM2, XMM0)),
            ("ucomisd xmm0, xmm1", ucomisd(XMM0, XMM1)),
            ("ucomisd xmm0, xmm0", ucomisd(XMM0, XMM0)),
            ("imul r11d, eax", imul_r32(R11, RAX)),
            ("imul eax, ecx", imul_r32(RAX, RCX)),
            ("imul ecx, r10d", imul_r32(RCX, R10)),
            // The short forms of T1 (S6 head 3b).
            ("mov eax, r9d", mov_r32(RAX, R9)),
            ("mov ecx, edx", mov_r32(RCX, RDX)),
            ("add r11d, eax", add_r32(R11, RAX)),
            ("add ecx, edx", add_r32(RCX, RDX)),
            ("sub eax, r8d", sub_r32(RAX, R8)),
            ("cmp eax, ecx", cmp_r32(RAX, RCX)),
            ("cmp r9d, r10d", cmp_r32(R9, R10)),
            ("test eax, eax", test_r32(RAX, RAX)),
            ("test r8d, ecx", test_r32(R8, RCX)),
            ("bt eax, ecx", bt_r32(RAX, RCX)),
            ("bt r11d, r9d", bt_r32(R11, R9)),
            ("add eax, 0x12345", add_r32_ri(RAX, 0x12345)),
            ("add r9d, -1", add_r32_ri(R9, -1)),
            ("add ecx, -0x80000000", add_r32_ri(RCX, i32::MIN)),
            ("and ecx, 15", and_r32_ri(RCX, 15)),
            ("and r10d, 0x1000", and_r32_ri(R10, 0x1000)),
            ("cmp eax, 7", cmp_r32_ri(RAX, 7)),
            ("cmp eax, 0x100", cmp_r32_ri(RAX, 0x100)),
            ("cmp r11d, 0x7fffffff", cmp_r32_ri(R11, i32::MAX)),
            ("test eax, 2", test_r32_ri(RAX, 2)),
            ("test r9d, 0x10000", test_r32_ri(R9, 0x10000)),
            ("test edx, 1", test_r32_ri(RDX, 1)),
            ("shl eax, 1", ok(shl_r32_ri(RAX, 1))),
            ("shl r11d, 31", ok(shl_r32_ri(R11, 31))),
            ("shr ecx, 4", ok(shr_r32_ri(RCX, 4))),
            ("shr r9d, 1", ok(shr_r32_ri(R9, 1))),
            ("sar eax, 0", ok(sar_r32_ri(RAX, 0))),
            ("sar r10d, 12", ok(sar_r32_ri(R10, 12))),
            (
                "mov rax, qword ptr [rcx + rdx]",
                ok(mov_load_x(RAX, mx(RCX, RDX, 0, 0))),
            ),
            (
                "mov r11, qword ptr [r13 + r9*8]",
                ok(mov_load_x(R11, mx(R13, R9, 3, 0))),
            ),
            (
                "mov rax, qword ptr [rbp + rax*4 - 8]",
                ok(mov_load_x(RAX, mx(RBP, RAX, 2, -8))),
            ),
            (
                "mov rcx, qword ptr [rsp + r12*2 + 0x100]",
                ok(mov_load_x(RCX, mx(RSP, R12, 1, 0x100))),
            ),
            (
                "mov qword ptr [r10 + r11], rax",
                ok(mov_store_x(mx(R10, R11, 0, 0), RAX)),
            ),
            (
                "mov qword ptr [rax + rcx*8 + 16], r8",
                ok(mov_store_x(mx(RAX, RCX, 3, 16), R8)),
            ),
            (
                "lea rax, [rcx + r9*8 + 24]",
                ok(lea_x(RAX, mx(RCX, R9, 3, 24))),
            ),
            ("mov eax, dword ptr [rcx + 4]", mov_load32(RAX, m(RCX, 4))),
            ("mov r11d, dword ptr [r12]", mov_load32(R11, m(R12, 0))),
            (
                "mov ecx, dword ptr [r13 + 0x100]",
                mov_load32(RCX, m(R13, 0x100)),
            ),
            ("rol rcx, 15", ok(rol_ri(RCX, 15))),
            ("rol r9, 1", ok(rol_ri(R9, 1))),
            ("btc r10, 49", ok(btc_ri(R10, 49))),
            ("btc rax, 63", ok(btc_ri(RAX, 63))),
            // The RegExp machine code (RX2).
            (
                "movzx edx, byte ptr [r8 + r9]",
                ok(movzx_load8_x(RDX, mx(R8, R9, 0, 0))),
            ),
            (
                "movzx edx, byte ptr [r8 + r9 - 1]",
                ok(movzx_load8_x(RDX, mx(R8, R9, 0, -1))),
            ),
            (
                "movzx r12d, byte ptr [rcx + rdx]",
                ok(movzx_load8_x(R12, mx(RCX, RDX, 0, 0))),
            ),
            (
                "movzx eax, byte ptr [r13 + rax + 0x100]",
                ok(movzx_load8_x(RAX, mx(R13, RAX, 0, 0x100))),
            ),
            (
                "movzx edx, word ptr [r8 + r9*2 + 6]",
                ok(movzx_load16_x(RDX, mx(R8, R9, 1, 6))),
            ),
            (
                "movzx ecx, word ptr [rbp + rcx*2]",
                ok(movzx_load16_x(RCX, mx(RBP, RCX, 1, 0))),
            ),
            (
                "mov edx, dword ptr [r8 + r9 + 4]",
                ok(mov_load32_x(RDX, mx(R8, R9, 0, 4))),
            ),
            (
                "mov eax, dword ptr [rcx + rdx*2]",
                ok(mov_load32_x(RAX, mx(RCX, RDX, 1, 0))),
            ),
            (
                "mov r15d, dword ptr [rsp + r12*4 - 0x81]",
                ok(mov_load32_x(R15, mx(RSP, R12, 2, -0x81))),
            ),
            (
                "cmp byte ptr [rax + rcx], 0",
                ok(cmp_m8_ri_x(mx(RAX, RCX, 0, 0), 0)),
            ),
            (
                "cmp byte ptr [r13 + r9 + 8], -1",
                ok(cmp_m8_ri_x(mx(R13, R9, 0, 8), -1)),
            ),
            ("mov dword ptr [r10], eax", mov_store32(m(R10, 0), RAX)),
            (
                "mov dword ptr [r11 + 0x100], r9d",
                mov_store32(m(R11, 0x100), R9),
            ),
            ("mov dword ptr [rsp + 4], ecx", mov_store32(m(RSP, 4), RCX)),
            ("mov dword ptr [rbp], ecx", mov_store32(m(RBP, 0), RCX)),
            ("mov dword ptr [r11 + 8], -1", mov_store32_ri(m(R11, 8), -1)),
            (
                "mov dword ptr [rcx], 0x12345678",
                mov_store32_ri(m(RCX, 0), 0x1234_5678),
            ),
            ("mov qword ptr [r11 + 8], -1", mov_store_ri(m(R11, 8), -1)),
            (
                "mov qword ptr [rax], 0x7fffffff",
                mov_store_ri(m(RAX, 0), i32::MAX),
            ),
            ("cmp r10, qword ptr [rbx + 40]", cmp_load(R10, m(RBX, 40))),
            ("cmp rax, qword ptr [r12]", cmp_load(RAX, m(R12, 0))),
            ("cmp r9d, dword ptr [r10 - 4]", cmp_r32_load(R9, m(R10, -4))),
            ("cmp ecx, dword ptr [rbx]", cmp_r32_load(RCX, m(RBX, 0))),
            ("cmp dword ptr [r11 + 0x80], 5", cmp_m32_ri(m(R11, 0x80), 5)),
            (
                "cmp dword ptr [rcx + 4], 0x1000",
                cmp_m32_ri(m(RCX, 4), 0x1000),
            ),
            ("add dword ptr [r11 + 16], 1", add_m32_ri(m(R11, 16), 1)),
            ("add dword ptr [rbx], -0x81", add_m32_ri(m(RBX, 0), -0x81)),
            ("cvtsi2sd xmm0, r11", cvtsi2sd64(XMM0, R11)),
            ("cvtsi2sd xmm2, rax", cvtsi2sd64(XMM2, RAX)),
            ("sub qword ptr [r15 + 64], 1", sub_m_ri8(m(R15, 64), 1)),
            (
                "sub qword ptr [rbx + 0x80], -128",
                sub_m_ri8(m(RBX, 0x80), -128),
            ),
            // The leave of T1 form T on Windows.
            ("rex64 jmp rax", jmp_r_w(RAX)),
            ("rex64 jmp rdi", jmp_r_w(RDI)),
        ]
    }

    #[test]
    fn each_case_equals_its_llvm_mc_golden_line() {
        let (asm, enc) = crate::enc::golden(S, TXT);
        let cases = cases();
        // No golden line without a case, and no case without a golden line.
        assert_eq!(cases.len(), asm.len(), "cases vs .s instruction lines");
        assert_eq!(cases.len(), enc.len(), "cases vs .txt data lines");
        for (i, (text, insn)) in cases.iter().enumerate() {
            assert_eq!(*text, asm[i], "case {i}: the text of .s line {i}");
            let golden: Vec<u8> = enc[i]
                .0
                .split_whitespace()
                .map(|h| u8::from_str_radix(h, 16).expect("hex byte"))
                .collect();
            assert_eq!(insn.as_bytes(), golden, "case {i} {text}");
        }
    }

    /// H38 R8, second half: the length decoder of the unit check (route UNIT-X64-DECODE)
    /// reads each case as one instruction of its full length, also with more bytes after
    /// it; a relocated field is the last 4 bytes and is the operand the decoder reports.
    #[test]
    fn each_case_passes_the_length_decoder_and_its_field_is_last() {
        let mut fields = 0;
        for (text, insn) in cases() {
            let b = insn.as_bytes();
            let d = crate::x64::decode(b, 0).unwrap_or_else(|| panic!("{text}: undecodable"));
            assert_eq!(usize::from(d.len), b.len(), "{text}");
            let mut longer = b.to_vec();
            longer.extend_from_slice(&[0x90; 15]);
            assert_eq!(crate::x64::decode(&longer, 0), Some(d), "{text}");
            if let Some(f) = insn.field() {
                fields += 1;
                assert_eq!(f as usize + 4, b.len(), "{text}: the field is last");
                match b[0] {
                    0xe8 | 0xe9 | 0x0f => assert_eq!(d.rel, Some((f as u8, 4)), "{text}"),
                    // `lea_rip`: the disp32 of the RIP-relative operand (REX.W 8d, mod 00 rm 101).
                    _ if b[1] == 0x8d => {
                        assert_eq!(d.rel, None, "{text}");
                        assert_eq!(d.rip, Some(f as u8), "{text}");
                    }
                    _ => {
                        assert_eq!(d.rel, None, "{text}");
                        assert!(crate::stream::x64_load(b, 0, f).is_some(), "{text}");
                    }
                }
            }
        }
        // 6 load_disp32, 5 + 1 jmp, 16 + 3 jcc, 3 call and 4 lea_rip cases.
        assert_eq!(fields, 38);
    }

    #[test]
    fn only_the_relocated_forms_have_a_field() {
        let m = Mem::new(RCX, 0x1000);
        assert_eq!(mov_load(RAX, m).field(), None);
        assert_eq!(mov_store(m, RAX).field(), None);
        assert_eq!(lea(RAX, m).field(), None);
        assert_eq!(add_ri(RCX, 0x12345).field(), None);
        assert_eq!(load_disp32(RAX, m).field(), Some(3));
        assert_eq!(load_disp32(RAX, Mem::new(R12, 0)).field(), Some(4));
        assert_eq!(jmp_rel32(0).map(|i| i.field()), Ok(Some(1)));
        assert_eq!(call_rel32(0).map(|i| i.field()), Ok(Some(1)));
        assert_eq!(jcc_rel32(Cond::G, 0).map(|i| i.field()), Ok(Some(2)));
        assert_eq!(lea_rip(RCX, 0).field(), Some(3));
        assert_eq!(movzx_load8(RAX, m).field(), None);
        assert_eq!(sti().field(), None);
        assert_eq!(endbr64().field(), None);
    }

    /// The resume marker of T1 form T (the S4 design section 5, "Why a real instruction"): the
    /// length decoder of the unit check reads byte FB as one whole instruction of 1 byte, also
    /// with any byte after it, so `finalize_unit` decodes the text past it.
    #[test]
    fn sti_decodes_as_one_byte() {
        for next in [0x00u8, 0x0f, 0x48, 0xf3, 0xfb, 0xff] {
            let d = crate::x64::decode(&[0xfb, next, 0x90, 0x90, 0x90], 0).expect("decodes");
            assert_eq!((d.len, d.rel, d.rip, d.abs), (1, None, None, false));
        }
        let d = crate::x64::decode(endbr64().as_bytes(), 0).expect("endbr64 decodes");
        assert_eq!(usize::from(d.len), 4);
    }

    /// `llvm-mc` writes `rex64 jmp r11` with 2 REX bytes (48 41), and the CPU ignores the first
    /// one, so r8 to r15 have no golden line. The one REX byte here has W and B, and the rest is
    /// the instruction with no W.
    #[test]
    fn the_wide_jump_has_one_rex_byte() {
        for n in 0..16 {
            let r = Reg::new(n).expect("a register");
            let (plain, wide) = (jmp_r(r), jmp_r_w(r));
            let b = wide.as_bytes();
            assert_eq!(b[0], 0x48 | (n >> 3), "register {n}");
            assert_eq!(b[1..], plain.as_bytes()[usize::from(n >> 3)..], "{n}");
            // The test of the Win64 unwinder: REX with W, FF, /4.
            assert!(b.len() == 3 && b[0] & 0xf8 == 0x48 && b[1] == 0xff && b[2] & 0x38 == 0x20);
            let d = crate::x64::decode(b, 0).expect("decodes");
            assert_eq!((usize::from(d.len), d.rel, d.rip), (3, None, None));
        }
        assert_eq!(jmp_r_w(R11).as_bytes(), [0x49, 0xff, 0xe3]);
    }

    #[test]
    fn counts_and_distances_out_of_range_are_refused() {
        assert_eq!(shl_ri(RAX, 64), Err(EncError::Range));
        assert_eq!(sar_ri(RAX, 255), Err(EncError::Range));
        assert_eq!(jmp_rel32(1 << 31), Err(EncError::Range));
        assert_eq!(call_rel32(-(1 << 31) - 1), Err(EncError::Range));
        assert_eq!(jcc_rel32(Cond::E, i64::MAX), Err(EncError::Range));
        assert_eq!(Reg::new(15), Some(R15));
        assert_eq!(Reg::new(16), None);
        assert_eq!(Xmm::new(16), None);
        assert_eq!(shl_r32_ri(RAX, 32), Err(EncError::Range));
        assert_eq!(rol_ri(RAX, 64), Err(EncError::Range));
        assert_eq!(btc_ri(RAX, 64), Err(EncError::Range));
        let m = |index, shift| MemX {
            base: RAX,
            index,
            shift,
            disp: 0,
        };
        assert_eq!(mov_load_x(RAX, m(RSP, 0)), Err(EncError::Range));
        assert_eq!(mov_store_x(m(RCX, 4), RAX), Err(EncError::Range));
        assert!(lea_x(RAX, m(R12, 3)).is_ok(), "r12 is an index");
        assert_eq!(movzx_load8_x(RAX, m(RSP, 0)), Err(EncError::Range));
        assert_eq!(mov_load32_x(RAX, m(RCX, 4)), Err(EncError::Range));
    }
}

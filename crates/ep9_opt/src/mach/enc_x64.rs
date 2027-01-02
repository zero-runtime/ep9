//! The x86-64 forms that `ep9_masm::enc::x64` does not have. They move there with step A1. Each
//! function gives the bytes of one instruction, in the shortest form, as `llvm-mc` writes it.
//!
//! `tests/golden/x64-enc.txt` has the `llvm-mc` bytes of each form (`tests/enc.rs`).

use ep9_masm::enc::x64::Cond;

use super::{Fp, Gp};

/// An operand that does not fit the form: a register number above 15, or rsp as an index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range;

/// The bytes of one instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Code {
    bytes: [u8; 15],
    len: u8,
}

type Insn = Result<Code, Range>;

impl Code {
    /// The bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    const NONE: Code = Code {
        bytes: [0; 15],
        len: 0,
    };

    fn put(mut self, b: &[u8]) -> Code {
        let at = usize::from(self.len);
        self.bytes[at..at + b.len()].copy_from_slice(b);
        self.len += b.len() as u8;
        self
    }
}

/// A memory operand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// `[base + disp]`.
    Base(Gp, i32),
    /// `[base + index * 8 + disp]`, with the 64 bits of the index.
    Index(Gp, Gp, i32),
    /// `[base + index * 2^n]`, with the 64 bits of the index; n is at most 3.
    Scaled(Gp, Gp, u8),
}

/// The register field: a general or an SSE register number.
fn num(n: u8) -> Result<u8, Range> {
    if n < 16 { Ok(n) } else { Err(Range) }
}

/// `[prefix] [REX] op ModRM(11, reg, rm)`. `byte` forces a REX byte for spl to dil.
fn reg_form(prefix: Option<u8>, w: bool, op: &[u8], reg: u8, rm: u8, byte: bool) -> Insn {
    let (reg, rm) = (num(reg)?, num(rm)?);
    let rex = 0x40 | u8::from(w) << 3 | (reg >> 3) << 2 | (rm >> 3);
    let mut c = Code::NONE;
    if let Some(p) = prefix {
        c = c.put(&[p]);
    }
    if rex != 0x40 || (byte && rm >= 4) {
        c = c.put(&[rex]);
    }
    Ok(c.put(op).put(&[0xc0 | (reg & 7) << 3 | (rm & 7)]))
}

/// `[prefix] [REX] op ModRM(mem) [SIB] [disp]`.
fn mem_form(prefix: Option<u8>, w: bool, op: &[u8], reg: u8, m: Place) -> Insn {
    mem_bytes(prefix, w, op, reg, m, false)
}

/// The same; `byte` forces a REX byte for spl to dil.
fn mem_bytes(prefix: Option<u8>, w: bool, op: &[u8], reg: u8, m: Place, byte: bool) -> Insn {
    let reg = num(reg)?;
    let (base, index, disp, scale) = match m {
        Place::Base(b, d) => (num(b.0)?, None, d, 0),
        Place::Index(_, Gp(4), _) | Place::Scaled(_, Gp(4), _) | Place::Scaled(_, _, 4..) => {
            return Err(Range);
        }
        Place::Index(b, i, d) => (num(b.0)?, Some(num(i.0)?), d, 3),
        Place::Scaled(b, i, n) => (num(b.0)?, Some(num(i.0)?), 0, n),
    };
    let rex =
        0x40 | u8::from(w) << 3 | (reg >> 3) << 2 | index.map_or(0, |i| i >> 3) << 1 | (base >> 3);
    let mut c = Code::NONE;
    if let Some(p) = prefix {
        c = c.put(&[p]);
    }
    if rex != 0x40 || (byte && reg >= 4) {
        c = c.put(&[rex]);
    }
    c = c.put(op);
    // rbp and r13 as a base have no form with no displacement.
    let mode = if disp == 0 && base & 7 != 5 {
        0
    } else if i8::try_from(disp).is_ok() {
        1
    } else {
        2
    };
    let modrm = mode << 6 | (reg & 7) << 3;
    c = match index {
        Some(i) => c.put(&[modrm | 4, scale << 6 | (i & 7) << 3 | (base & 7)]),
        // rsp and r12 as a base need a SIB byte.
        None if base & 7 == 4 => c.put(&[modrm | 4, 0x24]),
        None => c.put(&[modrm | (base & 7)]),
    };
    Ok(match mode {
        0 => c,
        1 => c.put(&[disp as u8]),
        _ => c.put(&disp.to_le_bytes()),
    })
}

/// `movsd dst, qword ptr [m]`.
pub fn movsd_load(dst: Fp, m: Place) -> Insn {
    mem_form(Some(0xf2), false, &[0x0f, 0x10], dst.0, m)
}

/// `movsd qword ptr [m], src`.
pub fn movsd_store(m: Place, src: Fp) -> Insn {
    mem_form(Some(0xf2), false, &[0x0f, 0x11], src.0, m)
}

/// `mov dst, qword ptr [m]`.
pub fn mov_load(dst: Gp, m: Place) -> Insn {
    mem_form(None, true, &[0x8b], dst.0, m)
}

/// `mov qword ptr [m], src`.
pub fn mov_store(m: Place, src: Gp) -> Insn {
    mem_form(None, true, &[0x89], src.0, m)
}

/// `mov dword ptr [m], src32`.
pub fn mov_store32(m: Place, src: Gp) -> Insn {
    mem_form(None, false, &[0x89], src.0, m)
}

/// `mov qword ptr [m], imm`: the imm32 with its sign.
pub fn mov_store_imm(m: Place, imm: i32) -> Insn {
    Ok(mem_form(None, true, &[0xc7], 0, m)?.put(&imm.to_le_bytes()))
}

/// `cmp a8, byte ptr [m]`: the flags of a - m on the low byte. Not for spl to dil.
pub fn cmp_r8_m(a: Gp, m: Place) -> Insn {
    // Without a REX byte the numbers 4 to 7 are ah to bh.
    if (4..8).contains(&a.0) {
        return Err(Range);
    }
    mem_form(None, false, &[0x3a], a.0, m)
}

/// `cmp a32, dword ptr [m]`: the flags of a - m.
pub fn cmp_r32_m(a: Gp, m: Place) -> Insn {
    mem_form(None, false, &[0x3b], a.0, m)
}

/// `cmp byte ptr [m], imm`.
pub fn cmp_m8_imm(m: Place, imm: u8) -> Insn {
    Ok(mem_form(None, false, &[0x80], 7, m)?.put(&[imm]))
}

/// `movups xmmword ptr [m], src`.
pub fn movups_store(m: Place, src: Fp) -> Insn {
    mem_form(None, false, &[0x0f, 0x11], src.0, m)
}

/// `punpcklqdq dst, src`: the low half of `src` goes to the high half of `dst`.
pub fn punpcklqdq(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0x6c], dst.0, src.0, false)
}

/// `xorpd dst, src`: the bits.
pub fn xorpd(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0x57], dst.0, src.0, false)
}

/// `cvttsd2si dst64, src`: rounds to zero; -2^63 for a NaN and a value outside the 64 bits.
pub fn cvttsd2si_r64(dst: Gp, src: Fp) -> Insn {
    reg_form(Some(0xf2), true, &[0x0f, 0x2c], dst.0, src.0, false)
}

/// `set<cond> dst8`: 1 or 0 in the low byte; the other bits stay.
pub fn setcc(c: Cond, dst: Gp) -> Insn {
    reg_form(None, false, &[0x0f, 0x90 | c as u8], 0, dst.0, true)
}

/// `movzx dst32, src8`.
pub fn movzx_r8(dst: Gp, src: Gp) -> Insn {
    reg_form(None, false, &[0x0f, 0xb6], dst.0, src.0, true)
}

/// `cmov<cond> dst, src`.
pub fn cmovcc(c: Cond, dst: Gp, src: Gp) -> Insn {
    reg_form(None, true, &[0x0f, 0x40 | c as u8], dst.0, src.0, false)
}

/// `shl dst32, cl`: by the low 5 bits.
pub fn shl_cl(dst: Gp) -> Insn {
    reg_form(None, false, &[0xd3], 4, dst.0, false)
}

/// `shr dst32, cl`: by the low 5 bits.
pub fn shr_cl(dst: Gp) -> Insn {
    reg_form(None, false, &[0xd3], 5, dst.0, false)
}

/// `sar dst32, cl`: by the low 5 bits.
pub fn sar_cl(dst: Gp) -> Insn {
    reg_form(None, false, &[0xd3], 7, dst.0, false)
}

/// `cdq`: edx:eax = eax with its sign.
pub fn cdq() -> Code {
    Code::NONE.put(&[0x99])
}

/// `idiv src32`: eax = edx:eax / src, edx = the remainder. A divisor of 0 and -2^31 / -1 trap.
pub fn idiv_r32(src: Gp) -> Insn {
    reg_form(None, false, &[0xf7], 7, src.0, false)
}

/// `neg dst32`: the O flag for -2^31.
pub fn neg_r32(dst: Gp) -> Insn {
    reg_form(None, false, &[0xf7], 3, dst.0, false)
}

/// `movsxd dst, src32`.
pub fn movsxd(dst: Gp, src: Gp) -> Insn {
    reg_form(None, true, &[0x63], dst.0, src.0, false)
}

/// `movabs dst, imm64`.
pub fn movabs(dst: Gp, imm: u64) -> Insn {
    let n = num(dst.0)?;
    let op = [0x48 | (n >> 3), 0xb8 | (n & 7)];
    Ok(Code::NONE.put(&op).put(&imm.to_le_bytes()))
}

/// `bts dst, src`: the bit with the number `src` (its low 6 bits) becomes 1.
pub fn bts(dst: Gp, src: Gp) -> Insn {
    reg_form(None, true, &[0x0f, 0xab], src.0, dst.0, false)
}

/// `and dst32, src32`.
pub fn and_r32(dst: Gp, src: Gp) -> Insn {
    reg_form(None, false, &[0x21], src.0, dst.0, false)
}

/// `or dst32, src32`.
pub fn or_r32(dst: Gp, src: Gp) -> Insn {
    reg_form(None, false, &[0x09], src.0, dst.0, false)
}

/// `xor dst32, src32`.
pub fn xor_r32(dst: Gp, src: Gp) -> Insn {
    reg_form(None, false, &[0x31], src.0, dst.0, false)
}

/// The imm8 form, the short form of eax, or the imm32 form of an ALU operation.
fn alu_imm(n: u8, dst: Gp, imm: i32) -> Insn {
    if let Ok(i) = i8::try_from(imm) {
        return Ok(reg_form(None, false, &[0x83], n, dst.0, false)?.put(&[i as u8]));
    }
    let c = if dst.0 == 0 {
        Code::NONE.put(&[n << 3 | 5])
    } else {
        reg_form(None, false, &[0x81], n, dst.0, false)?
    };
    Ok(c.put(&imm.to_le_bytes()))
}

/// `or dst32, imm`.
pub fn or_r32_ri(dst: Gp, imm: i32) -> Insn {
    alu_imm(1, dst, imm)
}

/// `sub dst32, imm`.
pub fn sub_r32_ri(dst: Gp, imm: i32) -> Insn {
    alu_imm(5, dst, imm)
}

/// `xor dst32, imm`.
pub fn xor_r32_ri(dst: Gp, imm: i32) -> Insn {
    alu_imm(6, dst, imm)
}

/// `imul dst32, src32, imm`: the O flag when the product is no int32.
pub fn imul_r32_ri(dst: Gp, src: Gp, imm: i32) -> Insn {
    if let Ok(i) = i8::try_from(imm) {
        return Ok(reg_form(None, false, &[0x6b], dst.0, src.0, false)?.put(&[i as u8]));
    }
    Ok(reg_form(None, false, &[0x69], dst.0, src.0, false)?.put(&imm.to_le_bytes()))
}

/// `sqrtsd dst, src`.
pub fn sqrtsd(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0xf2), false, &[0x0f, 0x51], dst.0, src.0, false)
}

/// `andpd dst, src`: the bits.
pub fn andpd(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0x54], dst.0, src.0, false)
}

/// `orpd dst, src`: the bits.
pub fn orpd(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0x56], dst.0, src.0, false)
}

/// `minsd dst, src`: `src` for two zeros and for a NaN.
pub fn minsd(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0xf2), false, &[0x0f, 0x5d], dst.0, src.0, false)
}

/// `maxsd dst, src`: `src` for two zeros and for a NaN.
pub fn maxsd(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0xf2), false, &[0x0f, 0x5f], dst.0, src.0, false)
}

/// `cvtsi2sd dst, src64`. The high half of `dst` stays.
pub fn cvtsi2sd_r64(dst: Fp, src: Gp) -> Insn {
    reg_form(Some(0xf2), true, &[0x0f, 0x2a], dst.0, src.0, false)
}

/// `cvtsd2ss dst, src`: the nearest float.
pub fn cvtsd2ss(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0xf2), false, &[0x0f, 0x5a], dst.0, src.0, false)
}

/// `cvtss2sd dst, src`.
pub fn cvtss2sd(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0xf3), false, &[0x0f, 0x5a], dst.0, src.0, false)
}

/// `bsr dst, src`: the number of the highest bit that is set. `dst` has no meaning for 0.
pub fn bsr_r64(dst: Gp, src: Gp) -> Insn {
    reg_form(None, true, &[0x0f, 0xbd], dst.0, src.0, false)
}

/// `movzx dst32, byte ptr [m]`.
pub fn movzx_load8(dst: Gp, m: Place) -> Insn {
    mem_form(None, false, &[0x0f, 0xb6], dst.0, m)
}

/// `movsx dst32, byte ptr [m]`.
pub fn movsx_load8(dst: Gp, m: Place) -> Insn {
    mem_form(None, false, &[0x0f, 0xbe], dst.0, m)
}

/// `movzx dst32, word ptr [m]`.
pub fn movzx_load16(dst: Gp, m: Place) -> Insn {
    mem_form(None, false, &[0x0f, 0xb7], dst.0, m)
}

/// `movsx dst32, word ptr [m]`.
pub fn movsx_load16(dst: Gp, m: Place) -> Insn {
    mem_form(None, false, &[0x0f, 0xbf], dst.0, m)
}

/// `mov dst32, dword ptr [m]`: the high half gets 0.
pub fn mov_load32(dst: Gp, m: Place) -> Insn {
    mem_form(None, false, &[0x8b], dst.0, m)
}

/// `mov byte ptr [m], src8`.
pub fn mov_store8(m: Place, src: Gp) -> Insn {
    mem_bytes(None, false, &[0x88], src.0, m, true)
}

/// `mov word ptr [m], src16`.
pub fn mov_store16(m: Place, src: Gp) -> Insn {
    mem_form(Some(0x66), false, &[0x89], src.0, m)
}

/// `movss dst, dword ptr [m]`: the rest of `dst` gets 0.
pub fn movss_load(dst: Fp, m: Place) -> Insn {
    mem_form(Some(0xf3), false, &[0x0f, 0x10], dst.0, m)
}

/// `movss dword ptr [m], src`.
pub fn movss_store(m: Place, src: Fp) -> Insn {
    mem_form(Some(0xf3), false, &[0x0f, 0x11], src.0, m)
}

/// `cvtsd2si dst32, src`: the nearest integer, a half to the even one; -2^31 for a NaN and a value outside int32.
pub fn cvtsd2si_r32(dst: Gp, src: Fp) -> Insn {
    reg_form(Some(0xf2), false, &[0x0f, 0x2d], dst.0, src.0, false)
}

/// `mul src64`: unsigned `rdx:rax = rax * src64`.
pub fn mul_r64(src: Gp) -> Insn {
    reg_form(None, true, &[0xf7], 4, src.0, false)
}

/// `div src64`: unsigned `rax = rdx:rax / src64`, `rdx` = remainder.
pub fn div_r64(src: Gp) -> Insn {
    reg_form(None, true, &[0xf7], 6, src.0, false)
}

/// `movupd dst, xmmword ptr [m]`.
pub fn movupd_load(dst: Fp, m: Place) -> Insn {
    mem_form(Some(0x66), false, &[0x0f, 0x10], dst.0, m)
}

/// `movupd xmmword ptr [m], src`.
pub fn movupd_store(m: Place, src: Fp) -> Insn {
    mem_form(Some(0x66), false, &[0x0f, 0x11], src.0, m)
}

/// `movapd dst, src`.
pub fn movapd(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0x28], dst.0, src.0, false)
}

/// `mulpd dst, src`.
pub fn mulpd(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0x59], dst.0, src.0, false)
}

/// `addpd dst, src`.
pub fn addpd(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0x58], dst.0, src.0, false)
}

/// `subpd dst, src`.
pub fn subpd(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0x5c], dst.0, src.0, false)
}

/// `unpcklpd dst, src`: broadcast low f64 when `dst == src`.
pub fn unpcklpd(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0x14], dst.0, src.0, false)
}

/// `cmpunordpd dst, src`: all-1s in each f64 lane that is NaN.
pub fn cmpunordpd(dst: Fp, src: Fp) -> Insn {
    Ok(reg_form(Some(0x66), false, &[0x0f, 0xc2], dst.0, src.0, false)?.put(&[0x03]))
}

/// `movmskpd dst32, src`: sign bits of the 2 f64 lanes.
pub fn movmskpd(dst: Gp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0x50], dst.0, src.0, false)
}

/// `movdqu dst, xmmword ptr [m]`.
pub fn movdqu_load(dst: Fp, m: Place) -> Insn {
    mem_form(Some(0xf3), false, &[0x0f, 0x6f], dst.0, m)
}

/// `pxor dst, src`.
pub fn pxor(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0xef], dst.0, src.0, false)
}

/// `psadbw dst, src`: sum of absolute differences of 8-byte halves into 2 qwords.
pub fn psadbw(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0xf6], dst.0, src.0, false)
}

/// `paddq dst, src`: packed 64-bit integer add.
pub fn paddq(dst: Fp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0xd4], dst.0, src.0, false)
}

/// `pshufd dst, src, imm`.
pub fn pshufd(dst: Fp, src: Fp, imm: u8) -> Insn {
    Ok(reg_form(Some(0x66), false, &[0x0f, 0x70], dst.0, src.0, false)?.put(&[imm]))
}

/// `psrldq dst, imm`: shift right by `imm` bytes.
pub fn psrldq(dst: Fp, imm: u8) -> Insn {
    Ok(reg_form(Some(0x66), false, &[0x0f, 0x73], 3, dst.0, false)?.put(&[imm]))
}

/// `movd dst32, src`.
pub fn movd_to_gp(dst: Gp, src: Fp) -> Insn {
    reg_form(Some(0x66), false, &[0x0f, 0x7e], src.0, dst.0, false)
}

/// `movq dst64, src`.
pub fn movq_to_gp(dst: Gp, src: Fp) -> Insn {
    reg_form(Some(0x66), true, &[0x0f, 0x7e], src.0, dst.0, false)
}

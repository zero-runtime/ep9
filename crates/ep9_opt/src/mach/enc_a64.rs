//! The aarch64 forms that `ep9_masm::enc::a64` does not have. They move there with step A1. Each
//! function gives one word; [`Range`] says that an operand does not fit.
//!
//! `tests/golden/a64-enc.txt` has the `llvm-mc` word of each form (`tests/enc.rs`).

use ep9_masm::enc::a64::Cond;

use super::{Fp, Gp};

/// An operand that does not fit the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range;

type Word = Result<u32, Range>;

/// A general register field: x0 to x30. Number 31 has two meanings, so no form here takes it.
const fn g(r: Gp) -> Word {
    if r.0 <= 30 {
        Ok(r.0 as u32)
    } else {
        Err(Range)
    }
}

const fn f(r: Fp) -> Word {
    if r.0 <= 31 {
        Ok(r.0 as u32)
    } else {
        Err(Range)
    }
}

/// A base register: x0 to x30, or 31 for the stack pointer.
const fn base(r: Gp) -> Word {
    if r.0 <= 31 {
        Ok(r.0 as u32)
    } else {
        Err(Range)
    }
}

fn rrr(op: u32, rd: Gp, rn: Gp, rm: Gp) -> Word {
    Ok(op | g(rm)? << 16 | g(rn)? << 5 | g(rd)?)
}

/// `csel xd, xn, xm, cond`.
pub fn csel(rd: Gp, rn: Gp, rm: Gp, c: Cond) -> Word {
    Ok(rrr(0x9a80_0000, rd, rn, rm)? | (c as u32) << 12)
}

/// `cset wd, cond`: 1 or 0. `al` has no opposite condition.
pub fn cset_w(rd: Gp, c: Cond) -> Word {
    if matches!(c, Cond::Al) {
        return Err(Range);
    }
    Ok(0x1a9f_07e0 | ((c as u32) ^ 1) << 12 | g(rd)?)
}

/// `lsl wd, wn, wm`: by the low 5 bits of `wm`.
pub fn lslv_w(rd: Gp, rn: Gp, rm: Gp) -> Word {
    rrr(0x1ac0_2000, rd, rn, rm)
}

/// `lsl xd, xn, xm`: by the low 6 bits of `xm`.
pub fn lslv(rd: Gp, rn: Gp, rm: Gp) -> Word {
    rrr(0x9ac0_2000, rd, rn, rm)
}

/// `asr wd, wn, wm`: by the low 5 bits of `wm`.
pub fn asrv_w(rd: Gp, rn: Gp, rm: Gp) -> Word {
    rrr(0x1ac0_2800, rd, rn, rm)
}

/// `sdiv wd, wn, wm`: rounds to zero; 0 for a divisor of 0; -2^31 for -2^31 / -1.
pub fn sdiv_w(rd: Gp, rn: Gp, rm: Gp) -> Word {
    rrr(0x1ac0_0c00, rd, rn, rm)
}

/// `msub wd, wn, wm, wa`: `wa - wn * wm`.
pub fn msub_w(rd: Gp, rn: Gp, rm: Gp, ra: Gp) -> Word {
    Ok(rrr(0x1b00_8000, rd, rn, rm)? | g(ra)? << 10)
}

/// `mul wd, wn, wm`: the low 32 bits.
pub fn mul_w(rd: Gp, rn: Gp, rm: Gp) -> Word {
    rrr(0x1b00_7c00, rd, rn, rm)
}

/// `neg wd, wm`.
pub fn neg_w(rd: Gp, rm: Gp) -> Word {
    Ok(0x4b00_03e0 | g(rm)? << 16 | g(rd)?)
}

/// `negs wd, wm`: the V flag for -2^31.
pub fn negs_w(rd: Gp, rm: Gp) -> Word {
    Ok(0x6b00_03e0 | g(rm)? << 16 | g(rd)?)
}

/// `mov wd, wm`: the high half gets 0.
pub fn mov_w(rd: Gp, rm: Gp) -> Word {
    Ok(0x2a00_03e0 | g(rm)? << 16 | g(rd)?)
}

/// `and wd, wn, wm`.
pub fn and_w(rd: Gp, rn: Gp, rm: Gp) -> Word {
    rrr(0x0a00_0000, rd, rn, rm)
}

/// `orr wd, wn, wm`.
pub fn orr_w(rd: Gp, rn: Gp, rm: Gp) -> Word {
    rrr(0x2a00_0000, rd, rn, rm)
}

/// `eor wd, wn, wm`.
pub fn eor_w(rd: Gp, rn: Gp, rm: Gp) -> Word {
    rrr(0x4a00_0000, rd, rn, rm)
}

fn scaled(offset: u32, size: u32) -> Word {
    if offset & (size - 1) == 0 && offset / size < 4096 {
        Ok((offset / size) << 10)
    } else {
        Err(Range)
    }
}

fn near(offset: i32) -> Word {
    if (-256..256).contains(&offset) {
        Ok((offset as u32 & 0x1ff) << 12)
    } else {
        Err(Range)
    }
}

/// `ldr wt, [xn, #offset]`: a multiple of 4 below 16384. The high half gets 0.
pub fn ldr_w(rt: Gp, rn: Gp, offset: u32) -> Word {
    Ok(0xb940_0000 | scaled(offset, 4)? | base(rn)? << 5 | g(rt)?)
}

/// `str wt, [xn, #offset]`: a multiple of 4 below 16384.
pub fn str_w(rt: Gp, rn: Gp, offset: u32) -> Word {
    Ok(0xb900_0000 | scaled(offset, 4)? | base(rn)? << 5 | g(rt)?)
}

/// `ldr xt, <place>` with the distance 0: the distance is the field of a conditional branch.
pub fn ldr_literal(rt: Gp) -> Word {
    Ok(0x5800_0000 | g(rt)?)
}

/// `ldr xt, [xn, wm, uxtw #3]`.
pub fn ldr_uxtw(rt: Gp, rn: Gp, rm: Gp) -> Word {
    Ok(0xf860_5800 | g(rm)? << 16 | base(rn)? << 5 | g(rt)?)
}

/// `str xt, [xn, wm, uxtw #3]`.
pub fn str_uxtw(rt: Gp, rn: Gp, rm: Gp) -> Word {
    Ok(0xf820_5800 | g(rm)? << 16 | base(rn)? << 5 | g(rt)?)
}

/// `ldr dt, [xn, #offset]`: a multiple of 8 below 32768.
pub fn ldr_d(ft: Fp, rn: Gp, offset: u32) -> Word {
    Ok(0xfd40_0000 | scaled(offset, 8)? | base(rn)? << 5 | f(ft)?)
}

/// `str dt, [xn, #offset]`: a multiple of 8 below 32768.
pub fn str_d(ft: Fp, rn: Gp, offset: u32) -> Word {
    Ok(0xfd00_0000 | scaled(offset, 8)? | base(rn)? << 5 | f(ft)?)
}

/// `ldur dt, [xn, #offset]`: -256 to 255.
pub fn ldur_d(ft: Fp, rn: Gp, offset: i32) -> Word {
    Ok(0xfc40_0000 | near(offset)? | base(rn)? << 5 | f(ft)?)
}

/// `stur dt, [xn, #offset]`: -256 to 255.
pub fn stur_d(ft: Fp, rn: Gp, offset: i32) -> Word {
    Ok(0xfc00_0000 | near(offset)? | base(rn)? << 5 | f(ft)?)
}

/// `ldr dt, [xn, wm, uxtw #3]`.
pub fn ldr_d_uxtw(ft: Fp, rn: Gp, rm: Gp) -> Word {
    Ok(0xfc60_5800 | g(rm)? << 16 | base(rn)? << 5 | f(ft)?)
}

/// `str dt, [xn, wm, uxtw #3]`.
pub fn str_d_uxtw(ft: Fp, rn: Gp, rm: Gp) -> Word {
    Ok(0xfc20_5800 | g(rm)? << 16 | base(rn)? << 5 | f(ft)?)
}

/// `stp dt, du, [xn, #offset]`: a multiple of 8 from -512 to 504.
pub fn stp_d(ft: Fp, fu: Fp, rn: Gp, offset: i32) -> Word {
    if offset & 7 != 0 || !(-512..=504).contains(&offset) {
        return Err(Range);
    }
    let imm = (offset >> 3) as u32 & 0x7f;
    Ok(0x6d00_0000 | imm << 15 | f(fu)? << 10 | base(rn)? << 5 | f(ft)?)
}

/// `dup vd.2d, xn`.
pub fn dup_2d(vd: Fp, rn: Gp) -> Word {
    Ok(0x4e08_0c00 | g(rn)? << 5 | f(vd)?)
}

/// `stp qt, qt, [xn, #offset]`: a multiple of 16 from 0 to 1008. The same register two times.
pub fn stp_q(vt: Fp, rn: Gp, offset: u32) -> Word {
    if offset & 15 != 0 || offset > 1008 {
        return Err(Range);
    }
    Ok(0xad00_0000 | (offset >> 4) << 15 | f(vt)? << 10 | base(rn)? << 5 | f(vt)?)
}

/// `stp qt, qt, [xn], #32`. The same register two times.
pub fn stp_q_post(vt: Fp, rn: Gp) -> Word {
    Ok(0xac81_0000 | f(vt)? << 10 | base(rn)? << 5 | f(vt)?)
}

/// `str qt, [xn, #offset]`: a multiple of 16 below 65536.
pub fn str_q(vt: Fp, rn: Gp, offset: u32) -> Word {
    Ok(0x3d80_0000 | scaled(offset, 16)? | base(rn)? << 5 | f(vt)?)
}

/// `ret xn`.
pub fn ret_to(rn: Gp) -> Word {
    Ok(0xd65f_0000 | g(rn)? << 5)
}

/// `fneg dd, dn`.
pub fn fneg(fd: Fp, fnn: Fp) -> Word {
    Ok(0x1e61_4000 | f(fnn)? << 5 | f(fd)?)
}

/// `fmov dd, dn`.
pub fn fmov(fd: Fp, fnn: Fp) -> Word {
    Ok(0x1e60_4000 | f(fnn)? << 5 | f(fd)?)
}

/// `fcmp dn, #0.0`.
pub fn fcmp_zero(fnn: Fp) -> Word {
    Ok(0x1e60_2008 | f(fnn)? << 5)
}

/// `fcvtzs xd, dn`: rounds to zero; the nearest end for a value outside the 64 bits; 0 for a NaN.
pub fn fcvtzs_x(rd: Gp, fnn: Fp) -> Word {
    Ok(0x9e78_0000 | f(fnn)? << 5 | g(rd)?)
}

/// `sxtw xd, wn`.
pub fn sxtw(rd: Gp, rn: Gp) -> Word {
    Ok(0x9340_7c00 | g(rn)? << 5 | g(rd)?)
}

fn dd(op: u32, fd: Fp, fnn: Fp) -> Word {
    Ok(op | f(fnn)? << 5 | f(fd)?)
}

/// `fsqrt dd, dn`.
pub fn fsqrt(fd: Fp, fnn: Fp) -> Word {
    dd(0x1e61_c000, fd, fnn)
}

/// `fabs dd, dn`.
pub fn fabs(fd: Fp, fnn: Fp) -> Word {
    dd(0x1e60_c000, fd, fnn)
}

/// `frintm dd, dn`: the integer below; -0 stays.
pub fn frintm(fd: Fp, fnn: Fp) -> Word {
    dd(0x1e65_4000, fd, fnn)
}

/// `frintp dd, dn`: the integer above; -0 for a number between -1 and 0.
pub fn frintp(fd: Fp, fnn: Fp) -> Word {
    dd(0x1e64_c000, fd, fnn)
}

/// `frintz dd, dn`: the integer part; -0 for a number between -1 and 0.
pub fn frintz(fd: Fp, fnn: Fp) -> Word {
    dd(0x1e65_c000, fd, fnn)
}

/// `fcvt sd, dn`: the nearest float.
pub fn fcvt_sd(fd: Fp, fnn: Fp) -> Word {
    dd(0x1e62_4000, fd, fnn)
}

/// `fcvt dd, sn`.
pub fn fcvt_ds(fd: Fp, fnn: Fp) -> Word {
    dd(0x1e22_c000, fd, fnn)
}

/// `fmin dd, dn, dm`: a NaN if one is a NaN; -0 is below 0.
pub fn fmin(fd: Fp, fnn: Fp, fm: Fp) -> Word {
    Ok(dd(0x1e60_5800, fd, fnn)? | f(fm)? << 16)
}

/// `fmax dd, dn, dm`: a NaN if one is a NaN; 0 is above -0.
pub fn fmax(fd: Fp, fnn: Fp, fm: Fp) -> Word {
    Ok(dd(0x1e60_4800, fd, fnn)? | f(fm)? << 16)
}

/// `clz wd, wn`: 32 for 0.
pub fn clz_w(rd: Gp, rn: Gp) -> Word {
    Ok(0x5ac0_1000 | g(rn)? << 5 | g(rd)?)
}

/// A load or a store of one element of a typed array: `<op> <rt>, [xn, wm, uxtw #n]` with the size of the
/// element as the scale.
fn item(op: u32, rt: u32, rn: Gp, rm: Gp) -> Word {
    Ok(op | g(rm)? << 16 | base(rn)? << 5 | rt)
}

/// `ldrb wt, [xn, wm, uxtw]`: the rest gets 0.
pub fn ldrb_uxtw(rt: Gp, rn: Gp, rm: Gp) -> Word {
    item(0x3860_4800, g(rt)?, rn, rm)
}

/// `ldrsb wt, [xn, wm, uxtw]`.
pub fn ldrsb_uxtw(rt: Gp, rn: Gp, rm: Gp) -> Word {
    item(0x38e0_4800, g(rt)?, rn, rm)
}

/// `ldrh wt, [xn, wm, uxtw #1]`: the rest gets 0.
pub fn ldrh_uxtw(rt: Gp, rn: Gp, rm: Gp) -> Word {
    item(0x7860_5800, g(rt)?, rn, rm)
}

/// `ldrsh wt, [xn, wm, uxtw #1]`.
pub fn ldrsh_uxtw(rt: Gp, rn: Gp, rm: Gp) -> Word {
    item(0x78e0_5800, g(rt)?, rn, rm)
}

/// `ldr wt, [xn, wm, uxtw #2]`: the high half gets 0.
pub fn ldr_w_uxtw(rt: Gp, rn: Gp, rm: Gp) -> Word {
    item(0xb860_5800, g(rt)?, rn, rm)
}

/// `ldr st, [xn, wm, uxtw #2]`.
pub fn ldr_s_uxtw(ft: Fp, rn: Gp, rm: Gp) -> Word {
    item(0xbc60_5800, f(ft)?, rn, rm)
}

/// `strb wt, [xn, wm, uxtw]`.
pub fn strb_uxtw(rt: Gp, rn: Gp, rm: Gp) -> Word {
    item(0x3820_4800, g(rt)?, rn, rm)
}

/// `strh wt, [xn, wm, uxtw #1]`.
pub fn strh_uxtw(rt: Gp, rn: Gp, rm: Gp) -> Word {
    item(0x7820_5800, g(rt)?, rn, rm)
}

/// `str wt, [xn, wm, uxtw #2]`.
pub fn str_w_uxtw(rt: Gp, rn: Gp, rm: Gp) -> Word {
    item(0xb820_5800, g(rt)?, rn, rm)
}

/// `str st, [xn, wm, uxtw #2]`.
pub fn str_s_uxtw(ft: Fp, rn: Gp, rm: Gp) -> Word {
    item(0xbc20_5800, f(ft)?, rn, rm)
}

/// `fcvtns wd, dn`: the nearest integer, a half to the even one; the nearest end for a value outside int32; 0
/// for a NaN.
pub fn fcvtns_w(rd: Gp, fnn: Fp) -> Word {
    Ok(0x1e60_0000 | f(fnn)? << 5 | g(rd)?)
}

/// `ucvtf dd, wn`.
pub fn ucvtf_dw(fd: Fp, rn: Gp) -> Word {
    Ok(0x1e63_0000 | g(rn)? << 5 | f(fd)?)
}

/// `udiv xd, xn, xm`.
pub fn udiv(rd: Gp, rn: Gp, rm: Gp) -> Word {
    rrr(0x9ac0_0800, rd, rn, rm)
}

/// `umulh xd, xn, xm`: high 64 bits of unsigned 64x64 product.
pub fn umulh(rd: Gp, rn: Gp, rm: Gp) -> Word {
    rrr(0x9bc0_7c00, rd, rn, rm)
}

/// `add xd, xn, wm, sxtw #shift`: shift in 0..=3.
pub fn add_sxtw(rd: Gp, rn: Gp, rm: Gp, shift: u8) -> Word {
    if shift > 3 {
        return Err(Range);
    }
    Ok(0x8b20_c000 | g(rm)? << 16 | u32::from(shift) << 10 | base(rn)? << 5 | g(rd)?)
}

/// `ldr qt, [xn, #offset]`: `offset` is a multiple of 16, up to 65520.
pub fn ldr_q(vt: Fp, rn: Gp, offset: u32) -> Word {
    if offset % 16 != 0 || offset > 65520 {
        return Err(Range);
    }
    Ok(0x3dc0_0000 | (offset / 16) << 10 | base(rn)? << 5 | f(vt)?)
}

/// `fmul vd.2d, vn.2d, vm.2d`.
pub fn fmul_2d(vd: Fp, vn: Fp, vm: Fp) -> Word {
    Ok(0x6e60_dc00 | f(vm)? << 16 | f(vn)? << 5 | f(vd)?)
}

/// `fadd vd.2d, vn.2d, vm.2d`.
pub fn fadd_2d(vd: Fp, vn: Fp, vm: Fp) -> Word {
    Ok(0x4e60_d400 | f(vm)? << 16 | f(vn)? << 5 | f(vd)?)
}

/// `fsub vd.2d, vn.2d, vm.2d`.
pub fn fsub_2d(vd: Fp, vn: Fp, vm: Fp) -> Word {
    Ok(0x4ee0_d400 | f(vm)? << 16 | f(vn)? << 5 | f(vd)?)
}

/// `dup vd.2d, vn.d[0]`.
pub fn dup_2d_v(vd: Fp, vn: Fp) -> Word {
    Ok(0x4e08_0400 | f(vn)? << 5 | f(vd)?)
}

/// `fcmeq vd.2d, vn.2d, vm.2d`.
pub fn fcmeq_2d(vd: Fp, vn: Fp, vm: Fp) -> Word {
    Ok(0x4e60_e400 | f(vm)? << 16 | f(vn)? << 5 | f(vd)?)
}

/// `and vd.16b, vn.16b, vm.16b`.
pub fn and_16b(vd: Fp, vn: Fp, vm: Fp) -> Word {
    Ok(0x4e20_1c00 | f(vm)? << 16 | f(vn)? << 5 | f(vd)?)
}

/// `eor vd.16b, vn.16b, vm.16b`.
pub fn eor_16b(vd: Fp, vn: Fp, vm: Fp) -> Word {
    Ok(0x6e20_1c00 | f(vm)? << 16 | f(vn)? << 5 | f(vd)?)
}

/// `ext vd.16b, vn.16b, vm.16b, #imm4`.
pub fn ext_16b(vd: Fp, vn: Fp, vm: Fp, imm4: u8) -> Word {
    if imm4 > 15 {
        return Err(Range);
    }
    Ok(0x6e00_0000 | f(vm)? << 16 | u32::from(imm4) << 11 | f(vn)? << 5 | f(vd)?)
}

/// `uaddlp vd.8h, vn.16b`.
pub fn uaddlp_8h(vd: Fp, vn: Fp) -> Word {
    Ok(0x6e20_2800 | f(vn)? << 5 | f(vd)?)
}

/// `uadalp vd.4s, vn.8h`.
pub fn uadalp_4s(vd: Fp, vn: Fp) -> Word {
    Ok(0x6e60_6800 | f(vn)? << 5 | f(vd)?)
}

/// `uaddlv dd, vn.4s`.
pub fn uaddlv_4s(vd: Fp, vn: Fp) -> Word {
    Ok(0x6eb0_3800 | f(vn)? << 5 | f(vd)?)
}

/// `fmov xd, dn`.
pub fn fmov_xd(rd: Gp, fn_: Fp) -> Word {
    Ok(0x9e66_0000 | f(fn_)? << 5 | g(rd)?)
}

/// `mov xd, vn.d[1]` (`umov`).
pub fn umov_d1(rd: Gp, vn: Fp) -> Word {
    Ok(0x4e18_3c00 | f(vn)? << 5 | g(rd)?)
}

/// `umov wd, vn.b[0]`.
pub fn umov_b0(rd: Gp, vn: Fp) -> Word {
    Ok(0x0e01_3c00 | f(vn)? << 5 | g(rd)?)
}

/// `scvtf dd, xn`.
pub fn scvtf_dx(fd: Fp, rn: Gp) -> Word {
    Ok(0x9e62_0000 | g(rn)? << 5 | f(fd)?)
}

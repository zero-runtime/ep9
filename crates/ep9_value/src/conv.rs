//! Exact ToInt32 and ToUint32 on a JS number (ECMA-262 §7.1.6, §7.1.7; 06-object-model §4,
//! H36: "ToInt32 and IEEE-754 stay exact").
//!
//! ```text
//! ToInt32(d):  NaN, +-0, +-inf -> 0
//!              t = sign(d) * floor(|d|)        (truncate toward zero)
//!              u = t mod 2^32                  (0 ..= 2^32 - 1)
//!              u >= 2^31 ? u - 2^32 : u
//! ToUint32(d): the same u
//! ```
//!
//! | Range of d | Method |
//! |---|---|
//! | i32::MIN ..= i32::MAX | `d as i32` (truncates toward zero) |
//! | other finite | Shift the 53-bit significand by the exponent; keep the low 32 bits; negate if d < 0 (V8 `DoubleToInt32`) |
//! | NaN, +-inf | 0 (the biased exponent is 0x7FF, so the shift rule gives 0) |

use crate::value::Value;

/// ECMAScript ToInt32 of a number. Exact for every f64.
#[inline]
pub const fn to_int32(d: f64) -> i32 {
    // In range: the cast truncates toward zero, which is the spec rounding. NaN fails both
    // compares, so it takes the slow path.
    if d >= i32::MIN as f64 && d <= i32::MAX as f64 {
        return d as i32;
    }
    to_int32_slow(d)
}

/// ECMAScript ToUint32 of a number. Exact for every f64.
#[inline]
pub const fn to_uint32(d: f64) -> u32 {
    // ToUint32(d) and ToInt32(d) have the same low 32 bits (both are `t mod 2^32`).
    to_int32(d) as u32
}

/// |d| > 2^31 - 1, or NaN, or an infinity. Such a d is a normal number or a non-finite one,
/// never a subnormal, so the significand has its hidden bit.
const fn to_int32_slow(d: f64) -> i32 {
    const SIGNIFICAND_BITS: u32 = 52;
    const EXPONENT_BIAS: i32 = 1023;
    let bits = d.to_bits();
    let biased = ((bits >> SIGNIFICAND_BITS) & 0x7FF) as i32;
    // d = significand * 2^exponent, with the significand as an integer of 53 bits.
    let exponent = biased - EXPONENT_BIAS - SIGNIFICAND_BITS as i32;
    let significand = (bits & ((1u64 << SIGNIFICAND_BITS) - 1)) | (1u64 << SIGNIFICAND_BITS);
    let magnitude = if exponent > 31 {
        // A multiple of 2^32 (also NaN and the infinities: biased 0x7FF gives 972).
        return 0;
    } else if exponent >= 0 {
        // The low 32 bits survive a shift of at most 31; bits shifted out above 2^64 do not
        // matter for `mod 2^32`.
        significand << exponent
    } else if exponent > -64 {
        // Drops the fraction: truncation toward zero of |d|.
        significand >> -exponent
    } else {
        // Not reached: |d| > 2^31 means exponent >= -21. Kept so the function is total.
        0
    };
    let low = magnitude as u32;
    let low = if bits >> 63 == 1 {
        low.wrapping_neg()
    } else {
        low
    };
    low as i32
}

/// `i` as a double. Every int32 is exact in a double, so there is no rounding.
///
/// x86-64: `cvtsi2sd` writes the low half of its register and keeps the upper half, so it waits
/// for the last writer of that register, also when that is a division with nothing to do with
/// `i`. LLVM clears the register first only when it sees such a writer near it in the same
/// function; a handler of the interpreter starts with registers that the handler before it wrote,
/// and LLVM does not know that. So the clear and the conversion are one `asm!` block, which the
/// compiler cannot take apart. It is not for a constant `i` (the block is not folded).
/// Other targets have an instruction that writes the whole register: the plain cast.
#[inline(always)]
pub fn int32_to_double(i: i32) -> f64 {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        let d: f64;
        // SAFETY: `xorps` and `cvtsi2sd` are SSE2, which every x86-64 CPU has. The block reads
        // `i` and writes `d`; it uses no memory, no stack and no flags, and an int32 raises no
        // floating point exception.
        unsafe {
            core::arch::asm!(
                "xorps {d}, {d}",
                "cvtsi2sd {d}, {i:e}",
                d = out(xmm_reg) d,
                i = in(reg) i,
                options(pure, nomem, nostack, preserves_flags),
            );
        }
        d
    }
    #[cfg(not(all(target_arch = "x86_64", not(miri))))]
    {
        f64::from(i)
    }
}

/// `u` as a double, exact: [`int32_to_double`] for a uint32 (x86-64 converts it as an int64).
#[inline(always)]
pub fn uint32_to_double(u: u32) -> f64 {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        let d: f64;
        // SAFETY: as `int32_to_double`.
        unsafe {
            core::arch::asm!(
                "xorps {d}, {d}",
                "cvtsi2sd {d}, {u:r}",
                d = out(xmm_reg) d,
                u = in(reg) u64::from(u),
                options(pure, nomem, nostack, preserves_flags),
            );
        }
        d
    }
    #[cfg(not(all(target_arch = "x86_64", not(miri))))]
    {
        f64::from(u)
    }
}

/// False only if the double with these bits is no int32: the low 22 of the 52 fraction bits of an
/// int32 are 0, and this looks at the low 12. A fraction that a program computes (0.1, 1/3) has a
/// bit there in 4,095 of 4,096 cases, so one test answers in place of a conversion to int32 and back.
///
/// More bits are worse: an integer from 2^32 to 2^44 (a sum in a hash, a product, a time in ms) has
/// bits as good as random in the upper ones of the 22, and a branch on them is predicted wrong up to
/// every second time. The low 12 are 0 for every integer below 2^41. Fewer bits are worse too: with 8,
/// 1 fraction in 256 goes the other way, and that disturbs the prediction of the jumps after it.
#[inline(always)]
pub(crate) const fn may_be_int32(bits: u64) -> bool {
    bits & 0xfff == 0
}

/// The int32 that `d` is, or `None`: also for -0, which is no int32 (`Value::number` boxes the
/// int32 form exactly for `Some`).
///
/// x86-64: the test of the low bits first (`may_be_int32`), then `cvttsd2si` as it is and a
/// compare of bits. The saturating `d as i32` adds a clamp (`maxsd`, `minsd`) and a NaN select.
#[inline(always)]
pub fn double_to_int32(d: f64) -> Option<i32> {
    #[cfg(target_arch = "x86_64")]
    let i = {
        use core::arch::x86_64::{_mm_cvttsd_si32, _mm_set_sd};
        if !may_be_int32(d.to_bits()) {
            return None;
        }
        // SAFETY: `cvttsd2si` and `movsd` are SSE2, which every x86-64 CPU has (the target
        // baseline enables it).
        unsafe { _mm_cvttsd_si32(_mm_set_sd(d)) }
    };
    #[cfg(not(target_arch = "x86_64"))]
    let i = d as i32;
    int32_from_trunc(d, i)
}

/// [`double_to_int32`] from `i`: `d` truncated when that fits in int32, else any int32
/// (`cvttsd2si` gives `i32::MIN`, also for a NaN). The double of `i` has the bits of `d` exactly
/// when `d` is the int32 `i` and not -0: the double of 0 is +0, and no int32 has the bits of a NaN.
///
/// The hint keeps the test a jump. As a conditional move, which LLVM makes of the two short arms of
/// an element load, the value waits for both conversions (about 20 cycles), and with it every
/// operation that uses the value.
#[inline(always)]
pub(crate) fn int32_from_trunc(d: f64, i: i32) -> Option<i32> {
    if int32_to_double(i).to_bits() == d.to_bits() {
        return Some(i);
    }
    core::hint::cold_path();
    None
}

/// The bits of `Value::number(d)`, for code that runs often: x86-64 takes [`double_to_int32`].
#[inline(always)]
pub fn number_bits(d: f64) -> u64 {
    if cfg!(target_arch = "x86_64") {
        match double_to_int32(d) {
            Some(i) => Value::int32(i).to_bits(),
            None => Value::double(d).to_bits(),
        }
    } else {
        Value::number(d).to_bits()
    }
}

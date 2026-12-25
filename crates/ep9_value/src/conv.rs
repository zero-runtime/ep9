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

/// x86-64: the low double of the xmm value `$d` to int32 and back, inside the vector registers. It
/// gives the register with the int32 and the double of it. `$d` is an `f64` or a `__m128d`: what
/// stands in the upper half of the register is converted too, and nothing reads that result.
#[cfg(all(target_arch = "x86_64", not(target_feature = "avx"), not(miri)))]
macro_rules! int32_and_back {
    ($d:expr) => {{
        let (int, back): (core::arch::x86_64::__m128i, f64);
        core::arch::asm!(
            "cvttpd2dq {int}, {d}",
            "cvtdq2pd {back}, {int}",
            d = in(xmm_reg) $d,
            int = out(xmm_reg) int,
            back = lateout(xmm_reg) back,
            options(pure, nomem, nostack),
        );
        (int, back)
    }};
}
#[cfg(all(test, target_arch = "x86_64", not(target_feature = "avx"), not(miri)))]
pub(crate) use int32_and_back;

/// The int32 that `d` is, or `None`: also for -0, which is no int32 (`Value::number` boxes the
/// int32 form exactly for `Some`).
///
/// x86-64: `d` goes to int32 and back inside the vector registers. `cvttpd2dq` and `cvtdq2pd` write
/// all of their register, so they wait for no older value, and nothing goes through a general
/// register but the two words that are compared. Both convert two values. The second one is what
/// an older operation left in the upper half of the register of `d`: nothing reads its result, and
/// its value costs no time. (A `movq` in front to clear it costs 2% on average, 9% in a sum of
/// times.)
///
/// A build with AVX takes the portable form: LLVM does not write an `asm!` block in the VEX form, and
/// the old form costs 100 ns on EPYC 7763 while the upper halves of the ymm registers are in use.
///
/// The low fraction bits of an int32 are 0, but no test of them stands in front of the
/// conversions: it is a jump that depends on the data. Programs with 0.5 beside 0.1 (prices,
/// ratios) or with integers from 2^41 up (times in ns) take it at random and ran up to 36% slower.
#[inline(always)]
pub fn double_to_int32(d: f64) -> Option<i32> {
    #[cfg(all(target_arch = "x86_64", not(target_feature = "avx"), not(miri)))]
    {
        // SAFETY: the two instructions are SSE2, which every x86-64 CPU has. The block reads `d`
        // and writes two registers; it uses no memory and no stack. A double that is no int32 sets
        // status bits of MXCSR (inexact, invalid), so `preserves_flags` is not in the options. No
        // code of ep9 reads them, and the exceptions are masked (Rust runs with the default MXCSR).
        let (int, back) = unsafe { int32_and_back!(d) };
        if back.to_bits() == d.to_bits() {
            core::hint::cold_path();
            // SAFETY: `movd` is SSE2.
            return Some(unsafe { core::arch::x86_64::_mm_cvtsi128_si32(int) });
        }
        None
    }
    #[cfg(not(all(target_arch = "x86_64", not(target_feature = "avx"), not(miri))))]
    int32_from_trunc(d, d as i32)
}

/// [`double_to_int32`] from `i`: `d` truncated when that fits in int32, else any int32
/// (`cvttpd2dq` gives `i32::MIN`, also for a NaN). The double of `i` has the bits of `d` exactly
/// when `d` is the int32 `i` and not -0: the double of 0 is +0, and no int32 has the bits of a NaN.
#[cfg(any(test, miri, target_feature = "avx", not(target_arch = "x86_64")))]
#[inline(always)]
pub(crate) fn int32_from_trunc(d: f64, i: i32) -> Option<i32> {
    (f64::from(i).to_bits() == d.to_bits()).then_some(i)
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

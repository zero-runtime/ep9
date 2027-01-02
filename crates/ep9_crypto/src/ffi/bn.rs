// Ported for ep9 from Node.js src/crypto/crypto_random.cc (v24.22.1).

//! Big numbers and primes.

use std::ffi::c_int;

use super::err::OsslError;
use super::{c, err};
use crate::wiped::Wiped;

owned!(Bn(c::BIGNUM), c::BN_clear_free);
owned!(BnCtx(c::BN_CTX), c::BN_CTX_free);

impl Bn {
    pub(crate) fn zero() -> Option<Bn> {
        // SAFETY: a plain call; the result is ours.
        unsafe { Bn::of(c::BN_new()) }
    }

    /// The number of big-endian bytes.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Bn> {
        // SAFETY: the slice has its length; the result is ours.
        unsafe {
            Bn::of(c::BN_bin2bn(
                bytes.as_ptr(),
                bytes.len(),
                std::ptr::null_mut(),
            ))
        }
    }

    pub(crate) fn from_word(n: u64) -> Option<Bn> {
        Bn::from_bytes(&n.to_be_bytes())
    }
}

/// The count of the bits.
///
/// # Safety
/// `n` is a live number.
pub(crate) unsafe fn bits(n: *const c::BIGNUM) -> usize {
    // SAFETY: the rule of this function.
    unsafe { c::BN_num_bits(n) as usize }
}

/// The big-endian bytes, with zeros in front up to `least` bytes.
///
/// # Safety
/// `n` is null or a live number.
pub(crate) unsafe fn bytes(n: *const c::BIGNUM, least: usize) -> Option<Wiped> {
    if n.is_null() {
        return None;
    }
    // SAFETY: the rule of this function; the buffer has as many bytes as the function writes.
    unsafe {
        let len = (c::BN_num_bytes(n) as usize).max(least);
        let mut out = Wiped::new(len);
        (c::BN_bn2bin_padded(out.as_mut_ptr(), len, n) == 1).then_some(out)
    }
}

/// A prime with `size` bits. `add`, `rem`: it is `rem` (or 1, with `is_safe` 3) modulo `add`. `None`: there is none.
pub fn generate_prime(
    size: u32,
    is_safe: bool,
    add: Option<&[u8]>,
    rem: Option<&[u8]>,
) -> Option<Wiped> {
    let out = Bn::zero()?;
    let add = add.map(Bn::from_bytes);
    let rem = rem.map(Bn::from_bytes);
    let of = |n: &Option<Option<Bn>>| match n {
        Some(Some(n)) => n.ptr().cast_const(),
        _ => std::ptr::null(),
    };
    if let Some(add) = &add {
        let add = add.as_ref()?;
        let rem = match &rem {
            Some(rem) => rem.as_ref()?,
            None => &Bn::from_word(if is_safe { 3 } else { 1 })?,
        };
        if !has_primes(add, rem, is_safe)? {
            return None;
        }
        if !is_safe {
            return prime_in_row(size, add, rem);
        }
    }
    // SAFETY: live numbers, or null where the function takes null.
    let done = unsafe {
        c::BN_generate_prime_ex(
            out.ptr(),
            c_int::try_from(size).ok()?,
            c_int::from(is_safe),
            of(&add),
            of(&rem),
            std::ptr::null_mut(),
        )
    };
    err::clear();
    if done != 1 {
        return None;
    }
    // SAFETY: a live number.
    unsafe { bytes(out.ptr(), (size as usize).div_ceil(8)) }
}

/// Whether the row `rem`, `rem + add`, .. can have primes: with a common factor of the two it has none (and a search has
/// no end). `is_safe`: the same for `(p - 1) / 2`.
fn has_primes(add: &Bn, rem: &Bn, is_safe: bool) -> Option<bool> {
    // SAFETY: live numbers; the context is ours.
    unsafe {
        let ctx = BnCtx::of(c::BN_CTX_new())?;
        let g = Bn::zero()?;
        let has_factor = |a: *const c::BIGNUM, b: *const c::BIGNUM| {
            let done = c::BN_gcd(g.ptr(), a, b, ctx.ptr()) == 1;
            done.then(|| c::BN_is_one(g.ptr()) != 1)
        };
        if has_factor(add.ptr(), rem.ptr())? {
            return Some(false);
        }
        if !is_safe || c::BN_is_odd(add.ptr()) == 1 {
            return Some(true);
        }
        let (half_add, half_rem) = (Bn::zero()?, Bn::zero()?);
        let done = c::BN_rshift1(half_add.ptr(), add.ptr()) == 1
            && c::BN_rshift1(half_rem.ptr(), rem.ptr()) == 1;
        done.then_some(())?;
        has_factor(half_add.ptr(), half_rem.ptr()).map(|has| !has)
    }
}

/// So many starts a search has: a short row can have no prime with the right count of bits.
const STARTS: u32 = 10_000;

/// A prime with `size` bits that is `rem` modulo `add` (OpenSSL: `probable_prime_dh`). The search of aws-lc leaves out
/// each number that is 1 modulo a small prime, also for a prime that is not safe: for 7 modulo 30 it has no end.
fn prime_in_row(size: u32, add: &Bn, rem: &Bn) -> Option<Wiped> {
    let bit_count = c_int::try_from(size).ok()?;
    // SAFETY: live numbers; the context is ours.
    let out = unsafe {
        let ctx = BnCtx::of(c::BN_CTX_new())?;
        let (n, t) = (Bn::zero()?, Bn::zero()?);
        let mut starts = 0;
        'start: loop {
            starts += 1;
            if starts > STARTS {
                err::clear();
                return None;
            }
            let (top, bottom) = (c::BN_RAND_TOP_ONE, c::BN_RAND_BOTTOM_ODD);
            let done = c::BN_rand(n.ptr(), bit_count, top, bottom) == 1
                && c::BN_nnmod(t.ptr(), n.ptr(), add.ptr(), ctx.ptr()) == 1
                && c::BN_sub(n.ptr(), n.ptr(), t.ptr()) == 1
                && c::BN_add(n.ptr(), n.ptr(), rem.ptr()) == 1;
            done.then_some(())?;
            loop {
                let len = bits(n.ptr());
                if len > size as usize {
                    continue 'start;
                }
                if len == size as usize {
                    let none = std::ptr::null_mut();
                    match c::BN_is_prime_fasttest_ex(n.ptr(), 0, ctx.ptr(), 1, none) {
                        1 => break 'start n,
                        0 => {}
                        _ => return None,
                    }
                }
                (c::BN_add(n.ptr(), n.ptr(), add.ptr()) == 1).then_some(())?;
            }
        }
    };
    err::clear();
    // SAFETY: a live number.
    unsafe { bytes(out.ptr(), (size as usize).div_ceil(8)) }
}

/// What node asks of `add` and `rem` before it makes a prime.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PrimeProblem {
    /// `options.add` has more bits than the prime.
    AddTooLarge,
    /// `options.rem` is not below `options.add`.
    RemTooLarge,
}

/// node's checks of `RandomPrimeTraits::AdditionalConfig`.
pub fn check_prime_options(
    size: u32,
    add: Option<&[u8]>,
    rem: Option<&[u8]>,
) -> Result<(), PrimeProblem> {
    let trim = |b: &[u8]| -> Vec<u8> { b.iter().copied().skip_while(|b| *b == 0).collect() };
    let Some(add) = add.map(trim) else {
        return Ok(());
    };
    let bits = match add.first() {
        Some(first) => 8 * add.len() - first.leading_zeros() as usize,
        None => 0,
    };
    if bits > size as usize {
        return Err(PrimeProblem::AddTooLarge);
    }
    match rem.map(trim) {
        Some(rem) if (rem.len(), &rem) >= (add.len(), &add) => Err(PrimeProblem::RemTooLarge),
        _ => Ok(()),
    }
}

/// The error for a number with more bits than the library takes (2^29).
pub fn check_length(bytes: &[u8]) -> Result<(), OsslError> {
    let len = bytes.len() - bytes.iter().take_while(|b| **b == 0).count();
    match len < 1 << 26 {
        true => Ok(()),
        false => Err(OsslError::made(c::ERR_LIB_BN, c::BN_R_BIGNUM_TOO_LONG)),
    }
}

/// Whether the number of big-endian bytes is a prime, after `checks` rounds (0: as many as its size needs).
pub fn is_prime(bytes: &[u8], checks: u32) -> Option<bool> {
    let n = Bn::from_bytes(bytes)?;
    // SAFETY: live numbers; the context is ours.
    let answer = unsafe {
        let ctx = BnCtx::of(c::BN_CTX_new())?;
        c::BN_is_prime_ex(
            n.ptr(),
            c_int::try_from(checks).ok()?,
            ctx.ptr(),
            std::ptr::null_mut(),
        )
    };
    err::clear();
    match answer {
        1 => Some(true),
        0 => Some(false),
        _ => None,
    }
}

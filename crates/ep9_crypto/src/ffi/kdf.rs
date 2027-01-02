//! scrypt.

use super::err::OsslError;
use super::{c, err};

/// Why scrypt does not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScryptProblem {
    /// node: `ERR_CRYPTO_INVALID_SCRYPT_PARAMS` with this text.
    Params(String),
}

/// node's check before the work: the function of C with no output.
pub fn scrypt_check(n: u64, r: u32, p: u32, max_memory: u64) -> Result<(), ScryptProblem> {
    err::clear();
    let bad = |reason: i32| {
        let text = OsslError::made(c::ERR_LIB_EVP, reason).message;
        Err(ScryptProblem::Params(format!(
            "Invalid scrypt params: {text}"
        )))
    };
    if n < 2 || !n.is_power_of_two() || r == 0 || p == 0 {
        return bad(c::EVP_R_INVALID_PARAMETERS);
    }
    // (RFC 7914: p * r below 2 ** 30, and N below 2 ** (16 r))
    if u64::from(p) * u64::from(r) >= 1 << 30 || (16 * u64::from(r) < 64 && n >> (16 * r) != 0) {
        return bad(c::EVP_R_INVALID_PARAMETERS);
    }
    let blocks = 128u128 * u128::from(r);
    let all = blocks * u128::from(p) + blocks * (u128::from(n) + 2);
    if all > u128::from(max_memory) {
        return bad(c::EVP_R_MEMORY_LIMIT_EXCEEDED);
    }
    Ok(())
}

/// scrypt: `out` gets its length of bytes.
pub fn scrypt(
    password: &[u8],
    salt: &[u8],
    (n, r, p): (u64, u32, u32),
    max_memory: u64,
    out: &mut [u8],
) -> Result<(), OsslError> {
    err::clear();
    // SAFETY: each slice goes with its length.
    let done = unsafe {
        c::EVP_PBE_scrypt(
            password.as_ptr().cast(),
            password.len(),
            salt.as_ptr(),
            salt.len(),
            n,
            u64::from(r),
            u64::from(p),
            usize::try_from(max_memory).unwrap_or(usize::MAX),
            out.as_mut_ptr(),
            out.len(),
        )
    };
    match done {
        1 => Ok(()),
        _ => Err(OsslError::peeked("Scrypt failed")),
    }
}

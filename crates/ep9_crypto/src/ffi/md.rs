//! The hash functions of aws-lc, for the functions of C that want one, and its block functions of MD5 and, for aarch64, SHA-512. The
//! sums themselves are in `digest.rs`.

use std::mem::MaybeUninit;

use super::c;
use crate::digest::Alg;

impl Alg {
    /// The function with the table `md` of aws-lc.
    pub(crate) fn of_evp(md: *const c::EVP_MD) -> Option<Alg> {
        (0..)
            .map_while(Alg::of_id)
            .find(|alg| !md.is_null() && alg.evp() == md)
    }

    /// The same function of aws-lc. Null for those that it has not.
    pub(crate) fn evp(self) -> *const c::EVP_MD {
        // SAFETY: plain calls that give a fixed table.
        unsafe {
            match self {
                Alg::Md5 => c::EVP_md5(),
                Alg::Sha1 => c::EVP_sha1(),
                Alg::Sha256 => c::EVP_sha256(),
                Alg::Sha224 => c::EVP_sha224(),
                Alg::Sha512 => c::EVP_sha512(),
                Alg::Sha384 => c::EVP_sha384(),
                Alg::Sha512_224 => c::EVP_sha512_224(),
                Alg::Sha512_256 => c::EVP_sha512_256(),
                Alg::Sha3_224 => c::EVP_sha3_224(),
                Alg::Sha3_256 => c::EVP_sha3_256(),
                Alg::Sha3_384 => c::EVP_sha3_384(),
                Alg::Sha3_512 => c::EVP_sha3_512(),
                Alg::Shake128 => c::EVP_shake128(),
                Alg::Shake256 => c::EVP_shake256(),
                Alg::Ripemd160 => c::EVP_ripemd160(),
                Alg::Md4 => c::EVP_md4(),
                Alg::Md5Sha1 => c::EVP_md5_sha1(),
                Alg::Blake2b512
                | Alg::Blake2s256
                | Alg::Sm3
                | Alg::Sha256_192
                | Alg::Keccak224
                | Alg::Keccak256
                | Alg::Keccak384
                | Alg::Keccak512 => std::ptr::null(),
            }
        }
    }
}

/// The compression function of MD5 over each block: assembly that is a third faster than what a compiler makes of it.
pub(crate) fn md5_blocks(state: &mut [u32; 4], blocks: &[[u8; 64]]) {
    let mut ctx = MaybeUninit::<c::MD5_CTX>::uninit();
    let at = ctx.as_mut_ptr();
    // SAFETY: the function reads the state, the count of bytes and `num`, which are written here. `num` is 0 and the input
    // is whole blocks, so it never reads `data`, and the blocks go through the compression function and nowhere else.
    unsafe {
        (*at).h = *state;
        ((*at).Nl, (*at).Nh, (*at).num) = (0, 0, 0);
        c::MD5_Update(at, blocks.as_ptr().cast(), size_of_val(blocks));
        *state = (*at).h;
    }
}

/// The compression function of SHA-512 over each block.
#[cfg(target_arch = "aarch64")]
pub(crate) fn sha512_blocks(state: &mut [u64; 8], blocks: &[[u8; 128]]) {
    let mut ctx = MaybeUninit::<c::SHA512_CTX>::uninit();
    let at = ctx.as_mut_ptr();
    // SAFETY: as above, with `p` for `data`.
    unsafe {
        (*at).h = *state;
        ((*at).Nl, (*at).Nh, (*at).num) = (0, 0, 0);
        (*at).md_len = 64;
        c::SHA512_Update(at, blocks.as_ptr().cast(), size_of_val(blocks));
        *state = (*at).h;
    }
}

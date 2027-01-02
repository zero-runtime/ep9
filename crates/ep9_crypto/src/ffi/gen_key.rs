//! New keys.

use std::ffi::c_int;
use std::ptr::{null, null_mut};

use super::bn::{Bn, BnCtx};
use super::dh::Group;
use super::err::OsslError;
use super::pkey::{Evp, Pkey, Rsa};
use super::{c, err};
use crate::digest::Alg;
use crate::ec::Ecdh;
use crate::key::{Curve, KeyData, KeyType, Pss};
use std::sync::Arc;

owned!(Dsa(c::DSA), c::DSA_free);

fn failed() -> OsslError {
    OsslError::first("Key generation job failed")
}

/// A DSA key. aws-lc makes the parameters for a divisor of 160, 224 or 256 bits by the hash function that it gets.
fn dsa(bits: u32, divisor_bits: Option<u32>) -> Option<Pkey> {
    // SAFETY: live objects, which are ours; `assign` owns the key when it gives 1.
    unsafe {
        let none = std::ptr::null_mut();
        let params = Evp::of({
            let ctx = super::sign::Ctx::of(c::EVP_PKEY_CTX_new_id(c::EVP_PKEY_DSA, none))?;
            let mut out: *mut c::EVP_PKEY = std::ptr::null_mut();
            let md = match divisor_bits {
                Some(160) => Alg::Sha1.evp(),
                Some(224) => Alg::Sha224.evp(),
                _ => Alg::Sha256.evp(),
            };
            let is_ready = c::EVP_PKEY_paramgen_init(ctx.ptr()) == 1
                && c::EVP_PKEY_CTX_set_dsa_paramgen_bits(ctx.ptr(), c_int::try_from(bits).ok()?)
                    == 1
                && divisor_bits.is_none_or(|q| {
                    c::EVP_PKEY_CTX_set_dsa_paramgen_q_bits(ctx.ptr(), q as c_int) == 1
                        && c::EVP_PKEY_CTX_set_dsa_paramgen_md(ctx.ptr(), md) == 1
                })
                && c::EVP_PKEY_paramgen(ctx.ptr(), &raw mut out) == 1;
            if !is_ready {
                return None;
            }
            out
        })?;
        let key = c::EVP_PKEY_get0_DSA(params.ptr());
        (c::DSA_generate_key(key) == 1).then_some(())?;
        Pkey::of_evp(params)
    }
}

/// The sizes of a modulus that aws-lc makes: the multiples of this one. It rounds others down without a word.
const LIBRARY_STEP: u32 = 128;

/// An RSA key whose modulus has just `size` bits, for a size that aws-lc does not make.
fn rsa_of_any_size(size: u32, exponent: u32) -> Option<Pkey> {
    let e = Bn::from_word(u64::from(exponent))?;
    // SAFETY: live numbers, which are ours; the context too.
    let parts = unsafe {
        let ctx = BnCtx::of(c::BN_CTX_new())?;
        // (the 2 highest bits of each prime are 1, so the product has all its bits)
        let prime = |size: u32| loop {
            let (p, less, g) = (Bn::zero()?, Bn::zero()?, Bn::zero()?);
            let bit_count = c_int::try_from(size).ok()?;
            let done = c::BN_generate_prime_ex(p.ptr(), bit_count, 0, null(), null(), null_mut())
                == 1
                && c::BN_sub(less.ptr(), p.ptr(), c::BN_value_one()) == 1
                && c::BN_gcd(g.ptr(), less.ptr(), e.ptr(), ctx.ptr()) == 1;
            done.then_some(())?;
            if c::BN_is_one(g.ptr()) == 1 {
                break Some((p, less));
            }
        };
        let (mut p, mut q) = (prime(size.div_ceil(2))?, prime(size / 2)?);
        while c::BN_cmp(p.0.ptr(), q.0.ptr()) == 0 {
            q = prime(size / 2)?;
        }
        if c::BN_cmp(p.0.ptr(), q.0.ptr()) < 0 {
            std::mem::swap(&mut p, &mut q);
        }
        let ((p, less_p), (q, less_q)) = (p, q);
        let (n, phi) = (Bn::zero()?, Bn::zero()?);
        let (d, dp, dq, qi) = (Bn::zero()?, Bn::zero()?, Bn::zero()?, Bn::zero()?);
        let done = c::BN_mul(n.ptr(), p.ptr(), q.ptr(), ctx.ptr()) == 1
            && c::BN_mul(phi.ptr(), less_p.ptr(), less_q.ptr(), ctx.ptr()) == 1
            && !c::BN_mod_inverse(d.ptr(), e.ptr(), phi.ptr(), ctx.ptr()).is_null()
            && c::BN_nnmod(dp.ptr(), d.ptr(), less_p.ptr(), ctx.ptr()) == 1
            && c::BN_nnmod(dq.ptr(), d.ptr(), less_q.ptr(), ctx.ptr()) == 1
            && !c::BN_mod_inverse(qi.ptr(), q.ptr(), p.ptr(), ctx.ptr()).is_null();
        done.then_some(())?;
        let of = |n: &Bn| super::bn::bytes(n.ptr(), 0);
        [
            of(&n)?,
            of(&e)?,
            of(&d)?,
            of(&p)?,
            of(&q)?,
            of(&dp)?,
            of(&dq)?,
            of(&qi)?,
        ]
    };
    let [n, e, d, p, q, dp, dq, qi] = &parts;
    Pkey::new_rsa([n, e], Some([d, p, q, dp, dq, qi]))
}

fn rsa(bits: u32, exponent: u32) -> Option<Pkey> {
    if !bits.is_multiple_of(LIBRARY_STEP) && bits > 256 {
        return rsa_of_any_size(bits, exponent);
    }
    let e = Bn::from_word(u64::from(exponent))?;
    // SAFETY: live objects, which are ours; `set1` counts the key once more.
    unsafe {
        let rsa = Rsa::of(c::RSA_new())?;
        let bits = c_int::try_from(bits).ok()?;
        if c::RSA_generate_key_ex(rsa.ptr(), bits, e.ptr(), std::ptr::null_mut()) != 1 {
            return None;
        }
        let p = Evp::of(c::EVP_PKEY_new())?;
        (c::EVP_PKEY_set1_RSA(p.ptr(), rsa.ptr()) == 1).then_some(p)
    }
    .and_then(Pkey::of_evp)
}

/// A key of a kind with no parameters.
fn plain(kind: KeyType) -> Option<Pkey> {
    if let Some(len) = kind.seed_len() {
        let mut seed = crate::wiped::Wiped::new(len);
        if !random(&mut seed) {
            return None;
        }
        return Pkey::from_seed(kind, &seed);
    }
    let mut out: *mut c::EVP_PKEY = std::ptr::null_mut();
    // SAFETY: live objects, which are ours.
    unsafe {
        let none = std::ptr::null_mut();
        let ctx = super::sign::Ctx::of(c::EVP_PKEY_CTX_new_id(kind.nid(), none))?;
        let done = c::EVP_PKEY_keygen_init(ctx.ptr()) == 1
            && c::EVP_PKEY_keygen(ctx.ptr(), &raw mut out) == 1;
        Evp::of(out).filter(|_| done)
    }
    .and_then(Pkey::of_evp)
}

/// Random bytes of the library. Returns `false` if the CSPRNG fails.
#[must_use]
pub fn random(out: &mut [u8]) -> bool {
    if out.is_empty() {
        return true;
    }
    // SAFETY: the slice is non-empty and goes with its length.
    unsafe { c::RAND_bytes(out.as_mut_ptr(), out.len()) == 1 }
}

/// What to make.
#[derive(Clone, Debug)]
pub enum NewKey {
    Rsa {
        bits: u32,
        exponent: u32,
    },
    RsaPss {
        bits: u32,
        exponent: u32,
        limits: Option<Pss>,
    },
    Dsa {
        bits: u32,
        divisor_bits: Option<u32>,
    },
    Ec(Curve),
    /// A group by its name.
    DhGroup(String),
    /// The prime and the generator.
    DhPrime(Vec<u8>, u32),
    /// The size of a new prime and the generator.
    DhSize(u32, u32),
    /// Ed25519, X25519, ML-KEM, ML-DSA.
    Plain(KeyType),
}

/// A new private key. Its public key is [`KeyData::public`].
pub fn generate(what: &NewKey) -> Result<Arc<KeyData>, OsslError> {
    err::clear();
    if let NewKey::Rsa { exponent, .. } | NewKey::RsaPss { exponent, .. } = what
        && (exponent % 2 == 0 || *exponent == 1)
    {
        // (the library looks for a key that does not exist, with no end)
        return Err(OsslError::made(c::ERR_LIB_RSA, c::RSA_R_BAD_E_VALUE));
    }
    let pkey = match what {
        NewKey::Rsa { bits, exponent } => rsa(*bits, *exponent),
        NewKey::RsaPss {
            bits,
            exponent,
            limits,
        } => rsa(*bits, *exponent).map(|key| key.with_pss(*limits)),
        NewKey::Dsa { bits, divisor_bits } => dsa(*bits, *divisor_bits),
        NewKey::Ec(curve) => {
            Ecdh::new(*curve).and_then(|mut pair| pair.generate().then(|| pair.to_pkey())?)
        }
        NewKey::DhGroup(name) => Group::named(name).and_then(dh_pair),
        NewKey::DhPrime(prime, g) => Group::new(prime, &g.to_be_bytes()).and_then(dh_pair),
        NewKey::DhSize(bits, g) => Group::generate(*bits, *g).and_then(dh_pair),
        NewKey::Plain(kind) => plain(*kind),
    };
    match pkey {
        Some(pkey) => {
            err::clear();
            Ok(KeyData::of(pkey, true))
        }
        None => Err(failed()),
    }
}

fn dh_pair(mut group: Group) -> Option<Pkey> {
    group.generate_keys()?;
    group.into_pkey()
}

// Ported for ep9 from Node.js src/crypto/crypto_sig.cc (v24.22.1).

//! Signatures, and a secret of 2 keys.

use std::ffi::c_int;

use super::err::OsslError;
use super::pkey::Pkey;
use super::{c, err};
use crate::der;
use crate::digest::{Alg, Sum};
use crate::key::{KeyData, KeyType, Pss};
use crate::wiped::Wiped;

owned!(Ctx(c::EVP_PKEY_CTX), c::EVP_PKEY_CTX_free);
owned!(MdCtx(c::EVP_MD_CTX), c::EVP_MD_CTX_free);

/// `constants.RSA_PKCS1_PADDING`.
pub const PKCS1: i32 = c::RSA_PKCS1_PADDING;
/// `constants.RSA_PKCS1_PSS_PADDING`.
pub const PSS: i32 = c::RSA_PKCS1_PSS_PADDING;

/// How a signature is made.
#[derive(Clone, Copy, Default)]
pub struct How<'a> {
    /// `None`: the algorithm has its own (Ed25519, ML-DSA), or it is the one of the key (`KeyData::default_hash`).
    pub alg: Option<Alg>,
    /// RSA: the padding. `None`: PSS for an RSA-PSS key, else PKCS1.
    pub padding: Option<i32>,
    /// RSA with PSS: the length of the salt; -1 is the length of the digest, -2 the longest (or any, to verify).
    pub salt: Option<i32>,
    /// ML-DSA, Ed25519ctx.
    pub context: &'a [u8],
}

/// Why there is no signature.
#[derive(Clone, Debug)]
pub enum SignProblem {
    /// The first step failed: node's text is "EVP_SignFinal_ex failed" or "Signing failed".
    Ossl(OsslError),
    /// The key takes no context.
    Context,
}

impl KeyData {
    /// The padding of a signature with this key when nothing says another.
    pub fn default_padding(&self) -> i32 {
        match self.key_type() {
            Some(KeyType::RsaPss) => PSS,
            _ => PKCS1,
        }
    }

    /// The hash function of a signature with this key when nothing says another (OpenSSL's answer). `None`: the
    /// algorithm has its own.
    fn default_hash(&self) -> Option<Alg> {
        let pkey = self.pkey()?;
        match pkey.kind() {
            KeyType::RsaPss => Some(pkey.pss().map_or(Alg::Sha256, |pss| pss.hash)),
            KeyType::Rsa | KeyType::Ec | KeyType::Dsa => Some(Alg::Sha256),
            _ => None,
        }
    }

    /// The bytes of each of the 2 numbers of a DSA or ECDSA signature.
    pub fn signature_part(&self) -> Option<usize> {
        let pkey = self.pkey()?;
        match pkey.kind() {
            KeyType::Dsa => pkey.divisor_bits().map(|bits| bits.div_ceil(8)),
            KeyType::Ec => pkey.curve().map(|curve| curve.bytes()),
            _ => None,
        }
    }

    /// The signature with one function and no hash before it.
    pub fn is_one_shot(&self) -> bool {
        self.key_type()
            .is_some_and(|kind| kind == KeyType::Ed25519 || kind.is_ml_dsa())
    }

    pub fn takes_context(&self) -> bool {
        self.is_one_shot()
    }
}

/// A DER signature of DSA or ECDSA as `r || s`.
pub fn to_p1363(signature: &[u8], key: &KeyData) -> Option<Vec<u8>> {
    der::to_p1363(signature, key.signature_part()?)
}

/// `r || s` as a DER signature. `None`: it has another length.
pub fn from_p1363(signature: &[u8], key: &KeyData) -> Option<Vec<u8>> {
    der::from_p1363(signature, key.signature_part()?)
}

/// An error with OpenSSL's words, for the checks of an RSA-PSS key that aws-lc does not have.
pub(super) fn limit(reason: &str) -> OsslError {
    let code = reason.replace(' ', "_").to_ascii_uppercase();
    OsslError {
        code: format!("ERR_OSSL_{code}").into(),
        message: format!("error:1C800000:Provider routines::{reason}"),
        library: "Provider routines",
        reason: reason.into(),
        function: "",
        stack: Vec::new(),
    }
}

/// The padding, the salt and the hash function of the mask for an RSA key.
fn rsa_way(pkey: &Pkey, how: &How<'_>) -> Result<(i32, Option<i32>, Option<Alg>), OsslError> {
    if pkey.kind() != KeyType::RsaPss {
        return Ok((how.padding.unwrap_or(PKCS1), how.salt, None));
    }
    let padding = how.padding.unwrap_or(PSS);
    if padding != PSS {
        return Err(limit("illegal or unsupported padding mode"));
    }
    let Some(Pss { hash, mgf1, salt }) = pkey.pss() else {
        return Ok((padding, how.salt, None));
    };
    if how.alg.is_some_and(|alg| alg != hash) {
        return Err(limit("digest not allowed"));
    }
    let least = i32::try_from(salt).unwrap_or(i32::MAX);
    let asked = match how.salt {
        None => least,
        Some(-1) if (hash.size() as i32) < least => return Err(limit("pss saltlen too small")),
        Some(n) if n >= 0 && n < least => return Err(limit("pss saltlen too small")),
        Some(n) => n,
    };
    Ok((padding, Some(asked), Some(mgf1)))
}

/// Sets what a signature needs on a context that was started. False: the error is in the queue.
///
/// # Safety
/// `ctx` is a live context after its init function.
unsafe fn set_up(
    ctx: *mut c::EVP_PKEY_CTX,
    pkey: &Pkey,
    how: &How<'_>,
    alg: Option<Alg>,
) -> Result<bool, OsslError> {
    // SAFETY: the rule of this function; the numbers go by value, the hash functions are tables of the library.
    unsafe {
        if pkey.kind().is_rsa() {
            let (padding, salt, mgf1) = rsa_way(pkey, how)?;
            if c::EVP_PKEY_CTX_set_rsa_padding(ctx, padding) != 1 {
                return Ok(false);
            }
            if padding == PSS
                && salt.is_some_and(|salt| c::EVP_PKEY_CTX_set_rsa_pss_saltlen(ctx, salt) != 1)
            {
                return Ok(false);
            }
            let is_mask_set =
                mgf1.is_none_or(|alg| c::EVP_PKEY_CTX_set_rsa_mgf1_md(ctx, alg.evp()) == 1);
            if !is_mask_set {
                return Ok(false);
            }
        }
        Ok(match alg {
            Some(alg) => {
                !alg.evp().is_null() && c::EVP_PKEY_CTX_set_signature_md(ctx, alg.evp()) == 1
            }
            None => true,
        })
    }
}

/// RSA with PKCS1 and a hash function that aws-lc does not sign with: the DigestInfo as bytes.
fn digest_info(pkey: &Pkey, how: &How<'_>, alg: Alg, digest: &[u8]) -> Option<Vec<u8>> {
    let is_pkcs1 = pkey.kind() == KeyType::Rsa && how.padding.unwrap_or(PKCS1) == PKCS1;
    let oid: &[u8] = match alg {
        Alg::Ripemd160 => &[0x2b, 0x24, 3, 2, 1],
        Alg::Md4 => &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 2, 4],
        Alg::Sha512_224 => &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 5],
        // (the one of OpenSSL: the right one ends with 0x83, 0x11)
        Alg::Sm3 => &[0x2a, 0x81, 0x1c, 0xcf, 0x55, 1, 0x83, 0x78],
        _ => return None,
    };
    if !is_pkcs1 {
        return None;
    }
    let id = der::value(
        der::SEQUENCE,
        &[&der::value(der::OID, &[oid]), &[der::NULL, 0]],
    );
    let digest = der::value(der::OCTETS, &[digest]);
    Some(der::value(der::SEQUENCE, &[&id, &digest]))
}

/// The salt of a signature with an RSA-PSS key for which nothing says a padding or a salt: as long as the digest, or the
/// longest if that is too long (OpenSSL: `RSA_PSS_SALTLEN_AUTO_DIGEST_MAX`).
fn own_salt(pkey: &Pkey, how: &How<'_>, size: usize) -> Option<i32> {
    let is_free = pkey.kind() == KeyType::RsaPss && pkey.pss().is_none() && how.padding.is_none();
    if !is_free || how.salt.is_some() {
        return how.salt;
    }
    let most = pkey
        .bits()
        .saturating_sub(1)
        .div_ceil(8)
        .checked_sub(size + 2)?;
    i32::try_from(size.min(most)).ok()
}

/// Whether the library hears the name of the hash function. It has a list of names, which is shorter than OpenSSL's for a
/// curve (all with a fixed length) and for DSA; without a name it takes the digest as it is.
fn is_named(pkey: &Pkey, alg: Alg) -> bool {
    match pkey.kind() {
        KeyType::Ec => alg.is_xof(),
        KeyType::Dsa => !matches!(alg, Alg::Sha512_224 | Alg::Sha512_256),
        _ => true,
    }
}

/// The signature of a digest that is there already.
pub fn sign_digest(key: &KeyData, how: &How<'_>, digest: &[u8]) -> Result<Vec<u8>, OsslError> {
    err::clear();
    let text = "Signing failed";
    let Some(pkey) = key.pkey() else {
        return Err(OsslError::plain(text));
    };
    let info = how.alg.and_then(|alg| digest_info(pkey, how, alg, digest));
    let (alg, digest) = match &info {
        Some(info) => (None, info.as_slice()),
        None => (how.alg.filter(|alg| is_named(pkey, *alg)), digest),
    };
    let how = &How {
        salt: own_salt(pkey, how, digest.len()),
        ..*how
    };
    // SAFETY: live objects; the first call gives the length, the second writes at most that many bytes.
    unsafe {
        let ctx = Ctx::of(c::EVP_PKEY_CTX_new(pkey.ptr(), std::ptr::null_mut()))
            .ok_or_else(|| OsslError::first(text))?;
        let p = ctx.ptr();
        if c::EVP_PKEY_sign_init(p) != 1 || !set_up(p, pkey, how, alg)? {
            return Err(OsslError::first(text));
        }
        let mut len = pkey.size();
        let mut out = vec![0u8; len];
        let done = c::EVP_PKEY_sign(
            p,
            out.as_mut_ptr(),
            &raw mut len,
            digest.as_ptr(),
            digest.len(),
        );
        if done != 1 {
            return Err(OsslError::first(text));
        }
        out.truncate(len);
        Ok(out)
    }
}

/// Whether the signature of a digest is right. `Err`: the question makes no sense for this key.
pub fn verify_digest(
    key: &KeyData,
    how: &How<'_>,
    digest: &[u8],
    signature: &[u8],
) -> Result<bool, OsslError> {
    err::clear();
    let text = "Verification failed";
    let Some(pkey) = key.pkey() else {
        return Err(OsslError::plain(text));
    };
    let info = how.alg.and_then(|alg| digest_info(pkey, how, alg, digest));
    let (alg, digest) = match &info {
        Some(info) => (None, info.as_slice()),
        None => (how.alg.filter(|alg| is_named(pkey, *alg)), digest),
    };
    // SAFETY: live objects; each slice goes with its length.
    unsafe {
        let ctx = Ctx::of(c::EVP_PKEY_CTX_new(pkey.ptr(), std::ptr::null_mut()))
            .ok_or_else(|| OsslError::first(text))?;
        let p = ctx.ptr();
        if c::EVP_PKEY_verify_init(p) != 1 || !set_up(p, pkey, how, alg)? {
            return Err(OsslError::first(text));
        }
        let (sig, sig_len) = (signature.as_ptr(), signature.len());
        let done = c::EVP_PKEY_verify(p, sig, sig_len, digest.as_ptr(), digest.len());
        err::clear();
        Ok(done == 1)
    }
}

/// The digest of the parts.
fn digest_of(alg: Alg, data: &[u8]) -> ([u8; crate::digest::MAX_DIGEST], usize) {
    let mut sum = Sum::new(alg);
    sum.update(data);
    sum.finish()
}

/// The hash function for an algorithm that has its own: the library refuses each one. A null pointer, for a name that it
/// does not know, would be taken as no name.
fn refused_md(alg: Alg) -> *const c::EVP_MD {
    match alg.evp() {
        // SAFETY: a plain call that gives a fixed table.
        md if md.is_null() => unsafe { c::EVP_sha256() },
        md => md,
    }
}

/// The raw halves of an Ed25519 key for the functions with a context: seed and public key.
fn ed25519_pair(pkey: &Pkey) -> Option<Wiped> {
    let (seed, public) = (pkey.raw_private()?, pkey.raw_public()?);
    let mut out = Wiped::new(seed.len() + public.len());
    for (to, from) in out.iter_mut().zip(seed.iter().chain(&public)) {
        *to = *from;
    }
    Some(out)
}

/// `crypto.sign`: the signature of the data.
pub fn sign(key: &KeyData, how: &How<'_>, data: &[u8]) -> Result<Vec<u8>, SignProblem> {
    if !how.context.is_empty() && !key.takes_context() {
        return Err(SignProblem::Context);
    }
    if let Some(alg) = how.alg.or_else(|| key.default_hash())
        && !key.is_one_shot()
    {
        let how = &How {
            alg: Some(alg),
            ..*how
        };
        let (digest, size) = digest_of(alg, data);
        return sign_digest(key, how, digest.get(..size).unwrap_or_default())
            .map_err(SignProblem::Ossl);
    }
    err::clear();
    let text = "Signing failed";
    let fail = || SignProblem::Ossl(OsslError::first(text));
    let Some(pkey) = key.pkey() else {
        return Err(fail());
    };
    if pkey.kind() == KeyType::Ed25519 && !how.context.is_empty() && how.alg.is_none() {
        let pair = ed25519_pair(pkey).ok_or_else(fail)?;
        let mut out = vec![0u8; 64];
        // SAFETY: the signature has 64 bytes and the pair 64; the other slices go with their lengths.
        let done = unsafe {
            c::ED25519ctx_sign(
                out.as_mut_ptr(),
                data.as_ptr(),
                data.len(),
                pair.as_ptr(),
                how.context.as_ptr(),
                how.context.len(),
            )
        };
        return (done == 1).then_some(out).ok_or_else(fail);
    }
    // SAFETY: live objects; the context of the key belongs to the context of the sum; the second call writes at most
    // the length that the first gave.
    unsafe {
        let ctx = MdCtx::of(c::EVP_MD_CTX_new()).ok_or_else(fail)?;
        let mut of_key = std::ptr::null_mut();
        let md = how.alg.map_or(std::ptr::null(), refused_md);
        let none = std::ptr::null_mut();
        if c::EVP_DigestSignInit(ctx.ptr(), &raw mut of_key, md, none, pkey.ptr()) != 1
            || !set_up(of_key, pkey, how, None).map_err(SignProblem::Ossl)?
            || !set_context(of_key, how.context)
        {
            return Err(fail());
        }
        let mut len = 0usize;
        let (from, from_len) = (data.as_ptr(), data.len());
        if c::EVP_DigestSign(ctx.ptr(), none.cast(), &raw mut len, from, from_len) != 1 {
            return Err(fail());
        }
        let mut out = vec![0u8; len];
        if c::EVP_DigestSign(ctx.ptr(), out.as_mut_ptr(), &raw mut len, from, from_len) != 1 {
            return Err(fail());
        }
        out.truncate(len);
        Ok(out)
    }
}

/// # Safety
/// `ctx` is a live context after its init function.
unsafe fn set_context(ctx: *mut c::EVP_PKEY_CTX, context: &[u8]) -> bool {
    // SAFETY: the rule of this function; the library copies the bytes.
    context.is_empty()
        || unsafe {
            c::EVP_PKEY_CTX_set_signature_context(ctx, context.as_ptr(), context.len()) == 1
        }
}

/// `crypto.verify`: whether the signature of the data is right.
pub fn verify(
    key: &KeyData,
    how: &How<'_>,
    data: &[u8],
    signature: &[u8],
) -> Result<bool, SignProblem> {
    if !how.context.is_empty() && !key.takes_context() {
        return Err(SignProblem::Context);
    }
    if let Some(alg) = how.alg.or_else(|| key.default_hash())
        && !key.is_one_shot()
    {
        let how = &How {
            alg: Some(alg),
            ..*how
        };
        let (digest, size) = digest_of(alg, data);
        let digest = digest.get(..size).unwrap_or_default();
        return verify_digest(key, how, digest, signature).map_err(SignProblem::Ossl);
    }
    err::clear();
    let text = "Verification failed";
    let fail = || SignProblem::Ossl(OsslError::first(text));
    let Some(pkey) = key.pkey() else {
        return Err(fail());
    };
    if pkey.kind() == KeyType::Ed25519 && how.alg.is_none() {
        let public = pkey.raw_public().ok_or_else(fail)?;
        if signature.len() != 64
            || is_small_order(&public)
            || is_small_order(signature.get(..32).unwrap_or_default())
        {
            return Ok(false);
        }
        let (at, len, sig) = (data.as_ptr(), data.len(), signature.as_ptr());
        let (ctx, ctx_len) = (how.context.as_ptr(), how.context.len());
        // SAFETY: the signature has 64 bytes and the key 32; the other slices go with their lengths.
        let done = unsafe {
            match how.context.is_empty() {
                true => c::ED25519_verify(at, len, sig, public.as_ptr()),
                false => c::ED25519ctx_verify(at, len, sig, public.as_ptr(), ctx, ctx_len),
            }
        };
        err::clear();
        return Ok(done == 1);
    }
    // SAFETY: live objects; the slices go with their lengths.
    unsafe {
        let ctx = MdCtx::of(c::EVP_MD_CTX_new()).ok_or_else(fail)?;
        let mut of_key = std::ptr::null_mut();
        let md = how.alg.map_or(std::ptr::null(), refused_md);
        let none = std::ptr::null_mut();
        if c::EVP_DigestVerifyInit(ctx.ptr(), &raw mut of_key, md, none, pkey.ptr()) != 1
            || !set_up(of_key, pkey, how, None).map_err(SignProblem::Ossl)?
            || !set_context(of_key, how.context)
        {
            return Err(fail());
        }
        let (sig, sig_len) = (signature.as_ptr(), signature.len());
        let done = c::EVP_DigestVerify(ctx.ptr(), sig, sig_len, data.as_ptr(), data.len());
        err::clear();
        Ok(done == 1)
    }
}

/// The points of Ed25519 with a small order, without the bit of the sign: with one of them a signature is right for
/// many texts. node refuses them (`hasSmallOrderEdDsaPoint`).
fn is_small_order(point: &[u8]) -> bool {
    const ORDER_8: [[u8; 32]; 2] = [
        [
            0xc7, 0x17, 0x6a, 0x70, 0x3d, 0x4d, 0xd8, 0x4f, 0xba, 0x3c, 0x0b, 0x76, 0x0d, 0x10,
            0x67, 0x0f, 0x2a, 0x20, 0x53, 0xfa, 0x2c, 0x39, 0xcc, 0xc6, 0x4e, 0xc7, 0xfd, 0x77,
            0x92, 0xac, 0x03, 0x7a,
        ],
        [
            0x26, 0xe8, 0x95, 0x8f, 0xc2, 0xb2, 0x27, 0xb0, 0x45, 0xc3, 0xf4, 0x89, 0xf2, 0xef,
            0x98, 0xf0, 0xd5, 0xdf, 0xac, 0x05, 0xd3, 0xc6, 0x33, 0x39, 0xb1, 0x38, 0x02, 0x88,
            0x6d, 0x53, 0xfc, 0x05,
        ],
    ];
    let Ok(mut y) = <[u8; 32]>::try_from(point) else {
        return false;
    };
    y[31] &= 0x7f;
    if ORDER_8.contains(&y) {
        return true;
    }
    // 0, 1, p - 1, p, p + 1, with p = 2^255 - 19
    let [first, middle @ .., last] = y;
    match (first, last) {
        (0 | 1, 0) => middle == [0; 30],
        (0xec..=0xee, 0x7f) => middle == [0xff; 30],
        _ => false,
    }
}

/// The secret of a private key and the public key of the other side (`crypto.diffieHellman`), and the error of the
/// library when there is none.
pub fn derive(private: &KeyData, public: &KeyData) -> Result<Wiped, OsslError> {
    err::clear();
    let text = "diffieHellman failed";
    let (Some(own), Some(peer)) = (private.pkey(), public.pkey()) else {
        return Err(OsslError::plain(text));
    };
    // SAFETY: live objects; the first call gives the length, the second writes that many bytes.
    unsafe {
        let ctx = Ctx::of(c::EVP_PKEY_CTX_new(own.ptr(), std::ptr::null_mut()))
            .ok_or_else(|| OsslError::peeked(text))?;
        let p = ctx.ptr();
        let mut len = 0usize;
        let is_ready = c::EVP_PKEY_derive_init(p) == 1
            && (own.kind() != KeyType::Dh || c::EVP_PKEY_CTX_set_dh_pad(p, 1) == 1)
            && c::EVP_PKEY_derive_set_peer(p, peer.ptr()) == 1
            && c::EVP_PKEY_derive(p, std::ptr::null_mut(), &raw mut len) == 1;
        if !is_ready {
            return Err(OsslError::peeked(text));
        }
        let mut out = Wiped::new(len);
        if c::EVP_PKEY_derive(p, out.as_mut_ptr(), &raw mut len) != 1 {
            return Err(OsslError::peeked(text));
        }
        // (an EC or a DH secret has zeros in front up to the full length; the others have one length)
        Ok(out.cut(len))
    }
}

const _: () = assert!(size_of::<c_int>() == 4);

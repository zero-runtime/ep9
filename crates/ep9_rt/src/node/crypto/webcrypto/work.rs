// Ported for ep9 from Node.js lib/internal/crypto/{aes,hash,hkdf,pbkdf2,argon2,mac,rsa,ec,cfrg,ml_dsa,ml_kem}.js and
// src/crypto/crypto_aes.cc (v24.22.1).

//! What the functions of `crypto.subtle` compute. Nothing here touches the program: it may run on another thread.

use std::sync::Arc;

use ep9_crypto::cipher::{Cipher, Crypter, Fault};
use ep9_crypto::digest::{Alg, Sum};
use ep9_crypto::key::{KeyData, KeyType};
use ep9_crypto::new_key::{self, NewKey};
use ep9_crypto::rsa::{Op, Padding};
use ep9_crypto::wiped::{Wiped, is_equal, wipe, wipe_vec};
use ep9_crypto::{kdf, keccak, kem, mac, rsa, sign};
use ep9_platform::argon2::{self, Argon2, Memory, TagLen, Version};

use super::algs::AlgName;
use super::hybrid;
use super::idl::{AlgParams, exponent_number};
use super::import::{bits_to_bytes, clear_rest};
use super::key::{CryptoKeyData, KeyAlgorithm};
use crate::node::crypto::args::Fail;
use crate::node::crypto::jobs::{Cost, JobEnd, JobValue};
use crate::node::crypto::{keygen, sig};

fn failed() -> Fail {
    Fail::failed("The operation failed")
}

// ---- digest ---------------------------------------------------------------------------------------

pub(super) fn digest(alg: &AlgParams, data: &[u8]) -> JobEnd {
    if let Some(hash) = alg.name.hash() {
        return Ok(JobValue::Bytes(hash_of(hash, data)));
    }
    let bits = alg.length.unwrap_or(0);
    let mut out = Vec::new();
    let len = bits_to_bytes(bits);
    out.try_reserve_exact(len).map_err(|_| failed())?;
    out.resize(len, 0);
    let custom = alg.extra.as_deref().unwrap_or_default();
    match alg.name {
        AlgName::CShake128 | AlgName::CShake256 => {
            let name = alg.second.as_deref().unwrap_or_default();
            let is_256 = alg.name == AlgName::CShake256;
            keccak::cshake(is_256, name, custom, data, &mut out);
        }
        AlgName::Turbo128 | AlgName::Turbo256 => {
            let domain = alg.count.unwrap_or(0x1f) as u8;
            keccak::turboshake(alg.name == AlgName::Turbo256, domain, data, &mut out);
        }
        _ => keccak::kangaroo(alg.name == AlgName::Kt256, data, custom, &mut out),
    }
    clear_rest(&mut out, bits);
    Ok(JobValue::Bytes(out))
}

fn hash_of(hash: Alg, data: &[u8]) -> Vec<u8> {
    let mut sum = Sum::new(hash);
    sum.update(data);
    let (out, len) = sum.finish();
    out.get(..len).unwrap_or_default().to_vec()
}

// ---- encrypt and decrypt --------------------------------------------------------------------------

fn fault(e: Fault) -> Fail {
    match e {
        Fault::Ossl(e) => Fail::ossl("Cipher job failed")(e),
        _ => Fail::failed("Cipher job failed"),
    }
}

/// `data` through a cipher with the name `name`. `wipe_out`: wipe buffers on error/temporaries (plaintext).
fn through(
    name: &str,
    encrypts: bool,
    wipe_out: bool,
    key: &[u8],
    iv: Option<&[u8]>,
    data: &[u8],
) -> Result<Vec<u8>, Fail> {
    let cipher = Cipher::of_name(name).ok_or_else(failed)?;
    let mut c = Crypter::new(cipher, encrypts, key, iv, None, name).map_err(fault)?;
    let mut out: Vec<u8> = vec![0; c.room(data.len())];
    let len = match c.update(data, &mut out) {
        Ok(len) => len,
        Err(e) => {
            if wipe_out {
                wipe_vec(&mut out);
            }
            return Err(fault(e));
        }
    };
    if wipe_out && let Some(rest) = out.get_mut(len..) {
        wipe(rest);
    }
    out.truncate(len);
    let mut tail = match c.end() {
        Ok(tail) => tail,
        Err(e) => {
            if wipe_out {
                wipe_vec(&mut out);
            }
            return Err(fault(e));
        }
    };
    out.extend_from_slice(&tail);
    if wipe_out {
        wipe_vec(&mut tail);
    }
    Ok(out)
}

/// A cipher with a tag: the tag is at the end of the sealed bytes.
fn sealed(
    name: &str,
    encrypts: bool,
    key: &[u8],
    alg: &AlgParams,
    data: &[u8],
) -> Result<Vec<u8>, Fail> {
    let cipher = Cipher::of_name(name).ok_or_else(failed)?;
    if alg.iv.len() < cipher.iv_len() {
        // (node's rule for webcrypto: `createCipheriv` takes a shorter one)
        return Err(Fail::failed("Invalid initialization vector"));
    }
    let tag_len = alg.length.unwrap_or(128) as usize / 8;
    let (data, tag) = match encrypts {
        true => (data, None),
        false => {
            let at = data.len().checked_sub(tag_len).ok_or_else(failed)?;
            let (data, tag) = data.split_at_checked(at).ok_or_else(failed)?;
            (data, Some(tag))
        }
    };
    let mut c =
        Crypter::new(cipher, encrypts, key, Some(&alg.iv), Some(tag_len), name).map_err(fault)?;
    if let Some(tag) = tag
        && !c.set_tag(tag).map_err(fault)?
    {
        return Err(failed());
    }
    if let Some(extra) = alg.extra.as_deref().filter(|extra| !extra.is_empty())
        && !c.set_aad(extra, None).map_err(fault)?
    {
        return Err(failed());
    }
    let mut out: Vec<u8> = vec![0; c.room(data.len())];
    let len = match c.update(data, &mut out) {
        Ok(len) => len,
        Err(e) => {
            if !encrypts {
                wipe_vec(&mut out);
            }
            return Err(fault(e));
        }
    };
    if !encrypts && let Some(rest) = out.get_mut(len..) {
        wipe(rest);
    }
    out.truncate(len);
    let mut tail = match c.end() {
        Ok(tail) => tail,
        Err(e) => {
            if !encrypts {
                wipe_vec(&mut out);
            }
            return Err(fault(e));
        }
    };
    out.extend_from_slice(&tail);
    if !encrypts {
        wipe_vec(&mut tail);
    }
    if encrypts {
        out.extend(c.tag().ok_or_else(failed)?);
    }
    Ok(out)
}

/// AES-CTR, whose counter is the last `bits` bits of the block: it goes back to 0 with no carry into the rest.
fn counter_mode(
    name: &str,
    wipe_out: bool,
    key: &[u8],
    alg: &AlgParams,
    data: &[u8],
) -> Result<Vec<u8>, Fail> {
    let bits = alg.length.unwrap_or(128);
    let block: [u8; 16] = alg.iv[..].try_into().map_err(|_| failed())?;
    let block = u128::from_be_bytes(block);
    let blocks = data.len().div_ceil(16) as u128;
    let mask = u128::MAX >> (128 - bits);
    if blocks.saturating_sub(1) > mask {
        return Err(failed());
    }
    // (the blocks up to the end of the counter, less one: it may be 2^128)
    let left = mask - (block & mask);
    if blocks.saturating_sub(1) <= left {
        return through(name, true, wipe_out, key, Some(&alg.iv), data);
    }
    let (first, rest) = data
        .split_at_checked((left as usize + 1) * 16)
        .ok_or_else(failed)?;
    let mut out = through(name, true, wipe_out, key, Some(&alg.iv), first)?;
    let again = (block & !mask).to_be_bytes();
    let mut second = match through(name, true, wipe_out, key, Some(&again), rest) {
        Ok(second) => second,
        Err(e) => {
            if wipe_out {
                wipe_vec(&mut out);
            }
            return Err(e);
        }
    };
    out.extend_from_slice(&second);
    if wipe_out {
        wipe_vec(&mut second);
    }
    Ok(out)
}

/// `encrypt`, `decrypt`, and the same for `wrapKey` and `unwrapKey`.
pub(super) fn cipher(alg: &AlgParams, key: &CryptoKeyData, encrypts: bool, data: &[u8]) -> JobEnd {
    if alg.name == AlgName::RsaOaep {
        let op = match encrypts {
            true => Op::PublicEncrypt,
            false => Op::PrivateDecrypt,
        };
        let hash = key.alg.hash.and_then(AlgName::hash);
        let padding = Padding {
            id: 4,
            hash,
            mgf1: hash,
            label: alg.extra.as_deref().unwrap_or_default(),
        };
        let out = rsa::run(&key.key, op, &padding, data);
        let out = out.map_err(Fail::ossl("Cipher job failed"))?;
        return Ok(JobValue::Hidden(out));
    }
    let secret = key.key.secret_bytes().unwrap_or_default();
    let bits = secret.len() * 8;
    let out = match alg.name {
        AlgName::AesCbc => {
            let name = format!("aes-{bits}-cbc");
            through(&name, encrypts, !encrypts, secret, Some(&alg.iv), data)
        }
        AlgName::AesCtr => counter_mode(&format!("aes-{bits}-ctr"), !encrypts, secret, alg, data),
        AlgName::AesKw => {
            // (the first block of RFC 3394)
            let iv = Some(&[0xa6; 8][..]);
            through(
                &format!("id-aes{bits}-wrap"),
                encrypts,
                !encrypts,
                secret,
                iv,
                data,
            )
        }
        AlgName::ChaCha20 => sealed("chacha20-poly1305", encrypts, secret, alg, data),
        _ => sealed(&format!("aes-{bits}-gcm"), encrypts, secret, alg, data),
    };
    out.map(|bytes| match encrypts {
        true => JobValue::Bytes(bytes),
        false => JobValue::Hidden(Wiped::from(bytes)),
    })
}

// ---- sign and verify ------------------------------------------------------------------------------

/// The cost of [`signs`].
pub(super) fn cost_of_sign(key: &CryptoKeyData, signs: bool, len: usize) -> Cost {
    match key.alg.name {
        AlgName::Hmac => Cost::of_bytes(len),
        _ => sig::cost(&key.key, signs, len),
    }
}

/// `sign`, or `verify` if there is a signature.
pub(super) fn signs(
    alg: &AlgParams,
    key: &CryptoKeyData,
    data: Vec<u8>,
    signature: Option<Vec<u8>>,
) -> JobEnd {
    let hash = key.alg.hash.or(alg.hash).and_then(AlgName::hash);
    if alg.name == AlgName::Hmac {
        let secret = key.key.secret_bytes().unwrap_or_default();
        let hash = hash.ok_or_else(failed)?;
        let sum = mac::hmac(hash, secret, &[&data]).ok_or_else(failed)?;
        return Ok(match signature {
            None => JobValue::Hidden(sum),
            Some(own) => JobValue::Flag(is_equal(&own, &sum)),
        });
    }
    let (padding, salt) = match alg.name {
        AlgName::RsaPss => (Some(sign::PSS), alg.count.map(|n| n as i32)),
        AlgName::RsaPkcs1 => (Some(sign::PKCS1), None),
        _ => (None, None),
    };
    let form = (padding, salt, alg.name == AlgName::Ecdsa);
    let context = match alg.name {
        AlgName::Ed25519 => Vec::new(),
        _ => alg.extra.clone().unwrap_or_default(),
    };
    sig::work(Arc::clone(&key.key), hash, form, context, data, signature)()
}

// ---- deriveBits -----------------------------------------------------------------------------------

/// The checks that node makes before the work; `length`: bits, or `None` for null.
pub(super) fn check_derive(
    alg: &AlgParams,
    key: &CryptoKeyData,
    length: Option<u32>,
) -> Result<(), Fail> {
    if let Some(public) = &alg.public {
        let text = if !key.key.is_private() {
            "baseKey must be a private key"
        } else if public.alg.curve != key.alg.curve {
            "Named curve mismatch"
        } else {
            return Ok(());
        };
        return Err(Fail::Dom(text, "InvalidAccessError"));
    }
    check_length(alg, length)
}

/// The length for a function that derives bytes from a secret.
pub(super) fn check_length(alg: &AlgParams, length: Option<u32>) -> Result<(), Fail> {
    let text = match length {
        None => "length cannot be null",
        Some(n) if n % 8 != 0 => "length must be a multiple of 8",
        Some(n) if alg.name == AlgName::Hkdf => {
            let size = alg.hash.and_then(AlgName::hash).map_or(0, Alg::size);
            if n as usize <= 255 * size * 8 {
                return Ok(());
            }
            "length exceeds the maximum derived bit length"
        }
        Some(n) if alg.name.is_argon2() && n < 32 => "length must be >= 32",
        Some(_) => return Ok(()),
    };
    Err(Fail::Dom(text, "OperationError"))
}

/// The cost of [`derive()`].
pub(super) fn cost_of_derive(alg: &AlgParams, length: Option<u32>) -> Cost {
    match alg.name {
        AlgName::Pbkdf2 => {
            // (a round takes about half a microsecond)
            let rounds = u64::from(alg.count.unwrap_or(0));
            match rounds * u64::from(length.unwrap_or(0).div_ceil(160)) {
                0..64 => Cost::Tiny,
                _ => Cost::Long,
            }
        }
        AlgName::Hkdf => Cost::Tiny,
        _ => {
            let public = alg.public.as_ref();
            Cost::short_if(public.is_some_and(|public| sig::has_fast_curve(&public.key)))
        }
    }
}

pub(super) fn derive(alg: &AlgParams, key: &CryptoKeyData, length: Option<u32>) -> JobEnd {
    if let Some(public) = &alg.public {
        let secret = sign::derive(&key.key, &public.key);
        let mut out = secret.map_err(Fail::ossl("Deriving bits failed"))?;
        if let Some(bits) = length {
            if out.len() < bits_to_bytes(bits) {
                let text = "derived bit length is too small";
                return Err(Fail::Dom(text, "OperationError"));
            }
            out = out.cut(bits_to_bytes(bits));
            clear_rest(&mut out, bits);
        }
        return Ok(JobValue::Hidden(out));
    }
    let secret = key.key.secret_bytes().unwrap_or_default();
    let mut out = Wiped::new(length.unwrap_or(0) as usize / 8);
    if out.is_empty() {
        return Ok(JobValue::Hidden(out));
    }
    let extra = alg.extra.as_deref().unwrap_or_default();
    let is_done = if alg.name.is_argon2() {
        argon2(alg, secret, extra, &mut out)
    } else {
        let hash = alg.hash.and_then(AlgName::hash).ok_or_else(failed)?;
        match alg.name {
            AlgName::Hkdf => kdf::hkdf(hash, secret, &alg.iv, extra, &mut out),
            _ => kdf::pbkdf2(hash, secret, &alg.iv, alg.count.unwrap_or(1), &mut out),
        }
    };
    match is_done {
        true => Ok(JobValue::Hidden(out)),
        false => Err(Fail::failed("Deriving bits failed")),
    }
}

fn argon2(alg: &AlgParams, secret: &[u8], extra: &[u8], out: &mut [u8]) -> bool {
    let kind = match alg.name {
        AlgName::Argon2d => argon2::Algorithm::Argon2d,
        AlgName::Argon2i => argon2::Algorithm::Argon2i,
        _ => argon2::Algorithm::Argon2id,
    };
    let form = argon2::Params::builder()
        .memory(Memory::kib(u64::from(alg.memory)))
        .passes(alg.count.unwrap_or(1))
        .lanes(alg.parallelism)
        .threads(1)
        .tag_len(TagLen::bytes(out.len() as u64))
        .build();
    let Ok(form) = form else {
        return false;
    };
    let second = alg.second.as_deref().unwrap_or_default();
    Argon2::new(kind, Version::V0x13, form)
        .hash_into_with_ad(secret, &alg.iv, second, extra, out)
        .is_ok()
}

// ---- keys -----------------------------------------------------------------------------------------

/// `encapsulateBits`.
pub(super) fn encapsulate(key: &CryptoKeyData) -> JobEnd {
    let made = match &key.second {
        Some(_) => hybrid::encapsulate(key),
        None => kem::encapsulate(&key.key),
    };
    made.map(|(secret, text)| JobValue::Two(secret, text))
        .ok_or_else(|| Fail::failed("Deriving bits failed"))
}

/// `decapsulateBits`.
pub(super) fn decapsulate(key: &CryptoKeyData, sealed: &[u8]) -> JobEnd {
    let made = match &key.second {
        Some(_) => hybrid::decapsulate(key, sealed),
        None => kem::decapsulate(&key.key, sealed),
    };
    made.map(JobValue::Hidden)
        .ok_or_else(|| Fail::failed("Deriving bits failed"))
}

/// Whether [`generate`] is done in less time than a thread needs to start it.
pub(super) fn generates_fast(alg: &AlgParams) -> bool {
    !alg.name.is_rsa()
}

/// `generateKey`. `usages` are good for the algorithm.
pub(super) fn generate(alg: &AlgParams, usages: u16, is_extractable: bool) -> JobEnd {
    let name = alg.name;
    let [public, private] = name.usages();
    let mut own = KeyAlgorithm::plain(name);
    if public == 0 && name.key_type().is_none() && name != AlgName::Ecdh {
        let bits = match name {
            AlgName::ChaCha20 => 256,
            _ => alg.length.unwrap_or(0),
        };
        own.hash = alg.hash;
        own.length = (name != AlgName::ChaCha20).then_some(bits);
        let mut bytes = keygen::random(bits_to_bytes(bits)).ok_or_else(failed)?;
        clear_rest(&mut bytes, bits);
        let key = CryptoKeyData::new(KeyData::secret_of(bytes), own, usages, is_extractable);
        return Ok(JobValue::CryptoKey(Arc::new(key)));
    }
    if hybrid::is_hybrid(name) {
        let seed = keygen::random(hybrid::SEED).ok_or_else(failed)?;
        let secret = hybrid::private(name, &seed, usages & private, is_extractable);
        let secret = secret.ok_or_else(failed)?;
        let bytes = hybrid::raw_public(&secret).ok_or_else(failed)?;
        let open = hybrid::public(name, &bytes, usages & public, true).ok_or_else(failed)?;
        return Ok(JobValue::CryptoKeys([Arc::new(open), Arc::new(secret)]));
    }
    let what = if name.is_rsa() {
        own.length = alg.length;
        own.exponent.clone_from(&alg.exponent);
        own.hash = alg.hash;
        NewKey::Rsa {
            bits: alg.length.unwrap_or(0),
            exponent: exponent_number(&alg.exponent),
        }
    } else if let Some(curve) = alg.curve {
        own.curve = Some(curve);
        NewKey::Ec(curve)
    } else {
        NewKey::Plain(name.key_type().unwrap_or(KeyType::X25519))
    };
    let key = new_key::generate(&what).map_err(Fail::ossl("Key generation job failed"))?;
    let open = key.public().ok_or_else(failed)?;
    let open = CryptoKeyData::new(open, own.clone(), usages & public, true);
    let secret = CryptoKeyData::new(key, own, usages & private, is_extractable);
    Ok(JobValue::CryptoKeys([Arc::new(open), Arc::new(secret)]))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    fn params(name: AlgName, bits: u32, counter: u128) -> AlgParams {
        let mut alg = AlgParams::plain(name);
        alg.length = Some(bits);
        alg.iv = counter.to_be_bytes().to_vec();
        alg
    }

    #[test]
    fn a_counter_goes_back_to_zero_with_no_carry() {
        let key = [3; 16];
        let data = [0; 64];
        // 2 bits: the blocks 6, 7, 4, 5
        let alg = params(AlgName::AesCtr, 2, 6);
        let out = counter_mode("aes-128-ctr", false, &key, &alg, &data).unwrap();
        let usual = params(AlgName::AesCtr, 128, 4);
        let want = counter_mode("aes-128-ctr", false, &key, &usual, &data).unwrap();
        assert_eq!(out[..32], want[32..]);
        assert_eq!(out[32..], want[..32]);
        // one block more than there are counters
        assert!(counter_mode("aes-128-ctr", false, &key, &alg, &[0; 65]).is_err());
        // the end of 128 bits
        let alg = params(AlgName::AesCtr, 128, u128::MAX);
        let out = counter_mode("aes-128-ctr", false, &key, &alg, &data).unwrap();
        let usual = params(AlgName::AesCtr, 128, 0);
        let want = counter_mode("aes-128-ctr", false, &key, &usual, &data).unwrap();
        assert_eq!(out[16..], want[..48]);
    }
}

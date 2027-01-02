// Ported for ep9 from Node.js src/crypto/crypto_cipher.cc (v24.22.1).

//! RSA encryption: `publicEncrypt`, `privateDecrypt`, `privateEncrypt`, `publicDecrypt`, and RSA-OAEP of webcrypto.

use super::err::OsslError;
use super::pkey::Pkey;
use super::sign::{Ctx, How, limit, sign_digest};
use super::{c, err};
use crate::digest::Alg;
use crate::key::{KeyData, KeyType};
use crate::reject;
use crate::wiped::Wiped;

/// What to do with the block.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    PublicEncrypt,
    PrivateDecrypt,
    PrivateEncrypt,
    PublicDecrypt,
}

/// The padding and, for OAEP, its hash functions and its label.
#[derive(Clone, Copy)]
pub struct Padding<'a> {
    pub id: i32,
    pub hash: Option<Alg>,
    pub mgf1: Option<Alg>,
    pub label: &'a [u8],
}

/// The bytes that `op` gives.
pub fn run(key: &KeyData, op: Op, padding: &Padding<'_>, data: &[u8]) -> Result<Wiped, OsslError> {
    let pkey = key.pkey().ok_or_else(|| OsslError::first("error"))?;
    if pkey.kind() == KeyType::RsaPss {
        // (such a key makes signatures of its own kind and nothing else. The library sees a plain RSA key)
        return match op {
            Op::PrivateEncrypt => {
                let how = How {
                    alg: Some(pkey.pss().map_or(Alg::Sha1, |pss| pss.hash)),
                    padding: Some(padding.id),
                    ..How::default()
                };
                sign_digest(key, &how, data).map(Wiped::from)
            }
            _ => Err(limit("operation not supported for this keytype")),
        };
    }
    if op == Op::PrivateDecrypt && padding.id == c::RSA_PKCS1_PADDING {
        return open_pkcs1(pkey, data);
    }
    step(pkey, op, padding, data)
}

/// A decryption with PKCS #1 v1.5, which the library would end with an error for a wrong padding. An input that is
/// shorter than the key has zeros in front, as in OpenSSL.
fn open_pkcs1(pkey: &Pkey, data: &[u8]) -> Result<Wiped, OsslError> {
    let none = Padding {
        id: c::RSA_NO_PADDING,
        hash: None,
        mgf1: None,
        label: &[],
    };
    let size = pkey.size();
    if data.is_empty() || data.len() > size {
        // (its error: the library takes only as many bytes as the key has)
        return step(pkey, Op::PrivateDecrypt, &none, data);
    }
    let mut sent = vec![0; size - data.len()];
    sent.extend(data);
    // (the library takes no zero, whose result is zero)
    let block = match sent.iter().any(|b| *b != 0) {
        true => step(pkey, Op::PrivateDecrypt, &none, &sent)?,
        false => Wiped::new(size),
    };
    let exponent = pkey.rsa_exponent(size);
    exponent
        .and_then(|exponent| reject::open(&block, &exponent, &sent))
        .ok_or_else(|| OsslError::plain("error"))
}

fn step(pkey: &Pkey, op: Op, padding: &Padding<'_>, data: &[u8]) -> Result<Wiped, OsslError> {
    type Init = unsafe extern "C" fn(*mut c::EVP_PKEY_CTX) -> i32;
    type Run =
        unsafe extern "C" fn(*mut c::EVP_PKEY_CTX, *mut u8, *mut usize, *const u8, usize) -> i32;
    err::clear();
    let fail = || OsslError::first("error");
    let (init, run): (Init, Run) = match op {
        Op::PublicEncrypt => (c::EVP_PKEY_encrypt_init, c::EVP_PKEY_encrypt),
        Op::PrivateDecrypt => (c::EVP_PKEY_decrypt_init, c::EVP_PKEY_decrypt),
        Op::PrivateEncrypt => (c::EVP_PKEY_sign_init, c::EVP_PKEY_sign),
        Op::PublicDecrypt => (c::EVP_PKEY_verify_recover_init, c::EVP_PKEY_verify_recover),
    };
    let md = |alg: Alg| alg.evp();
    // SAFETY: live objects; the label is a copy in the library's memory, which the context owns when the function
    // gives 1; the first `run` gives the length, the second writes at most that many bytes.
    unsafe {
        let ctx =
            Ctx::of(c::EVP_PKEY_CTX_new(pkey.ptr(), std::ptr::null_mut())).ok_or_else(fail)?;
        let p = ctx.ptr();
        let is_ready = init(p) == 1
            && c::EVP_PKEY_CTX_set_rsa_padding(p, padding.id) == 1
            && padding
                .hash
                .is_none_or(|alg| c::EVP_PKEY_CTX_set_rsa_oaep_md(p, md(alg)) == 1)
            && padding
                .mgf1
                .is_none_or(|alg| c::EVP_PKEY_CTX_set_rsa_mgf1_md(p, md(alg)) == 1);
        if !is_ready {
            return Err(fail());
        }
        if !padding.label.is_empty() {
            let (from, len) = (padding.label.as_ptr(), padding.label.len());
            let copy = c::OPENSSL_memdup(from.cast(), len).cast::<u8>();
            if c::EVP_PKEY_CTX_set0_rsa_oaep_label(p, copy, len) != 1 {
                c::OPENSSL_free(copy.cast());
                return Err(fail());
            }
        }
        let (from, from_len) = (data.as_ptr(), data.len());
        let mut len = 0usize;
        if run(p, std::ptr::null_mut(), &raw mut len, from, from_len) != 1 {
            return Err(fail());
        }
        let mut out = Wiped::new(len);
        if run(p, out.as_mut_ptr(), &raw mut len, from, from_len) != 1 {
            return Err(fail());
        }
        Ok(out.cut(len))
    }
}

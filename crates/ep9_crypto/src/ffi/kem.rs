//! Keys inside of keys: ML-KEM. (The other kinds of OpenSSL 3, DHKEM and RSASVE, are not in BoringSSL or aws-lc.)

use super::sign::Ctx;
use super::{c, err};
use crate::key::KeyData;
use crate::wiped::Wiped;

/// A new secret for the public key `key`: the secret, and its bytes for the other side.
pub fn encapsulate(key: &KeyData) -> Option<(Wiped, Vec<u8>)> {
    let key = key.pkey()?;
    // SAFETY: live objects; the first call gives the lengths, the second writes that many bytes.
    let out = unsafe {
        let ctx = Ctx::of(c::EVP_PKEY_CTX_new(key.ptr(), std::ptr::null_mut()))?;
        let (mut text_len, mut secret_len) = (0usize, 0usize);
        let (text, secret) = (std::ptr::null_mut(), std::ptr::null_mut());
        let p = ctx.ptr();
        let has_len =
            c::EVP_PKEY_encapsulate(p, text, &raw mut text_len, secret, &raw mut secret_len) == 1;
        let (mut text, mut secret) = (vec![0u8; text_len], Wiped::new(secret_len));
        let (to, secret_to) = (text.as_mut_ptr(), secret.as_mut_ptr());
        let done = has_len
            && c::EVP_PKEY_encapsulate(p, to, &raw mut text_len, secret_to, &raw mut secret_len)
                == 1;
        done.then_some((secret, text))
    };
    err::clear();
    out
}

/// The secret in `text`.
pub fn decapsulate(key: &KeyData, text: &[u8]) -> Option<Wiped> {
    let key = key.pkey()?;
    // SAFETY: as in `encapsulate`.
    let out = unsafe {
        let ctx = Ctx::of(c::EVP_PKEY_CTX_new(key.ptr(), std::ptr::null_mut()))?;
        let (p, from, from_len) = (ctx.ptr(), text.as_ptr(), text.len());
        let mut len = 0usize;
        let none = std::ptr::null_mut();
        let has_len = c::EVP_PKEY_decapsulate(p, none, &raw mut len, from, from_len) == 1;
        let mut secret = Wiped::new(len);
        let to = secret.as_mut_ptr();
        let done = has_len && c::EVP_PKEY_decapsulate(p, to, &raw mut len, from, from_len) == 1;
        done.then_some(secret)
    };
    err::clear();
    out
}

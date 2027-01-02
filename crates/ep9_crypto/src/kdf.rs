//! HKDF (RFC 5869), PBKDF2 (RFC 8018) on the own hash functions; scrypt (RFC 7914) of aws-lc.

pub use crate::ffi::kdf::{ScryptProblem, scrypt, scrypt_check};

use crate::digest::Alg;
use crate::mac::{Hmac, hmac};
use crate::wiped::wipe;

/// HKDF: `out` gets its length of bytes. False: more bytes than 255 digests, or no HMAC with this function.
pub fn hkdf(alg: Alg, key: &[u8], salt: &[u8], info: &[u8], out: &mut [u8]) -> bool {
    if out.len() > 255 * alg.size() {
        return false;
    }
    let Some(start) = hmac(alg, salt, &[key]).and_then(|secret| Hmac::new(alg, &secret)) else {
        return false;
    };
    let mut last: ([u8; 64], usize) = ([0; 64], 0);
    for (i, part) in (1..=255u8).zip(out.chunks_mut(alg.size())) {
        let mut mac = start.clone();
        mac.update(last.0.get(..last.1).unwrap_or_default());
        mac.update(info);
        mac.update(&[i]);
        last = mac.finish();
        part.copy_from_slice(last.0.get(..part.len()).unwrap_or_default());
    }
    wipe(&mut last.0);
    true
}

/// PBKDF2: `out` gets its length of bytes. False: no HMAC with this function.
pub fn pbkdf2(alg: Alg, password: &[u8], salt: &[u8], rounds: u32, out: &mut [u8]) -> bool {
    let Some(start) = Hmac::new(alg, password) else {
        return false;
    };
    let mut chain = start.chain();
    for (i, part) in (1u32..).zip(out.chunks_mut(alg.size())) {
        let mut mac = start.clone();
        mac.update(salt);
        mac.update(&i.to_be_bytes());
        let (mut last, size) = mac.finish();
        let mut all = last;
        let times = rounds.saturating_sub(1);
        match &mut chain {
            Some(chain) => chain.run(
                last.get(..size).unwrap_or_default(),
                times,
                all.get_mut(..size).unwrap_or_default(),
            ),
            None => {
                for _ in 0..times {
                    let mut mac = start.clone();
                    mac.update(last.get(..size).unwrap_or_default());
                    last = mac.finish().0;
                    for (to, from) in all.iter_mut().zip(last) {
                        *to ^= from;
                    }
                }
            }
        }
        part.copy_from_slice(all.get(..part.len()).unwrap_or_default());
        wipe(&mut last);
        wipe(&mut all);
    }
    true
}

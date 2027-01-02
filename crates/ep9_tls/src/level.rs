//! The security level of OpenSSL (`@SECLEVEL` of a cipher string): how strong the keys and the signatures of a chain
//! must be. aws-lc has no such check, so a chain that a weak hash or a short key signs would pass.
//!
//! | Level | Bits | RSA | Signature |
//! |---|---|---|---|
//! | 0 | no check | | |
//! | 1 | 80 | 1024 | no MD5, no SHA-1 |
//! | 2, the default of node | 112 | 2048 | the same |
//!
//! The rules are those of `check_auth_level` in `crypto/x509/x509_vfy.c` of OpenSSL: the key of each certificate, and
//! the signature of each one but the last, which is the one that we trust.

use crate::der;
use crate::pki::{Cert, Verdict};

/// The level of a context whose program names none.
pub(crate) const DEFAULT: u8 = 2;

fn least(level: u8) -> u32 {
    match level {
        0 => 0,
        1 => 80,
        2 => 112,
        _ => 128,
    }
}

/// `1.2.840.113549.1.1`, `1.2.840.10045.4` and `2.16.840.1.101.3.4`: what the OIDs of signatures and hashes start with.
const PKCS1: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1];
const ECDSA: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 4];
const NIST: &[u8] = &[0x60, 0x86, 0x48, 1, 0x65, 3, 4];
const ED25519: &[u8] = &[0x2b, 0x65, 0x70];
/// The key of an elliptic curve; its parameter names the curve.
const EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1];

/// The strength of a key, by its `SubjectPublicKeyInfo`. 0: one that we do not know.
fn key_bits(spki: &[u8]) -> u32 {
    let bits = || {
        let (mut algorithm, mut key) = der::spki_parts(spki)?;
        let oid = der::next(&mut algorithm)?.body;
        if oid == EC {
            // P-224, P-256, secp256k1, P-384, P-521
            return Some(match der::next(&mut algorithm)?.body {
                [0x2b, 0x81, 4, 0, 33] => 112,
                [0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7] | [0x2b, 0x81, 4, 0, 10] => 128,
                [0x2b, 0x81, 4, 0, 34] => 192,
                [0x2b, 0x81, 4, 0, 35] => 256,
                _ => 0,
            });
        }
        if let Some([1 | 10]) = oid.strip_prefix(PKCS1) {
            let mut key = der::next(&mut key)?.body;
            let n = der::next(&mut key)?.body;
            let zeros = n.iter().take_while(|b| **b == 0).count();
            let n = n.get(zeros..)?;
            let bits = n.len() * 8 - n.first()?.leading_zeros() as usize;
            return Some(rsa_bits(bits));
        }
        plain_bits(oid)
    };
    bits().unwrap_or(0)
}

/// Keys and signatures with one OID and one strength: Ed25519 and ML-DSA.
fn plain_bits(oid: &[u8]) -> Option<u32> {
    match oid.strip_prefix(NIST) {
        Some([3, 17]) => Some(128),
        Some([3, 18]) => Some(192),
        Some([3, 19]) => Some(256),
        _ => (oid == ED25519).then_some(128),
    }
}

/// The strength of an RSA key with `n` bits, as far as the levels need it: where the formula of SP 800-56B, which OpenSSL has in
/// `ossl_ifc_ffc_compute_security_bits`, goes over 80, 112 and 128.
fn rsa_bits(n: usize) -> u32 {
    match n {
        0..920 => 0,
        920..1963 => 80,
        1963..2672 => 112,
        _ => 128,
    }
}

/// The strength of the signature on a certificate. 0: one that we do not know.
fn signature_bits(mut cert: &[u8]) -> u32 {
    let mut bits = || {
        let mut f = der::next(&mut cert)?.body;
        der::next(&mut f)?;
        let mut algorithm = der::next(&mut f)?.body;
        let oid = der::next(&mut algorithm)?.body;
        if let Some([kind]) = oid.strip_prefix(PKCS1) {
            return Some(match kind {
                4 => 39,
                5 => 63,
                10 => pss_bits(algorithm),
                11 | 16 => 128,
                12 => 192,
                13 => 256,
                14 | 15 => 112,
                _ => 0,
            });
        }
        if let Some(kind) = oid.strip_prefix(ECDSA) {
            return Some(match kind {
                [1] => 63,
                [3, 1] => 112,
                [3, 2] => 128,
                [3, 3] => 192,
                [3, 4] => 256,
                _ => 0,
            });
        }
        // (RSA and ECDSA with SHA-3)
        match oid.strip_prefix(NIST) {
            Some([3, 9 | 13]) => Some(112),
            Some([3, 10 | 14]) => Some(128),
            Some([3, 11 | 15]) => Some(192),
            Some([3, 12 | 16]) => Some(256),
            _ => plain_bits(oid),
        }
    };
    bits().unwrap_or(0)
}

/// RSA-PSS names its hash in the parameters: `SEQUENCE { [0] { SEQUENCE { hash, .. } } .. }`. None: SHA-1.
fn pss_bits(mut parameters: &[u8]) -> u32 {
    let mut hash = || {
        let mut f = der::next(&mut parameters)?.body;
        let mut first = der::next(&mut f).filter(|t| t.tag == 0xa0)?.body;
        let mut algorithm = der::next(&mut first)?.body;
        Some(der::next(&mut algorithm)?.body)
    };
    match hash().and_then(|oid| oid.strip_prefix(NIST)) {
        Some([2, 4 | 5 | 7]) => 112,
        Some([2, 1 | 6 | 8]) => 128,
        Some([2, 2 | 9]) => 192,
        Some([2, 3 | 10]) => 256,
        _ => 63,
    }
}

/// Is the key of the certificate too weak for `level`?
pub(crate) fn is_weak(cert: &[u8], level: u8) -> bool {
    level > 0 && der::cert_parts(cert).is_none_or(|c| key_bits(c.spki) < least(level))
}

/// The verdict on a chain (leaf first) with the security level in it.
pub fn weigh(verdict: Verdict, chain: &[Cert], level: u8) -> Verdict {
    // (each error of a chain calls back, and the last one counts. OpenSSL looks at withdrawn/rejected certificates,
    // signatures, times and constraints of names after this)
    let is_later = matches!(verdict.code, 3..=17 | 23 | 28 | 33 | 35 | 36 | 44 | 47..=54);
    if level == 0 || is_later {
        return verdict;
    }
    let of = |depth: usize, code: i32, message: &'static str| Verdict {
        code,
        name: "UNSPECIFIED",
        message,
        depth: u32::try_from(depth).unwrap_or(0),
    };
    let mut found = None;
    for (i, c) in chain.iter().enumerate() {
        if is_weak(c.der(), level) {
            found = Some(match i {
                0 => of(0, 66, "EE certificate key too weak"),
                _ => of(i, 67, "CA certificate key too weak"),
            });
        }
        if i + 1 < chain.len() && signature_bits(c.der()) < least(level) {
            found = Some(of(i, 68, "CA signature digest algorithm too weak"));
        }
    }
    // (the key of the leaf is looked at before the chain is built: an error of that one comes later)
    match found {
        Some(f) if verdict.code == 0 || f.code != 66 => f,
        _ => verdict,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strength_of_rsa_is_that_of_openssl() {
        // (node 24.22.1 takes a certificate of its own with these sizes at the level, or not)
        for (n, level) in [
            (919, 0),
            (920, 1),
            (1024, 1),
            (1962, 1),
            (1963, 2),
            (2048, 2),
        ] {
            assert!(
                rsa_bits(n) >= least(level) && rsa_bits(n) < least(level + 1),
                "{n}"
            );
        }
        assert_eq!(rsa_bits(4096), 128);
    }

    #[test]
    fn what_nobody_knows_is_weak() {
        for bytes in [
            &b""[..],
            &[0x30],
            &[0x30, 2, 0x30, 0],
            &[0x30, 0x84, 255, 255, 255, 255],
        ] {
            assert_eq!(signature_bits(bytes), 0);
            assert_eq!(key_bits(bytes), 0);
            assert!(is_weak(bytes, 1) && !is_weak(bytes, 0));
        }
        // (the default of RSA-PSS is SHA-1)
        assert_eq!(pss_bits(&[]), 63);
        assert_eq!(pss_bits(&[0x30, 0]), 63);
    }

    #[test]
    fn revoked_and_rejected_verdicts_are_not_overwritten_by_level() {
        for (code, name, message) in [
            (23, "CERT_REVOKED", "certificate revoked"),
            (28, "CERT_REJECTED", "certificate rejected"),
        ] {
            let v = Verdict {
                code,
                name,
                message,
                depth: 0,
            };
            let out = weigh(v, &[], 2);
            assert_eq!(out, v);
        }
    }
}

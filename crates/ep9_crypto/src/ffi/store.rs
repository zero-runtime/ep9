//! The check of a chain of certificates.

use std::ffi::c_int;

use super::x509::{Cert, Crl, verify_text};
use super::{c, err};
use crate::digest::{Alg, Sum};

const _: () = assert!(c::X509_V_ERR_CERT_REVOKED == 23);

/// SHA-256 hashes of DER-encoded SubjectPublicKeyInfos (`i2d_X509_PUBKEY`) that must never appear
/// in a verified chain (CVE-2026-111943, eMudhra/emSign compromised intermediates, Node v24.22.1).
const BLOCKED_SPKIS: [[u8; 32]; 8] = [
    // 0164d7ceae5bb909c272af151ff44b1177ae9b47d9424b94f1d9558c30934d19
    // C=US, O=eMudhra Inc, CN=EM DV TLS CA - G3C
    [
        0x49, 0xdd, 0x35, 0x3d, 0xc2, 0xb9, 0x19, 0xa3, 0x77, 0x06, 0x45, 0x11, 0x7d, 0x0e, 0x60,
        0xc1, 0x61, 0x15, 0xe7, 0xd1, 0xbc, 0x25, 0x9e, 0xef, 0xe7, 0x34, 0xb0, 0x0e, 0xa4, 0x34,
        0xfe, 0x5f,
    ],
    // 432ec25f0d28de9006d97bf752f17bbb2cd41f669933fcb072d9a1148d0261f3
    // C=US, O=eMudhra Inc, CN=EM EV TLS CA - G3C
    [
        0x5c, 0x06, 0x60, 0xa2, 0xb1, 0x64, 0x91, 0x0d, 0x8f, 0xf5, 0x89, 0xc1, 0x8e, 0x14, 0x55,
        0x2e, 0x9e, 0x0e, 0xc2, 0x37, 0xdc, 0xef, 0xe2, 0xcb, 0x73, 0x6d, 0x41, 0xa4, 0x81, 0x1f,
        0x81, 0xa0,
    ],
    // cb6e15165ac802e9b3f993f16c25d41f4e81c21ebde71ae1b012ac00bf9c7c3f
    // C=US, O=eMudhra Inc, CN=EM OV TLS CA - G3C
    [
        0x63, 0xec, 0xef, 0xee, 0x43, 0x1d, 0x49, 0x52, 0x3b, 0xc1, 0x13, 0x6c, 0x4e, 0x72, 0xd0,
        0x20, 0x6a, 0x47, 0x70, 0x86, 0xca, 0xf6, 0x06, 0xcd, 0x5c, 0xf0, 0x25, 0x68, 0x6c, 0x10,
        0x9c, 0xf8,
    ],
    // 4b2460a466f95fd40113bcdcca2ceb29b3b093921de45474da7df48874c630b1
    // C=US, O=eMudhra Inc, CN=EM OV CS CA - G3C
    [
        0x92, 0xc0, 0x63, 0xd6, 0x7e, 0x8f, 0x14, 0xdb, 0x71, 0xd2, 0x88, 0xe1, 0x12, 0x66, 0xff,
        0xda, 0xf6, 0x9c, 0xbf, 0x11, 0x5f, 0x7b, 0xab, 0x14, 0xf3, 0xbc, 0x2f, 0x68, 0xd2, 0x5e,
        0x0e, 0x30,
    ],
    // 42c4accd12c4f59597925e1a08a7a90102608543809308d50ec427e118ba1493
    // C=NL, O=eMudhra BV, CN=EM DV TLS CA - G3B
    [
        0xeb, 0xed, 0x64, 0x75, 0xc2, 0xc2, 0xd8, 0x0f, 0xcb, 0x19, 0x9f, 0x3f, 0xe8, 0xdd, 0x6e,
        0x6b, 0x3c, 0xe6, 0x0b, 0x77, 0xeb, 0x15, 0xd4, 0xe4, 0x2c, 0x3d, 0xec, 0x0c, 0x6f, 0x5b,
        0x51, 0x05,
    ],
    // 9e39de2881273acc225a149c72ba3e0f51424963669ab633ee1dc7df5db067b4
    // C=NL, O=eMudhra BV, CN=EM OV CS CA - G3B
    [
        0xec, 0x4f, 0xfa, 0x1a, 0xd0, 0xac, 0x88, 0x08, 0x13, 0x14, 0xb7, 0xaa, 0xff, 0xef, 0x6a,
        0x91, 0xf9, 0x7c, 0xd5, 0x72, 0x91, 0xbb, 0x5b, 0xa6, 0x86, 0xc5, 0x41, 0x5f, 0x5e, 0xb4,
        0xf6, 0xb6,
    ],
    // 98b896625c0c230adeec3eb2cf6aad5001ecf9156a68644e82374ce5833bc25b
    // C=NL, O=eMudhra BV, CN=EM OV TLS CA - G3B
    [
        0x43, 0xbf, 0xfa, 0x19, 0xd6, 0xef, 0x65, 0x14, 0x51, 0xf6, 0x84, 0x1e, 0x01, 0x99, 0x31,
        0xe9, 0x6f, 0x6f, 0x2e, 0xae, 0xff, 0x28, 0xab, 0x4b, 0x6f, 0x1c, 0xe4, 0x57, 0x6d, 0xe2,
        0x71, 0x7b,
    ],
    // e7568fe6e12331f4fd7de61da4c7559d0f8eb192a218d4741a3ba75184333838
    // C=NL, O=eMudhra BV, CN=EM EV TLS CA - G3B
    [
        0xe0, 0x25, 0x4c, 0x7f, 0xcd, 0xc2, 0x65, 0xe2, 0xf0, 0xf8, 0xa4, 0x28, 0xda, 0xbb, 0x75,
        0xab, 0x4a, 0xe0, 0x39, 0xb4, 0x87, 0x2d, 0x62, 0xf5, 0xee, 0x57, 0xf0, 0x87, 0x7d, 0x5a,
        0x8a, 0x41,
    ],
];

enum SpkiCheck {
    Allowed,
    Blocked,
    Error,
}

fn spki_sha256(cert: &Cert) -> Option<[u8; 32]> {
    let spki = cert.spki().filter(|b| !b.is_empty())?;
    let mut sum = Sum::new(Alg::Sha256);
    sum.update(&spki);
    let (hash, len) = sum.finish();
    hash.get(..len)?.try_into().ok()
}

fn check_spki(cert: &Cert, extra: &[[u8; 32]]) -> SpkiCheck {
    let Some(digest) = spki_sha256(cert) else {
        return SpkiCheck::Error;
    };
    if BLOCKED_SPKIS.iter().chain(extra).any(|b| *b == digest) {
        SpkiCheck::Blocked
    } else {
        SpkiCheck::Allowed
    }
}

fn check_spkis(certs: &[Cert], extra: &[[u8; 32]]) -> (SpkiCheck, u32) {
    for (i, cert) in certs.iter().enumerate() {
        let res = check_spki(cert, extra);
        if !matches!(res, SpkiCheck::Allowed) {
            return (res, i as u32);
        }
    }
    (SpkiCheck::Allowed, 0)
}

owned!(XStore(c::X509_STORE), c::X509_STORE_free);
owned!(XCtx(c::X509_STORE_CTX), c::X509_STORE_CTX_free);
owned!(Stack(c::OPENSSL_STACK), c::OPENSSL_sk_free);

/// Certificates that are trusted, and lists of those that are not valid any more.
pub struct Store {
    x: XStore,
    certs: Vec<Cert>,
}

// SAFETY: aws-lc locks the store; a change needs `&mut`.
unsafe impl Send for Store {}
// SAFETY: as above.
unsafe impl Sync for Store {}

/// What the certificate is used for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    Server,
    Client,
}

/// The result of a check. `code` 0: the chain is good.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub code: i32,
    /// node's `authorizationError`.
    pub name: &'static str,
    pub message: &'static str,
    pub depth: u32,
}

impl Default for Store {
    fn default() -> Store {
        Store::new()
    }
}

impl Store {
    pub fn new() -> Store {
        // SAFETY: the result is ours. It is null only without memory, and then no other call works either.
        let x = unsafe {
            XStore(std::ptr::NonNull::new(c::X509_STORE_new()).unwrap_or_else(no_memory))
        };
        Store {
            x,
            certs: Vec::new(),
        }
    }

    pub fn add(&mut self, cert: &Cert) {
        // SAFETY: live objects; the store counts the certificate once more.
        unsafe { c::X509_STORE_add_cert(self.x.ptr(), cert.ptr()) };
        err::clear();
        self.certs.push(cert.clone());
    }

    /// With a list each certificate of a chain is looked up in one.
    pub fn add_crl(&mut self, crl: &Crl) {
        // SAFETY: live objects; the store counts the list once more.
        unsafe {
            c::X509_STORE_add_crl(self.x.ptr(), crl.0.ptr());
            let flags = c::X509_V_FLAG_CRL_CHECK | c::X509_V_FLAG_CRL_CHECK_ALL;
            c::X509_STORE_set_flags(self.x.ptr(), flags as _);
        }
        err::clear();
    }

    /// A certificate of the store that is no root may end a chain: `allowPartialTrustChain`.
    pub fn allow_partial(&mut self) {
        // SAFETY: a live object.
        unsafe { c::X509_STORE_set_flags(self.x.ptr(), c::X509_V_FLAG_PARTIAL_CHAIN as _) };
    }

    pub fn certs(&self) -> &[Cert] {
        &self.certs
    }

    /// A certificate of the store that issued `cert`.
    pub fn issuer_of(&self, cert: &Cert) -> Option<Cert> {
        self.certs.iter().find(|c| cert.is_issued_by(c)).cloned()
    }
}

fn no_memory() -> std::ptr::NonNull<c::X509_STORE> {
    std::process::abort()
}

/// Goes on after each problem: the last one is the result, as in node.
unsafe extern "C" fn go_on(_ok: c_int, _ctx: *mut c::X509_STORE_CTX) -> c_int {
    1
}

/// Checks the chain from `leaf` to a certificate of the store at the time `now_s`. The result also has the chain that
/// was built, the leaf first.
pub fn verify(
    store: &Store,
    leaf: &Cert,
    rest: &[Cert],
    now_s: i64,
    purpose: Purpose,
) -> (Verdict, Vec<Cert>) {
    verify_with_blocked(store, leaf, rest, now_s, purpose, &[])
}

fn verify_with_blocked(
    store: &Store,
    leaf: &Cert,
    rest: &[Cert],
    now_s: i64,
    purpose: Purpose,
    extra_blocked: &[[u8; 32]],
) -> (Verdict, Vec<Cert>) {
    let first = check(store, leaf, rest, now_s, (purpose, false), extra_blocked);
    // (a certificate that signs itself and is trusted needs no right to sign others: OpenSSL takes it, aws-lc does not.
    // The second check ends the chain at it; the time and the purpose count as before)
    let is_alone = matches!(
        first.0.code,
        c::X509_V_ERR_DEPTH_ZERO_SELF_SIGNED_CERT
            | c::X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT_LOCALLY
            | c::X509_V_ERR_UNABLE_TO_VERIFY_LEAF_SIGNATURE
    );
    if is_alone && leaf.names_itself() && store.certs.iter().any(|c| c.same(leaf)) {
        return check(store, leaf, rest, now_s, (purpose, true), extra_blocked);
    }
    first
}

fn check(
    store: &Store,
    leaf: &Cert,
    rest: &[Cert],
    now_s: i64,
    (purpose, is_partial): (Purpose, bool),
    extra_blocked: &[[u8; 32]],
) -> (Verdict, Vec<Cert>) {
    err::clear();
    let failed = || {
        let code = c::X509_V_ERR_OUT_OF_MEM;
        (Verdict::of(code, 0), vec![leaf.clone()])
    };
    // SAFETY: live objects, which outlive the context; the stack keeps plain pointers to certificates that `rest`
    // keeps alive; the callback has no state.
    let out = unsafe {
        let (Some(stack), Some(ctx)) = (
            Stack::of(c::OPENSSL_sk_new_null()),
            XCtx::of(c::X509_STORE_CTX_new()),
        ) else {
            return failed();
        };
        for cert in rest {
            c::OPENSSL_sk_push(stack.ptr(), cert.ptr().cast());
        }
        let p = ctx.ptr();
        let name = match purpose {
            Purpose::Server => c"ssl_server",
            Purpose::Client => c"ssl_client",
        };
        if c::X509_STORE_CTX_init(p, store.x.ptr(), leaf.ptr(), stack.ptr().cast()) != 1
            || c::X509_STORE_CTX_set_default(p, name.as_ptr()) != 1
        {
            return failed();
        }
        c::X509_STORE_CTX_set_time_posix(p, 0, now_s);
        c::X509_STORE_CTX_set_verify_cb(p, Some(go_on));
        if is_partial {
            c::X509_STORE_CTX_set_flags(p, c::X509_V_FLAG_PARTIAL_CHAIN as _);
        }
        let is_done = c::X509_verify_cert(p) == 1;
        let depth = u32::try_from(c::X509_STORE_CTX_get_error_depth(p)).unwrap_or(0);
        let code = match c::X509_STORE_CTX_get_error(p) {
            c::X509_V_OK if !is_done => c::X509_V_ERR_UNSPECIFIED,
            code => code,
        };
        let verdict = Verdict::of(code, depth);
        let chain = c::X509_STORE_CTX_get0_chain(p).cast::<c::OPENSSL_STACK>();
        let len = if chain.is_null() {
            0
        } else {
            c::OPENSSL_sk_num(chain)
        };
        let chain: Vec<Cert> = (0..len)
            .filter_map(|i| Cert::share(c::OPENSSL_sk_value(chain, i).cast()))
            .collect();
        (verdict, chain)
    };
    err::clear();
    let (mut verdict, chain) = match out {
        (verdict, chain) if chain.is_empty() => (verdict, vec![leaf.clone()]),
        out => out,
    };
    // Check the SPKI blocklist across both the built chain and peer-provided `rest` certificates,
    // reporting X509_V_ERR_CERT_REVOKED (23) regardless of what the trust store reported.
    let (mut spki_check, mut spki_depth) = check_spkis(&chain, extra_blocked);
    if matches!(spki_check, SpkiCheck::Allowed) {
        let (rest_check, rest_depth) = check_spkis(rest, extra_blocked);
        if !matches!(rest_check, SpkiCheck::Allowed) {
            spki_check = rest_check;
            spki_depth = rest_depth;
        }
    }
    match spki_check {
        SpkiCheck::Allowed => {}
        SpkiCheck::Blocked => {
            verdict = Verdict::of(c::X509_V_ERR_CERT_REVOKED, spki_depth);
        }
        SpkiCheck::Error => {
            verdict = Verdict::of(c::X509_V_ERR_UNSPECIFIED, spki_depth);
        }
    }
    (verdict, chain)
}

impl Verdict {
    fn of(code: c_int, depth: u32) -> Verdict {
        Verdict {
            code,
            name: name_of(code),
            message: match code {
                // (the words of OpenSSL 3, which a program of today looks for)
                c::X509_V_ERR_DEPTH_ZERO_SELF_SIGNED_CERT => "self-signed certificate",
                c::X509_V_ERR_SELF_SIGNED_CERT_IN_CHAIN => {
                    "self-signed certificate in certificate chain"
                }
                _ => verify_text(code),
            },
            depth,
        }
    }
}

/// node: `X509Pointer::ErrorCode`.
fn name_of(code: c_int) -> &'static str {
    match code {
        0 => "OK",
        c::X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT => "UNABLE_TO_GET_ISSUER_CERT",
        c::X509_V_ERR_UNABLE_TO_GET_CRL => "UNABLE_TO_GET_CRL",
        c::X509_V_ERR_UNABLE_TO_DECRYPT_CERT_SIGNATURE => "UNABLE_TO_DECRYPT_CERT_SIGNATURE",
        c::X509_V_ERR_UNABLE_TO_DECRYPT_CRL_SIGNATURE => "UNABLE_TO_DECRYPT_CRL_SIGNATURE",
        c::X509_V_ERR_UNABLE_TO_DECODE_ISSUER_PUBLIC_KEY => "UNABLE_TO_DECODE_ISSUER_PUBLIC_KEY",
        c::X509_V_ERR_CERT_SIGNATURE_FAILURE => "CERT_SIGNATURE_FAILURE",
        c::X509_V_ERR_CRL_SIGNATURE_FAILURE => "CRL_SIGNATURE_FAILURE",
        c::X509_V_ERR_CERT_NOT_YET_VALID => "CERT_NOT_YET_VALID",
        c::X509_V_ERR_CERT_HAS_EXPIRED => "CERT_HAS_EXPIRED",
        c::X509_V_ERR_CRL_NOT_YET_VALID => "CRL_NOT_YET_VALID",
        c::X509_V_ERR_CRL_HAS_EXPIRED => "CRL_HAS_EXPIRED",
        c::X509_V_ERR_ERROR_IN_CERT_NOT_BEFORE_FIELD => "ERROR_IN_CERT_NOT_BEFORE_FIELD",
        c::X509_V_ERR_ERROR_IN_CERT_NOT_AFTER_FIELD => "ERROR_IN_CERT_NOT_AFTER_FIELD",
        c::X509_V_ERR_ERROR_IN_CRL_LAST_UPDATE_FIELD => "ERROR_IN_CRL_LAST_UPDATE_FIELD",
        c::X509_V_ERR_ERROR_IN_CRL_NEXT_UPDATE_FIELD => "ERROR_IN_CRL_NEXT_UPDATE_FIELD",
        c::X509_V_ERR_OUT_OF_MEM => "OUT_OF_MEM",
        c::X509_V_ERR_DEPTH_ZERO_SELF_SIGNED_CERT => "DEPTH_ZERO_SELF_SIGNED_CERT",
        c::X509_V_ERR_SELF_SIGNED_CERT_IN_CHAIN => "SELF_SIGNED_CERT_IN_CHAIN",
        c::X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT_LOCALLY => "UNABLE_TO_GET_ISSUER_CERT_LOCALLY",
        c::X509_V_ERR_UNABLE_TO_VERIFY_LEAF_SIGNATURE => "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
        c::X509_V_ERR_CERT_CHAIN_TOO_LONG => "CERT_CHAIN_TOO_LONG",
        c::X509_V_ERR_CERT_REVOKED => "CERT_REVOKED",
        c::X509_V_ERR_INVALID_CA => "INVALID_CA",
        c::X509_V_ERR_PATH_LENGTH_EXCEEDED => "PATH_LENGTH_EXCEEDED",
        c::X509_V_ERR_INVALID_PURPOSE => "INVALID_PURPOSE",
        c::X509_V_ERR_CERT_UNTRUSTED => "CERT_UNTRUSTED",
        c::X509_V_ERR_CERT_REJECTED => "CERT_REJECTED",
        c::X509_V_ERR_HOSTNAME_MISMATCH => "HOSTNAME_MISMATCH",
        _ => "UNSPECIFIED",
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    fn test_cert(name: &str) -> Cert {
        let hex = include_str!("../../tests/data/pki.txt")
            .lines()
            .filter_map(|line| line.split_once(' '))
            .find(|(n, _)| *n == name)
            .unwrap()
            .1;
        let der: Vec<u8> = hex
            .as_bytes()
            .chunks(2)
            .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
            .collect();
        Cert::from_der(&der).unwrap()
    }

    #[test]
    fn blocked_spki_table_has_eight_unique_entries() {
        assert_eq!(BLOCKED_SPKIS.len(), 8);
        for (i, a) in BLOCKED_SPKIS.iter().enumerate() {
            assert_ne!(*a, [0u8; 32]);
            for b in &BLOCKED_SPKIS[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn blocked_spki_rejected_in_built_chain_and_peer_rest() {
        let (leaf, ca, other) = (test_cert("agent1"), test_cert("ca1"), test_cert("ca2"));
        let now = leaf.valid_time(false).unwrap() + 1000;
        let mut store = Store::new();
        store.add(&ca);

        // Baseline: valid chain is accepted.
        let (v, chain) = verify_with_blocked(&store, &leaf, &[], now, Purpose::Server, &[]);
        assert_eq!(v.code, 0);
        assert_eq!(v.name, "OK");
        assert_eq!(chain.len(), 2);

        // Blocking the leaf SPKI returns X509_V_ERR_CERT_REVOKED (23) at depth 0.
        let leaf_spki = spki_sha256(&leaf).unwrap();
        let (v, _) = verify_with_blocked(&store, &leaf, &[], now, Purpose::Server, &[leaf_spki]);
        assert_eq!(v.code, 23);
        assert_eq!(v.name, "CERT_REVOKED");
        assert_eq!(v.depth, 0);

        // Blocking the issuer SPKI in the built chain returns CERT_REVOKED at depth 1.
        let ca_spki = spki_sha256(&ca).unwrap();
        let (v, _) = verify_with_blocked(&store, &leaf, &[], now, Purpose::Server, &[ca_spki]);
        assert_eq!(v.code, 23);
        assert_eq!(v.name, "CERT_REVOKED");
        assert_eq!(v.depth, 1);

        // Blocking an extra peer-provided certificate in `rest` (unused by the built chain)
        // still returns CERT_REVOKED.
        let other_spki = spki_sha256(&other).unwrap();
        let (v, _) = verify_with_blocked(
            &store,
            &leaf,
            std::slice::from_ref(&other),
            now,
            Purpose::Server,
            &[other_spki],
        );
        assert_eq!(v.code, 23);
        assert_eq!(v.name, "CERT_REVOKED");

        // Even when the chain is untrusted, a blocked SPKI overrides the verdict to CERT_REVOKED.
        let empty_store = Store::new();
        let (v, _) = verify_with_blocked(
            &empty_store,
            &leaf,
            std::slice::from_ref(&other),
            now,
            Purpose::Server,
            &[other_spki],
        );
        assert_eq!(v.code, 23);
        assert_eq!(v.name, "CERT_REVOKED");
    }
}

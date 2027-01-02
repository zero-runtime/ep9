//! What is below `node:crypto` and `crypto.subtle`: hashes, ciphers, keys and their formats, signatures, certificates.
//! No JS, no IO and no threads here.
//!
//! ```text
//!  crates/ep9_rt/src/node/crypto/   JS objects, arguments, errors, the pool
//!        │ Alg, Sum, Hmac, Crypter, Arc<KeyData>, Cert, OsslError
//!  digest, mac, kdf, keccak, blake2, old_hashes, der, reject   own code, no unsafe
//!  key, pki                                            the forms that others share
//!        │
//!  ffi/   the only unsafe code: each file wraps one part of aws-lc (a fork of BoringSSL; C and assembly)
//! ```
//!
//! A hash, an HMAC, an HKDF and a PBKDF2 stay in Rust: for 64 bytes a call over the border with its checks and its
//! allocation costs more than the hash. The large numbers, the curves, the AEADs and all formats of keys and
//! certificates are those of aws-lc, because node's own results are the results of these functions.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::unreachable
    )
)]
#![deny(unsafe_code)]

mod blake2;
mod der;
pub mod digest;
pub mod error;
mod ffi;
pub mod kdf;
pub mod keccak;
pub mod key;
pub mod mac;
mod old_hashes;
pub mod pki;
mod reject;
pub mod wiped;

pub use ffi::bn as prime;
pub use ffi::{cipher, dh, ec, gen_key as new_key, kem, pkcs12, rsa, sign, x509};

//! Certificates and keys for TLS: what `ep9_tls` and `node:tls` use of this crate.

pub use crate::error::OsslError;
pub use crate::ffi::dh::bits_of_pem as dh_bits;
pub use crate::ffi::store::{Purpose, Store, Verdict, verify};
pub use crate::ffi::x509::{
    Cert, Crl, certs_from_pem, chain_from_pem, crls_from_pem, roots_from_pem,
};
use crate::ffi::{pkcs12, pkey::Pkey};
use crate::key::{Encoding, KeyData};
pub use crate::wiped::Wiped;

fn pkcs8(key: &KeyData) -> Result<Wiped, OsslError> {
    key.write_private(Encoding::Pkcs8, false, None)
}

/// A private key of PEM text or DER bytes (PKCS1, SEC1, PKCS8, with a passphrase or not) as the bytes of PKCS8.
pub fn private_key_pkcs8(input: &[u8], passphrase: Option<&[u8]>) -> Result<Wiped, OsslError> {
    Pkey::pkcs8_of_text(input, passphrase)
}

/// What a PKCS #12 file has.
#[derive(Default)]
pub struct P12 {
    /// The private key as the bytes of PKCS8.
    pub key: Option<Wiped>,
    pub cert: Option<Cert>,
    pub chain: Vec<Cert>,
}

/// Reads a PKCS #12 file. No passphrase is the empty one.
pub fn pkcs12(der: &[u8], passphrase: Option<&[u8]>) -> Result<P12, OsslError> {
    let all =
        pkcs12::read(der, Some(passphrase.unwrap_or_default())).map_err(
            |problem| match problem {
                pkcs12::Problem::NotRecognized(e) | pkcs12::Problem::Failed(e) => e,
            },
        )?;
    Ok(P12 {
        key: match &all.key {
            Some(key) => Some(pkcs8(key)?),
            None => None,
        },
        cert: all.cert,
        chain: all.chain,
    })
}

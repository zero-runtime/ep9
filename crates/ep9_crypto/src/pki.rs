//! Certificates and keys for TLS: what `ep9_tls` and `node:tls` use of this crate.

pub use crate::error::OsslError;
use crate::ffi::pkcs12;
pub use crate::ffi::store::{Purpose, Store, Verdict, verify};
pub use crate::ffi::x509::{Cert, Crl, certs_from_pem, crls_from_pem};
use crate::key::{Encoding, KeyData, ReadError};
use crate::wiped::Wiped;

fn pkcs8(key: &KeyData) -> Result<Wiped, OsslError> {
    key.write_private(Encoding::Pkcs8, false, None)
}

/// A private key of PEM text or DER bytes (PKCS1, SEC1, PKCS8, with a passphrase or not) as the bytes of PKCS8.
pub fn private_key_pkcs8(input: &[u8], passphrase: Option<&[u8]>) -> Result<Wiped, OsslError> {
    let problem = |e: ReadError| match e {
        ReadError::Failed(e) if !e.message.is_empty() => *e,
        ReadError::NeedPassphrase => OsslError {
            code: "ERR_MISSING_PASSPHRASE".into(),
            ..OsslError::plain("Passphrase required for encrypted key")
        },
        _ => OsslError::plain("Failed to read private key"),
    };
    let is_der = input.first() == Some(&crate::der::SEQUENCE);
    let key = match is_der {
        false => KeyData::read_private(input, Encoding::Pkcs8, true, passphrase),
        true => KeyData::read_private(input, Encoding::Pkcs8, false, passphrase)
            .or_else(|e| KeyData::read_private(input, Encoding::Pkcs1, false, None).map_err(|_| e)),
    };
    let key = key.map_err(problem)?;
    pkcs8(&key)
}

/// What a PKCS #12 file has.
#[derive(Default)]
pub struct P12 {
    /// The private key as the bytes of PKCS8.
    pub key: Option<Wiped>,
    pub cert: Option<Cert>,
    pub chain: Vec<Cert>,
}

/// Reads a PKCS #12 file.
pub fn pkcs12(der: &[u8], passphrase: Option<&[u8]>) -> Result<P12, OsslError> {
    let all = pkcs12::read(der, passphrase).map_err(|problem| match problem {
        pkcs12::Problem::NotRecognized(e) | pkcs12::Problem::Failed(e) => e,
    })?;
    Ok(P12 {
        key: match &all.key {
            Some(key) => Some(pkcs8(key)?),
            None => None,
        },
        cert: all.cert,
        chain: all.chain,
    })
}

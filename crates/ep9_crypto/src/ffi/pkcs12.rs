//! PKCS #12: a key and its certificates in one file.

use std::sync::Arc;

use super::err::OsslError;
use super::pkey::{Evp, Pkey};
use super::x509::{Cert, X509, c_passphrase};
use super::{Bio, c, err};
use crate::key::KeyData;

owned!(Pkcs12(c::PKCS12), c::PKCS12_free);

/// What is in the file.
#[derive(Default)]
pub struct Bundle {
    pub key: Option<Arc<KeyData>>,
    pub cert: Option<Cert>,
    pub chain: Vec<Cert>,
}

/// Why it is not read.
#[derive(Clone, Debug)]
pub enum Problem {
    /// The bytes are no PKCS #12 structure.
    NotRecognized(OsslError),
    Failed(OsslError),
}

fn incorrect_password() -> OsslError {
    let mut e = OsslError::made(c::ERR_LIB_PKCS8, c::PKCS8_R_INCORRECT_PASSWORD);
    e.code = "ERR_OSSL_INCORRECT_PASSWORD".into();
    e
}

/// The first error. The library has no texts for its own library number of PKCS#12.
fn failed(text: &'static str) -> OsslError {
    let (library, reason) = err::parts(err::peek());
    if (library, reason) != (c::ERR_LIB_PKCS12, c::PKCS12_R_MAC_VERIFY_FAILURE) {
        return OsslError::first(text);
    }
    incorrect_password()
}

/// Reads the file. A passphrase has no zero byte.
pub fn read(bytes: &[u8], passphrase: Option<&[u8]>) -> Result<Bundle, Problem> {
    err::clear();
    let text = "Unable to parse PKCS#12 data";
    let bad = || Problem::NotRecognized(OsslError::first(text));
    let bio = Bio::of_bytes(bytes).ok_or_else(bad)?;
    // SAFETY: live objects; the key, the certificate and the stack with its certificates are ours after a 1.
    unsafe {
        let p12 = Pkcs12::of(c::d2i_PKCS12_bio(bio.ptr(), std::ptr::null_mut())).ok_or_else(bad)?;
        let pass = match passphrase {
            Some(pass) => match c_passphrase(pass) {
                Some(pass) => Some(pass),
                None => {
                    return Err(match bytes.first() == Some(&crate::der::SEQUENCE) {
                        true => Problem::Failed(incorrect_password()),
                        false => bad(),
                    });
                }
            },
            None => None,
        };
        let pass = pass
            .as_ref()
            .map_or(std::ptr::null(), |p| p.as_ptr().cast());
        let (mut key, mut cert) = (std::ptr::null_mut(), std::ptr::null_mut());
        let mut chain = std::ptr::null_mut();
        let done =
            c::PKCS12_parse(p12.ptr(), pass, &raw mut key, &raw mut cert, &raw mut chain) == 1;
        if !done {
            let is_bad = err::parts(err::peek()) == (c::ERR_LIB_PKCS8, c::PKCS8_R_BAD_PKCS12_DATA);
            return Err(match is_bad {
                true => bad(),
                false => Problem::Failed(failed(text)),
            });
        }
        let stack = chain.cast::<c::OPENSSL_STACK>();
        let len = match stack.is_null() {
            true => 0,
            false => c::OPENSSL_sk_num(stack),
        };
        let chain = (0..len)
            .filter_map(|i| X509::of(c::OPENSSL_sk_value(stack, i).cast()))
            .map(Cert::of)
            .collect();
        if !stack.is_null() {
            c::OPENSSL_sk_free(stack);
        }
        err::clear();
        Ok(Bundle {
            key: Evp::of(key)
                .and_then(Pkey::of_evp)
                .map(|key| KeyData::of(key, true)),
            cert: X509::of(cert).map(Cert::of),
            chain,
        })
    }
}

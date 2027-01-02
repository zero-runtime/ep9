// Ported for ep9 from Node.js src/crypto/crypto_util.cc (v24.22.1).

//! The error queue of aws-lc as the errors of node (`src/crypto/crypto_util.cc`: `ThrowCryptoError`, `Decorate`).

use std::ffi::c_char;

use super::{c, fixed_text};

/// An error with what node puts on the error object. An empty text: that property is not there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OsslError {
    /// `ERR_OSSL_...`.
    pub code: Box<str>,
    pub message: String,
    pub library: &'static str,
    pub reason: Box<str>,
    pub function: &'static str,
    /// `opensslErrorStack`.
    pub stack: Vec<String>,
}

/// Forgets the errors of the thread.
pub(crate) fn clear() {
    // SAFETY: a plain call.
    unsafe { c::ERR_clear_error() };
}

/// The line of OpenSSL for the error `code`.
fn line(code: u32) -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the function writes at most this many bytes, with a zero at the end.
    unsafe { c::ERR_error_string_n(code, buf.as_mut_ptr().cast::<c_char>(), buf.len()) };
    let end = buf.iter().position(|b| *b == 0).unwrap_or(0);
    String::from_utf8_lossy(buf.get(..end).unwrap_or_default()).into_owned()
}

/// The first error of the queue, or 0.
pub(crate) fn peek() -> u32 {
    // SAFETY: a plain call.
    unsafe { c::ERR_peek_error() }
}

/// The most recent error of the queue, or 0.
pub(crate) fn peek_last() -> u32 {
    // SAFETY: a plain call.
    unsafe { c::ERR_peek_last_error() }
}

/// The library and the reason of an error.
pub(crate) fn parts(code: u32) -> (i32, i32) {
    ((code >> 24 & 0xff) as i32, (code & 0xfff) as i32)
}

/// The names of the libraries in a code of node (`OSSL_ERROR_CODES_MAP`).
fn library_part(library: i32) -> &'static str {
    match library {
        c::ERR_LIB_SYS => "SYS_",
        c::ERR_LIB_BN => "BN_",
        c::ERR_LIB_RSA => "RSA_",
        c::ERR_LIB_DH => "DH_",
        c::ERR_LIB_EVP => "EVP_",
        c::ERR_LIB_BUF => "BUF_",
        c::ERR_LIB_OBJ => "OBJ_",
        c::ERR_LIB_PEM => "PEM_",
        c::ERR_LIB_DSA => "DSA_",
        c::ERR_LIB_X509 => "X509_",
        c::ERR_LIB_ASN1 => "ASN1_",
        c::ERR_LIB_CONF => "CONF_",
        c::ERR_LIB_CRYPTO => "CRYPTO_",
        c::ERR_LIB_EC => "EC_",
        c::ERR_LIB_BIO => "BIO_",
        c::ERR_LIB_PKCS7 => "PKCS7_",
        c::ERR_LIB_X509V3 => "X509V3_",
        c::ERR_LIB_RAND => "RAND_",
        c::ERR_LIB_ENGINE => "ENGINE_",
        c::ERR_LIB_OCSP => "OCSP_",
        c::ERR_LIB_UI => "UI_",
        c::ERR_LIB_COMP => "COMP_",
        c::ERR_LIB_ECDSA => "ECDSA_",
        c::ERR_LIB_ECDH => "ECDH_",
        c::ERR_LIB_HMAC => "HMAC_",
        c::ERR_LIB_USER => "USER_",
        _ => "",
    }
}

impl OsslError {
    /// An error with a text alone.
    pub fn plain(message: impl Into<String>) -> OsslError {
        OsslError {
            message: message.into(),
            ..OsslError::default()
        }
    }

    /// The error `reason` of the library `library`, for a check that is done here in place of the library.
    pub(crate) fn made(library: i32, reason: i32) -> OsslError {
        clear();
        OsslError::of((library as u32) << 24 | reason as u32, "")
    }

    /// node: `ThrowCryptoError(env, ERR_peek_error(), message)`: the first error is in the stack too. The queue is
    /// empty after it.
    pub(crate) fn peeked(message: &str) -> OsslError {
        let code = peek();
        OsslError::of(code, message)
    }

    /// node: `ThrowCryptoError(env, ERR_get_error(), message)`: the first error is not in the stack.
    pub(crate) fn first(message: &str) -> OsslError {
        // SAFETY: a plain call.
        let code = unsafe { c::ERR_get_error() };
        OsslError::of(code, message)
    }

    /// The error that came last, with no stack.
    pub(crate) fn newest(message: &str) -> OsslError {
        let mut newest = 0;
        loop {
            // SAFETY: a plain call.
            match unsafe { c::ERR_get_error() } {
                0 => return OsslError::of(newest, message),
                code => newest = code,
            }
        }
    }

    /// The error `code` with the rest of the queue. 0: the text alone.
    fn of(code: u32, message: &str) -> OsslError {
        let mut stack = Vec::new();
        loop {
            // SAFETY: a plain call.
            match unsafe { c::ERR_get_error() } {
                0 => break,
                code => stack.push(line(code)),
            }
        }
        stack.reverse();
        if code == 0 {
            return OsslError {
                stack,
                ..OsslError::plain(message)
            };
        }
        // SAFETY: the functions give names in tables of the library, or null.
        let (library, reason, function) = unsafe {
            (
                fixed_text(c::ERR_lib_error_string(code)).unwrap_or_default(),
                fixed_text(c::ERR_reason_error_string(code)).unwrap_or_default(),
                fixed_text(c::ERR_func_error_string(code)).unwrap_or_default(),
            )
        };
        let number = parts(code).0;
        let code_text = match (reason, number) {
            ("", _) => String::new(),
            _ => {
                let name = reason.replace(' ', "_").to_ascii_uppercase();
                match number == c::ERR_LIB_SSL {
                    true => format!("ERR_SSL_{name}"),
                    false => format!("ERR_OSSL_{}{name}", library_part(number)),
                }
            }
        };
        OsslError {
            code: code_text.into(),
            message: line(code),
            library,
            reason: reason.into(),
            function,
            stack,
        }
    }
}

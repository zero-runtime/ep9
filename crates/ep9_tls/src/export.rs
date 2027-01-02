//! `exportKeyingMaterial`: RFC 8446 section 7.5 for TLS 1.3, RFC 5705 for TLS 1.2.
//!
//! rustls has this for its buffered connections only. What it needs is in the key log, which we get in any case: the
//! exporter secret of TLS 1.3, and the random number of the client with the master secret of TLS 1.2. The random number
//! of the server stands open in the ServerHello.

use aws_lc_rs::{digest, hmac};

use crate::errors::TlsError;
use crate::pki::Wiped;

/// Why `TlsEngine::export` failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportError {
    /// The handshake is not established yet.
    NotEstablished,
    /// OpenSSL-style SSL error (for example, TLS 1.3 length exceeds `255 * hash_len`).
    Ssl(TlsError),
}

/// The secret of a connection, out of the key log.
pub(crate) enum Secret {
    V13(Wiped),
    V12 {
        client_random: [u8; 32],
        master: Wiped,
    },
}

impl Secret {
    /// The secret in a line of the key log, if it is one that an export needs.
    pub(crate) fn of(label: &str, client_random: &[u8], secret: &[u8]) -> Option<Secret> {
        match label {
            "EXPORTER_SECRET" => Some(Secret::V13(Wiped::from(secret))),
            "CLIENT_RANDOM" => Some(Secret::V12 {
                client_random: client_random.try_into().ok()?,
                master: Wiped::from(secret),
            }),
            _ => None,
        }
    }
}

/// The random number of the server in the records that start with a ServerHello. A peer may cut the message into records
/// of any size.
pub(crate) fn server_random(mut wire: &[u8]) -> Option<[u8; 32]> {
    // kind (1) length (3) version (2) random (32)
    const HEAD: usize = 38;
    let mut head: Vec<u8> = Vec::with_capacity(HEAD);
    while let Some((&[0x16, _, _, a, b], rest)) = wire.split_first_chunk::<5>() {
        let (body, rest) = rest.split_at_checked(usize::from(u16::from_be_bytes([a, b])))?;
        head.extend(body.iter().take(HEAD - head.len()));
        if head.len() == HEAD {
            break;
        }
        wire = rest;
    }
    let is_hello = head.first() == Some(&2);
    head.get(6..HEAD)?.try_into().ok().filter(|_| is_hello)
}

/// Validates export arguments before allocating any output buffer.
pub(crate) fn validate(
    secret: &Secret,
    is_sha384: bool,
    label: &[u8],
    context: Option<&[u8]>,
    len: usize,
) -> Result<(), ExportError> {
    match secret {
        Secret::V13(_) => {
            let hash_len = if is_sha384 {
                digest::SHA384.output_len()
            } else {
                digest::SHA256.output_len()
            };
            if label.len().saturating_add(6) > usize::from(u8::MAX) {
                return Err(ExportError::Ssl(TlsError::of("TLS_ILLEGAL_EXPORTER_LABEL")));
            }
            if len > 255 * hash_len || u16::try_from(len).is_err() {
                return Err(ExportError::Ssl(TlsError::of("INTERNAL_ERROR")));
            }
            Ok(())
        }
        Secret::V12 { .. } => {
            if let Some(ctx) = context
                && u16::try_from(ctx.len()).is_err()
            {
                return Err(ExportError::Ssl(TlsError::of("PASSED_INVALID_ARGUMENT")));
            }
            Ok(())
        }
    }
}

/// Fills `to` with the keying material for `label` and `context`. Wipes `to` on error.
pub(crate) fn export(
    secret: &Secret,
    server_random: &[u8; 32],
    is_sha384: bool,
    label: &[u8],
    context: Option<&[u8]>,
    to: &mut [u8],
) -> Result<(), ExportError> {
    validate(secret, is_sha384, label, context, to.len())?;
    let (mac, hash) = if is_sha384 {
        (hmac::HMAC_SHA384, &digest::SHA384)
    } else {
        (hmac::HMAC_SHA256, &digest::SHA256)
    };
    let done = match secret {
        Secret::V13(secret) => {
            // derive: the secret for the label with the hash of nothing; then "exporter" with the hash of the context
            let len = hash.output_len();
            let mut derived = Wiped::new(len);
            let empty = digest::digest(hash, &[]);
            expand_label(mac, secret, label, empty.as_ref(), &mut derived).and_then(|()| {
                let context = digest::digest(hash, context.unwrap_or_default());
                expand_label(mac, &derived, b"exporter", context.as_ref(), to)
            })
        }
        Secret::V12 {
            client_random,
            master,
        } => {
            let mut seed = [label, client_random, server_random].concat();
            if let Some(context) = context {
                let Ok(clen) = u16::try_from(context.len()) else {
                    return Err(ExportError::Ssl(TlsError::of("PASSED_INVALID_ARGUMENT")));
                };
                seed.extend_from_slice(&clen.to_be_bytes());
                seed.extend_from_slice(context);
            }
            let key = hmac::Key::new(mac, master);
            let mut a = hmac::sign(&key, &seed);
            let mut input = Vec::with_capacity(hash.output_len() + seed.len());
            let mut ok = Some(());
            for part in to.chunks_mut(hash.output_len()) {
                input.clear();
                input.extend_from_slice(a.as_ref());
                input.extend_from_slice(&seed);
                let out = hmac::sign(&key, &input);
                let Some(slice) = out.as_ref().get(..part.len()) else {
                    ok = None;
                    break;
                };
                part.copy_from_slice(slice);
                a = hmac::sign(&key, a.as_ref());
            }
            ep9_crypto::wiped::wipe(&mut input);
            ok
        }
    };
    match done {
        Some(()) => Ok(()),
        None => {
            ep9_crypto::wiped::wipe(to);
            Err(ExportError::Ssl(TlsError::of("INTERNAL_ERROR")))
        }
    }
}

/// `HKDF-Expand-Label` of TLS 1.3.
fn expand_label(
    mac: hmac::Algorithm,
    secret: &[u8],
    label: &[u8],
    context: &[u8],
    to: &mut [u8],
) -> Option<()> {
    let size = mac.digest_algorithm().output_len();
    if to.len() > 255 * size {
        return None;
    }
    let mut info = u16::try_from(to.len()).ok()?.to_be_bytes().to_vec();
    info.push(u8::try_from(label.len() + 6).ok()?);
    info.extend_from_slice(b"tls13 ");
    info.extend_from_slice(label);
    info.push(u8::try_from(context.len()).ok()?);
    info.extend_from_slice(context);
    let key = hmac::Key::new(mac, secret);
    let mut last = Wiped::new(0);
    let mut input = Vec::with_capacity(size + info.len() + 1);
    for (i, part) in to.chunks_mut(size).enumerate() {
        let Some(n) = u8::try_from(i + 1).ok() else {
            ep9_crypto::wiped::wipe(&mut input);
            return None;
        };
        input.clear();
        input.extend_from_slice(&last);
        input.extend_from_slice(&info);
        input.push(n);
        let tag = hmac::sign(&key, &input);
        last = Wiped::from(tag.as_ref());
        let Some(slice) = last.get(..part.len()) else {
            ep9_crypto::wiped::wipe(&mut input);
            return None;
        };
        part.copy_from_slice(slice);
    }
    ep9_crypto::wiped::wipe(&mut input);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls13_export_validates_cap_before_allocation() {
        let s = Secret::V13(Wiped::from(&[7u8; 48][..]));
        // SHA-384: 255 * 48 = 12240
        assert!(validate(&s, true, b"label", None, 12240).is_ok());
        assert_eq!(
            validate(&s, true, b"label", None, 12241),
            Err(ExportError::Ssl(TlsError::of("INTERNAL_ERROR")))
        );
        // 512 MiB rejected before allocating
        assert_eq!(
            validate(&s, true, b"label", None, 512 * 1024 * 1024),
            Err(ExportError::Ssl(TlsError::of("INTERNAL_ERROR")))
        );
        // SHA-256: 255 * 32 = 8160
        let s256 = Secret::V13(Wiped::from(&[3u8; 32][..]));
        assert!(validate(&s256, false, b"label", None, 8160).is_ok());
        assert_eq!(
            validate(&s256, false, b"label", None, 8161),
            Err(ExportError::Ssl(TlsError::of("INTERNAL_ERROR")))
        );
        // Overlong label rejected
        let long_label = vec![b'a'; 250];
        assert_eq!(
            validate(&s256, false, &long_label, None, 16),
            Err(ExportError::Ssl(TlsError::of("TLS_ILLEGAL_EXPORTER_LABEL")))
        );
        // Actual export at boundary succeeds
        let mut out = Wiped::new(12240);
        assert!(export(&s, &[0u8; 32], true, b"label", None, &mut out).is_ok());
        assert!(out.iter().any(|&b| b != 0));
    }

    #[test]
    fn tls12_export_validates_context_len() {
        let s = Secret::V12 {
            client_random: [1u8; 32],
            master: Wiped::from(&[2u8; 48][..]),
        };
        let huge_ctx = vec![0u8; 65536];
        assert_eq!(
            validate(&s, false, b"label", Some(&huge_ctx), 16),
            Err(ExportError::Ssl(TlsError::of("PASSED_INVALID_ARGUMENT")))
        );
        let mut out = Wiped::new(12241);
        assert!(export(&s, &[3u8; 32], false, b"label", None, &mut out).is_ok());
    }
}

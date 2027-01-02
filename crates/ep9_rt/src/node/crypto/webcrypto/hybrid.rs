// Ported for ep9 from Node.js lib/internal/crypto/kem_hybrids.js (v24.22.1).

//! The hybrids of ML-KEM and a curve: `MLKEM768-P256`, `MLKEM768-X25519`, `MLKEM1024-P384`.
//!
//! ```text
//!  seed (32 bytes) ─ SHAKE256 ─► seed of ML-KEM (64) | bytes for the scalar of the curve
//!  public key  = ML-KEM public key | point          sealed text = ML-KEM text | point of a new key pair
//!  shared key  = SHA3-256(ML-KEM secret | curve secret | point of the new pair | point of the key | label)
//! ```

use std::sync::Arc;

use ep9_crypto::digest::{Alg, Sum};
use ep9_crypto::key::{Curve, KeyData, KeyType};
use ep9_crypto::wiped::Wiped;
use ep9_crypto::{keccak, kem, new_key, sign};

use super::algs::AlgName;
use super::key::{CryptoKeyData, KeyAlgorithm};

pub(super) const SEED: usize = 32;
const PQ_SEED: usize = 64;

/// The sizes and the kinds of a hybrid.
struct Form {
    pq: KeyType,
    pq_key: usize,
    pq_text: usize,
    /// `None`: X25519.
    curve: Option<Curve>,
    point: usize,
    scalar: usize,
    /// The bytes from which the scalar comes.
    random: usize,
    label: &'static [u8],
}

fn form(name: AlgName) -> Option<Form> {
    Some(match name {
        AlgName::Kem768P256 => Form {
            pq: KeyType::MlKem768,
            pq_key: 1184,
            pq_text: 1088,
            curve: Some(Curve::P256),
            point: 65,
            scalar: 32,
            random: 128,
            label: b"MLKEM768-P256",
        },
        AlgName::Kem768X25519 => Form {
            pq: KeyType::MlKem768,
            pq_key: 1184,
            pq_text: 1088,
            curve: None,
            point: 32,
            scalar: 32,
            random: 32,
            label: b"\\.//^\\",
        },
        AlgName::Kem1024P384 => Form {
            pq: KeyType::MlKem1024,
            pq_key: 1568,
            pq_text: 1568,
            curve: Some(Curve::P384),
            point: 97,
            scalar: 48,
            random: 48,
            label: b"MLKEM1024-P384",
        },
        _ => return None,
    })
}

pub(super) fn is_hybrid(name: AlgName) -> bool {
    form(name).is_some()
}

impl Form {
    /// The private key of the curve from random bytes: the first scalar that is one.
    fn scalar_key(&self, random: &[u8]) -> Option<Arc<KeyData>> {
        match self.curve {
            None => KeyData::from_raw_private(KeyType::X25519, random),
            Some(curve) => random
                .chunks_exact(self.scalar)
                .find_map(|scalar| KeyData::new_ec_private(curve, scalar)),
        }
    }

    fn point_key(&self, point: &[u8]) -> Option<Arc<KeyData>> {
        match self.curve {
            None => KeyData::from_raw_public(KeyType::X25519, point),
            // (a short form of a point is no key here)
            Some(curve) => match point.first() {
                Some(4) => KeyData::new_ec_public(curve, point),
                _ => None,
            },
        }
    }
}

/// The public key as bytes.
pub(super) fn raw_public(key: &CryptoKeyData) -> Option<Vec<u8>> {
    let mut out = key.key.raw_public(false)?;
    out.extend(key.second.as_ref()?.raw_public(false)?);
    Some(out)
}

fn with(
    name: AlgName,
    keys: (Arc<KeyData>, Arc<KeyData>),
    seed: Option<Wiped>,
    usages: u16,
    is_extractable: bool,
) -> CryptoKeyData {
    let alg = KeyAlgorithm::plain(name);
    CryptoKeyData {
        second: Some(keys.1),
        seed,
        ..CryptoKeyData::new(keys.0, alg, usages, is_extractable)
    }
}

/// The public key from its bytes.
pub(super) fn public(
    name: AlgName,
    bytes: &[u8],
    usages: u16,
    is_extractable: bool,
) -> Option<CryptoKeyData> {
    let form = form(name).filter(|form| bytes.len() == form.pq_key + form.point)?;
    let (pq, point) = bytes.split_at_checked(form.pq_key)?;
    let keys = (
        KeyData::from_raw_public(form.pq, pq)?,
        form.point_key(point)?,
    );
    Some(with(name, keys, None, usages, is_extractable))
}

/// The private key from its seed.
pub(super) fn private(
    name: AlgName,
    seed: &[u8],
    usages: u16,
    is_extractable: bool,
) -> Option<CryptoKeyData> {
    let form = form(name).filter(|_| seed.len() == SEED)?;
    let mut all = Wiped::new(PQ_SEED + form.random);
    keccak::cshake(true, b"", b"", seed, &mut all);
    let (pq, random) = all.split_at_checked(PQ_SEED)?;
    let keys = (KeyData::from_seed(form.pq, pq)?, form.scalar_key(random)?);
    let seed = Some(Wiped::from(seed));
    Some(with(name, keys, seed, usages, is_extractable))
}

fn shared_key(form: &Form, parts: [&[u8]; 4]) -> Wiped {
    let mut sum = Sum::new(Alg::Sha3_256);
    for part in parts {
        sum.update(part);
    }
    sum.update(form.label);
    sum.finish_wiped()
}

/// A new shared key and its sealed text for the public key `key`.
pub(super) fn encapsulate(key: &CryptoKeyData) -> Option<(Wiped, Vec<u8>)> {
    let form = form(key.alg.name)?;
    let group = key.second.as_ref()?;
    let (pq_secret, mut sealed) = kem::encapsulate(&key.key)?;
    let mut random = Wiped::new(form.random);
    if !new_key::random(&mut random) {
        return None;
    }
    let own = form.scalar_key(&random)?;
    let point = own.raw_public(false)?;
    let secret = sign::derive(&own, group).ok()?;
    let theirs = group.raw_public(false)?;
    let shared = shared_key(&form, [&pq_secret, &secret, &point, &theirs]);
    sealed.extend(point);
    Some((shared, sealed))
}

/// The shared key of a sealed text. `None`: the text is none for this key.
pub(super) fn decapsulate(key: &CryptoKeyData, sealed: &[u8]) -> Option<Wiped> {
    let form = form(key.alg.name).filter(|form| sealed.len() == form.pq_text + form.point)?;
    let group = key.second.as_ref()?;
    let (pq_text, point) = sealed.split_at_checked(form.pq_text)?;
    let theirs = form.point_key(point)?;
    let pq_secret = kem::decapsulate(&key.key, pq_text)?;
    let secret = sign::derive(group, &theirs).ok()?;
    let own = group.raw_public(false)?;
    Some(shared_key(&form, [&pq_secret, &secret, point, &own]))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn a_sealed_key_opens() {
        for name in [
            AlgName::Kem768P256,
            AlgName::Kem768X25519,
            AlgName::Kem1024P384,
        ] {
            let own = private(name, &[7; SEED], 0, true).unwrap();
            let bytes = raw_public(&own).unwrap();
            let theirs = public(name, &bytes, 0, true).unwrap();
            let (shared, mut sealed) = encapsulate(&theirs).unwrap();
            assert_eq!(shared.len(), 32);
            assert_eq!(decapsulate(&own, &sealed), Some(shared.clone()));
            sealed[0] ^= 1;
            assert_ne!(decapsulate(&own, &sealed), Some(shared));
            assert!(public(name, &bytes[1..], 0, true).is_none());
        }
    }
}

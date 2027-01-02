//! A key of `node:crypto`: the form that `KeyObject`, `CryptoKey` and the threads of the pool share.

use std::sync::Arc;

use crate::digest::Alg;
use crate::error::OsslError;
use crate::ffi::c;
pub use crate::ffi::pkey::Parts;
use crate::ffi::pkey::{Pkey, nid_of_name};
use crate::wiped::Wiped;

/// What an asymmetric key is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyType {
    Rsa,
    RsaPss,
    Dsa,
    Dh,
    Ec,
    Ed25519,
    X25519,
    MlKem512,
    MlKem768,
    MlKem1024,
    MlDsa44,
    MlDsa65,
    MlDsa87,
}

impl KeyType {
    const ALL: [KeyType; 13] = [
        KeyType::Rsa,
        KeyType::RsaPss,
        KeyType::Dsa,
        KeyType::Dh,
        KeyType::Ec,
        KeyType::Ed25519,
        KeyType::X25519,
        KeyType::MlKem512,
        KeyType::MlKem768,
        KeyType::MlKem1024,
        KeyType::MlDsa44,
        KeyType::MlDsa65,
        KeyType::MlDsa87,
    ];

    /// `keyObject.asymmetricKeyType`.
    pub fn name(self) -> &'static str {
        match self {
            KeyType::Rsa => "rsa",
            KeyType::RsaPss => "rsa-pss",
            KeyType::Dsa => "dsa",
            KeyType::Dh => "dh",
            KeyType::Ec => "ec",
            KeyType::Ed25519 => "ed25519",
            KeyType::X25519 => "x25519",
            KeyType::MlKem512 => "ml-kem-512",
            KeyType::MlKem768 => "ml-kem-768",
            KeyType::MlKem1024 => "ml-kem-1024",
            KeyType::MlDsa44 => "ml-dsa-44",
            KeyType::MlDsa65 => "ml-dsa-65",
            KeyType::MlDsa87 => "ml-dsa-87",
        }
    }

    pub fn of_name(name: &str) -> Option<KeyType> {
        KeyType::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// The name in a JWK (`crv` of an OKP key, `alg` of an AKP key) and of webcrypto.
    pub fn web_name(self) -> Option<&'static str> {
        Some(match self {
            KeyType::Ed25519 => "Ed25519",
            KeyType::X25519 => "X25519",
            KeyType::MlKem512 => "ML-KEM-512",
            KeyType::MlKem768 => "ML-KEM-768",
            KeyType::MlKem1024 => "ML-KEM-1024",
            KeyType::MlDsa44 => "ML-DSA-44",
            KeyType::MlDsa65 => "ML-DSA-65",
            KeyType::MlDsa87 => "ML-DSA-87",
            _ => return None,
        })
    }

    pub fn of_web_name(name: &str) -> Option<KeyType> {
        KeyType::ALL
            .into_iter()
            .find(|kind| kind.web_name() == Some(name))
    }

    pub(crate) fn nid(self) -> i32 {
        match self {
            KeyType::Rsa | KeyType::RsaPss => c::EVP_PKEY_RSA,
            KeyType::Dsa => c::EVP_PKEY_DSA,
            KeyType::Dh => c::EVP_PKEY_DH,
            KeyType::Ec => c::EVP_PKEY_EC,
            KeyType::Ed25519 => c::EVP_PKEY_ED25519,
            KeyType::X25519 => c::EVP_PKEY_X25519,
            KeyType::MlKem512 => c::NID_MLKEM512,
            KeyType::MlKem768 => c::NID_MLKEM768,
            KeyType::MlKem1024 => c::NID_MLKEM1024,
            KeyType::MlDsa44 => c::NID_MLDSA44,
            KeyType::MlDsa65 => c::NID_MLDSA65,
            KeyType::MlDsa87 => c::NID_MLDSA87,
        }
    }

    pub(crate) fn of_nid(nid: i32) -> Option<KeyType> {
        KeyType::ALL.into_iter().find(|kind| kind.nid() == nid)
    }

    /// The object identifier of the ML kinds.
    pub(crate) fn oid(self) -> Option<&'static [u8]> {
        Some(match self {
            KeyType::MlKem512 => &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 4, 1],
            KeyType::MlKem768 => &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 4, 2],
            KeyType::MlKem1024 => &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 4, 3],
            KeyType::MlDsa44 => &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 3, 0x11],
            KeyType::MlDsa65 => &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 3, 0x12],
            KeyType::MlDsa87 => &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 3, 0x13],
            _ => return None,
        })
    }

    pub fn is_kem(self) -> bool {
        matches!(
            self,
            KeyType::MlKem512 | KeyType::MlKem768 | KeyType::MlKem1024
        )
    }

    pub fn is_ml_dsa(self) -> bool {
        matches!(self, KeyType::MlDsa44 | KeyType::MlDsa65 | KeyType::MlDsa87)
    }

    pub fn is_rsa(self) -> bool {
        matches!(self, KeyType::Rsa | KeyType::RsaPss)
    }

    /// The bytes of the seed that makes a private key of the ML kinds.
    pub fn seed_len(self) -> Option<usize> {
        match self {
            _ if self.is_kem() => Some(64),
            _ if self.is_ml_dsa() => Some(32),
            _ => None,
        }
    }

    /// The public key is a text of bytes, with no structure.
    pub fn has_raw(self) -> bool {
        self.is_kem() || self.is_ml_dsa() || matches!(self, KeyType::Ed25519 | KeyType::X25519)
    }
}

/// An elliptic curve of the library.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Curve {
    P224,
    P256,
    P384,
    P521,
    K256,
}

impl Curve {
    const ALL: [Curve; 5] = [
        Curve::P224,
        Curve::P256,
        Curve::P384,
        Curve::P521,
        Curve::K256,
    ];

    /// OpenSSL's short name, as in `asymmetricKeyDetails.namedCurve` and `getCurves()`.
    pub fn name(self) -> &'static str {
        match self {
            Curve::P224 => "secp224r1",
            Curve::P256 => "prime256v1",
            Curve::P384 => "secp384r1",
            Curve::P521 => "secp521r1",
            Curve::K256 => "secp256k1",
        }
    }

    /// The names of `getCurves()`, sorted.
    pub fn names() -> [&'static str; 5] {
        let mut names = Curve::ALL.map(Curve::name);
        names.sort_unstable();
        names
    }

    /// The name in a JWK. `None`: there is none (P-224).
    pub fn jwk_name(self) -> Option<&'static str> {
        match self {
            Curve::P224 => None,
            Curve::P256 => Some("P-256"),
            Curve::P384 => Some("P-384"),
            Curve::P521 => Some("P-521"),
            Curve::K256 => Some("secp256k1"),
        }
    }

    /// The name of NIST (`EC_curve_nid2nist`).
    pub fn nist_name(self) -> Option<&'static str> {
        match self {
            Curve::P224 => Some("P-224"),
            Curve::K256 => None,
            curve => curve.jwk_name(),
        }
    }

    pub(crate) fn nid(self) -> i32 {
        match self {
            Curve::P224 => c::NID_secp224r1,
            Curve::P256 => c::NID_X9_62_prime256v1,
            Curve::P384 => c::NID_secp384r1,
            Curve::P521 => c::NID_secp521r1,
            Curve::K256 => c::NID_secp256k1,
        }
    }

    pub(crate) fn of_nid(nid: i32) -> Option<Curve> {
        Curve::ALL.into_iter().find(|curve| curve.nid() == nid)
    }

    /// The curve with the name `name`: `P-256` or OpenSSL's name.
    pub fn of_name(name: &str) -> Option<Curve> {
        Curve::of_nid(nid_of_name(name)?)
    }

    /// As [`Curve::of_name`], without the names of NIST (node's ECDH class).
    pub fn of_short_name(name: &str) -> Option<Curve> {
        Curve::ALL.into_iter().find(|curve| curve.name() == name)
    }

    /// The bits of a coordinate.
    pub fn bits(self) -> usize {
        match self {
            Curve::P224 => 224,
            Curve::P256 | Curve::K256 => 256,
            Curve::P384 => 384,
            Curve::P521 => 521,
        }
    }

    /// The bytes of a coordinate, and of the order.
    pub fn bytes(self) -> usize {
        self.bits().div_ceil(8)
    }
}

/// The structures of key bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    Pkcs1,
    Spki,
    Pkcs8,
    Sec1,
}

/// The limits of an RSA-PSS key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pss {
    pub hash: Alg,
    pub mgf1: Alg,
    pub salt: u32,
}

/// Why bytes are no key.
#[derive(Clone, Debug)]
pub enum ReadError {
    /// The key has a passphrase, and there is none.
    NeedPassphrase,
    /// No PEM block of a public key.
    NotRecognized,
    /// The error of the library. Its message is empty when there was none: the caller has a text for that.
    Failed(Box<OsslError>),
}

/// `keyObject.type`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyKind {
    Secret,
    Public,
    Private,
}

impl KeyKind {
    pub fn name(self) -> &'static str {
        match self {
            KeyKind::Secret => "secret",
            KeyKind::Public => "public",
            KeyKind::Private => "private",
        }
    }
}

enum Body {
    Secret(Wiped),
    Pkey(Pkey),
}

/// A key. It never changes, and its bytes are wiped with the last reference.
pub struct KeyData {
    kind: KeyKind,
    body: Body,
}

/// `keyObject.asymmetricKeyDetails`, as far as the kind of the key has it.
#[derive(Default)]
pub struct Details {
    pub modulus_bits: Option<usize>,
    /// Big-endian bytes.
    pub exponent: Option<Wiped>,
    pub divisor_bits: Option<usize>,
    pub curve: Option<Curve>,
    pub pss: Option<Pss>,
}

/// A cipher and a passphrase for a written private key.
pub type Secret<'a> = Option<(&'a str, &'a [u8])>;

impl KeyData {
    /// About the size of its memory.
    pub fn weight(&self) -> usize {
        match &self.body {
            Body::Secret(bytes) => bytes.len() + 100,
            _ => 1500,
        }
    }

    pub fn secret(bytes: &[u8]) -> Arc<KeyData> {
        KeyData::secret_of(bytes.into())
    }

    pub fn secret_of(bytes: Wiped) -> Arc<KeyData> {
        Arc::new(KeyData {
            kind: KeyKind::Secret,
            body: Body::Secret(bytes),
        })
    }

    pub(crate) fn of(pkey: Pkey, is_private: bool) -> Arc<KeyData> {
        Arc::new(KeyData {
            kind: match is_private {
                true => KeyKind::Private,
                false => KeyKind::Public,
            },
            body: Body::Pkey(pkey),
        })
    }

    pub fn kind(&self) -> KeyKind {
        self.kind
    }

    pub fn is_private(&self) -> bool {
        self.kind == KeyKind::Private
    }

    /// The kind of an asymmetric key.
    pub fn key_type(&self) -> Option<KeyType> {
        self.pkey().map(Pkey::kind)
    }

    pub(crate) fn pkey(&self) -> Option<&Pkey> {
        match &self.body {
            Body::Pkey(pkey) => Some(pkey),
            Body::Secret(_) => None,
        }
    }

    pub fn secret_bytes(&self) -> Option<&[u8]> {
        match &self.body {
            Body::Secret(bytes) => Some(bytes),
            Body::Pkey(_) => None,
        }
    }

    /// A private key of PEM text or DER bytes.
    pub fn read_private(
        input: &[u8],
        format: Encoding,
        is_pem: bool,
        passphrase: Option<&[u8]>,
    ) -> Result<Arc<KeyData>, ReadError> {
        let pkey = Pkey::read_private(input, format, is_pem, passphrase)?;
        Ok(KeyData::of(pkey, true))
    }

    /// A public key of PEM text: an SPKI or PKCS1 block, or a certificate.
    pub fn read_public_pem(input: &[u8]) -> Result<Arc<KeyData>, ReadError> {
        Ok(KeyData::of(Pkey::read_public_pem(input)?, false))
    }

    /// A public key of SPKI or PKCS1 bytes.
    pub fn read_public_der(input: &[u8], format: Encoding) -> Result<Arc<KeyData>, ReadError> {
        Ok(KeyData::of(Pkey::read_public_der(input, format)?, false))
    }

    /// Whether DER bytes look like a private PKCS1 key: a sequence with a version 0 or 1 (node:
    /// `EVPKeyPointer::IsRSAPrivateKey`).
    pub fn looks_private_pkcs1(der: &[u8]) -> bool {
        let inner = crate::der::Reader(der).enter(crate::der::SEQUENCE);
        inner.is_some_and(|inner| matches!(inner.0, [2, 1, 0 | 1, ..]))
    }

    /// The public key of a private key. (The same object below: node does so too.)
    pub fn public(&self) -> Option<Arc<KeyData>> {
        Some(KeyData::of(self.pkey()?.clone(), false))
    }

    /// The same key. A secret is compared in constant time.
    pub fn equals(&self, other: &KeyData) -> bool {
        if self.kind != other.kind {
            return false;
        }
        match (&self.body, &other.body) {
            (Body::Secret(a), Body::Secret(b)) => a == b,
            (Body::Pkey(a), Body::Pkey(b)) => a.same_public(b),
            _ => false,
        }
    }

    pub fn details(&self) -> Details {
        let Some(pkey) = self.pkey() else {
            return Details::default();
        };
        let mut out = Details {
            curve: pkey.curve(),
            divisor_bits: pkey.divisor_bits(),
            pss: pkey.pss(),
            ..Details::default()
        };
        match pkey.kind() {
            KeyType::Rsa | KeyType::RsaPss => {
                out.modulus_bits = Some(pkey.bits());
                out.exponent = pkey
                    .rsa_parts(false)
                    .and_then(|parts| parts.into_iter().nth(1))
                    .map(|(_, e)| e);
            }
            KeyType::Dsa => out.modulus_bits = Some(pkey.bits()),
            _ => {}
        }
        out
    }

    /// The bits of the modulus, or of the group.
    pub fn bits(&self) -> usize {
        self.pkey().map_or(0, Pkey::bits)
    }

    /// The bytes of a public key. Also of a private key: then its public part.
    pub fn write_public(&self, format: Encoding, is_pem: bool) -> Result<Vec<u8>, OsslError> {
        match self.pkey() {
            Some(pkey) => pkey.write_public(format, is_pem),
            None => Err(OsslError::plain("Failed to encode key")),
        }
    }

    pub fn write_private(
        &self,
        format: Encoding,
        is_pem: bool,
        secret: Secret<'_>,
    ) -> Result<Wiped, OsslError> {
        match self.pkey().filter(|_| self.is_private()) {
            Some(pkey) => pkey.write_private(format, is_pem, secret),
            None => Err(OsslError::plain("Failed to encode key")),
        }
    }

    /// The numbers of an RSA key, big-endian: n, e, and of a private key d, p, q, dp, dq, qi.
    pub fn rsa_parts(&self) -> Option<Parts> {
        self.pkey()?.rsa_parts(self.is_private())
    }

    pub fn new_rsa(public: [&[u8]; 2], private: Option<[&[u8]; 6]>) -> Option<Arc<KeyData>> {
        Some(KeyData::of(
            Pkey::new_rsa(public, private)?,
            private.is_some(),
        ))
    }

    /// x and y of an EC key.
    pub fn ec_point(&self) -> Option<(Vec<u8>, Vec<u8>)> {
        self.pkey()?.ec_point()
    }

    /// An EC key of its numbers. `None`: the point is not on the curve, or `d` is not its number.
    pub fn new_ec(curve: Curve, x: &[u8], y: &[u8], d: Option<&[u8]>) -> Option<Arc<KeyData>> {
        Some(KeyData::of(Pkey::new_ec(curve, x, y, d)?, d.is_some()))
    }

    /// An EC public key of the bytes of a point.
    pub fn new_ec_public(curve: Curve, point: &[u8]) -> Option<Arc<KeyData>> {
        let mut pair = crate::ec::Ecdh::new(curve)?;
        pair.set_public(point).then_some(())?;
        Some(KeyData::of(pair.to_pkey()?, false))
    }

    /// An EC private key of its number.
    pub fn new_ec_private(curve: Curve, d: &[u8]) -> Option<Arc<KeyData>> {
        let mut pair = crate::ec::Ecdh::new(curve)?;
        pair.set_private(d).ok()?;
        Some(KeyData::of(pair.to_pkey()?, true))
    }

    /// The bytes of a public key with no structure: the point of an EC key, or the raw bytes of the other kinds.
    pub fn raw_public(&self, is_compressed: bool) -> Option<Vec<u8>> {
        let pkey = self.pkey()?;
        match pkey.kind() {
            KeyType::Ec => pkey.ec_public(is_compressed),
            _ => pkey.raw_public(),
        }
    }

    /// The bytes of a private key with no structure: EC, Ed25519, X25519.
    pub fn raw_private(&self) -> Option<Wiped> {
        let pkey = self.pkey().filter(|_| self.is_private())?;
        match pkey.kind() {
            KeyType::Ec => pkey.ec_private(),
            _ => pkey.raw_private(),
        }
    }

    /// The seed of a private ML-KEM or ML-DSA key.
    pub fn seed(&self) -> Option<Wiped> {
        self.pkey().filter(|_| self.is_private())?.seed()
    }

    pub fn from_raw_public(kind: KeyType, bytes: &[u8]) -> Option<Arc<KeyData>> {
        Some(KeyData::of(Pkey::from_raw_public(kind, bytes)?, false))
    }

    pub fn from_raw_private(kind: KeyType, bytes: &[u8]) -> Option<Arc<KeyData>> {
        Some(KeyData::of(Pkey::from_raw_private(kind, bytes)?, true))
    }

    pub fn from_seed(kind: KeyType, seed: &[u8]) -> Option<Arc<KeyData>> {
        Some(KeyData::of(Pkey::from_seed(kind, seed)?, true))
    }
}

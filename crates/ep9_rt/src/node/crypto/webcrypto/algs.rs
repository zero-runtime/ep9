// Ported for ep9 from Node.js lib/internal/crypto/{util,hashnames}.js (v24.22.1).

//! The algorithms of `crypto.subtle`: their names, and which operations each of them has with which parameters.

use ep9_crypto::digest::Alg;
use ep9_crypto::key::{Curve, KeyType};

/// The operations, one bit each.
pub(super) mod op {
    pub(in super::super) const GENERATE: u16 = 1;
    pub(in super::super) const EXPORT: u16 = 1 << 1;
    pub(in super::super) const IMPORT: u16 = 1 << 2;
    pub(in super::super) const ENCRYPT: u16 = 1 << 3;
    pub(in super::super) const DECRYPT: u16 = 1 << 4;
    pub(in super::super) const WRAP: u16 = 1 << 5;
    pub(in super::super) const UNWRAP: u16 = 1 << 6;
    pub(in super::super) const SIGN: u16 = 1 << 7;
    pub(in super::super) const VERIFY: u16 = 1 << 8;
    pub(in super::super) const DERIVE: u16 = 1 << 9;
    /// `get key length`.
    pub(in super::super) const LENGTH: u16 = 1 << 10;
    pub(in super::super) const DIGEST: u16 = 1 << 11;
    pub(in super::super) const ENCAPSULATE: u16 = 1 << 12;
    pub(in super::super) const DECAPSULATE: u16 = 1 << 13;
    /// `get shared key length`.
    pub(in super::super) const SHARED: u16 = 1 << 14;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum AlgName {
    AesCbc,
    AesCtr,
    AesGcm,
    AesKw,
    Argon2d,
    Argon2i,
    Argon2id,
    ChaCha20,
    CShake128,
    CShake256,
    Kt128,
    Kt256,
    Turbo128,
    Turbo256,
    Ecdh,
    Ecdsa,
    Ed25519,
    Hkdf,
    Hmac,
    MlDsa44,
    MlDsa65,
    MlDsa87,
    MlKem512,
    MlKem768,
    MlKem1024,
    Kem768P256,
    Kem768X25519,
    Kem1024P384,
    Pbkdf2,
    RsaOaep,
    RsaPss,
    RsaPkcs1,
    Sha1,
    Sha256,
    Sha384,
    Sha512,
    Sha3_256,
    Sha3_384,
    Sha3_512,
    X25519,
}

/// What a family of algorithms can do.
const KEY: u16 = op::GENERATE | op::EXPORT | op::IMPORT;
const CIPHER: u16 = KEY | op::ENCRYPT | op::DECRYPT;
const SIGNS: u16 = KEY | op::SIGN | op::VERIFY;
const KDF: u16 = op::IMPORT | op::DERIVE | op::LENGTH;
const KEM: u16 = KEY | op::ENCAPSULATE | op::DECAPSULATE | op::SHARED;
const AES: u16 = CIPHER | op::LENGTH;

/// A line: the algorithm, its name, its operations, and whether node warns that it is an experiment.
type AlgLine = (AlgName, &'static str, u16, bool);

const LINES: [AlgLine; 40] = [
    (AlgName::AesCbc, "AES-CBC", AES, false),
    (AlgName::AesCtr, "AES-CTR", AES, false),
    (AlgName::AesGcm, "AES-GCM", AES, false),
    (
        AlgName::AesKw,
        "AES-KW",
        KEY | op::LENGTH | op::WRAP | op::UNWRAP,
        false,
    ),
    (AlgName::Argon2d, "Argon2d", KDF, true),
    (AlgName::Argon2i, "Argon2i", KDF, true),
    (AlgName::Argon2id, "Argon2id", KDF, true),
    (AlgName::ChaCha20, "ChaCha20-Poly1305", AES, true),
    (AlgName::CShake128, "cSHAKE128", op::DIGEST, true),
    (AlgName::CShake256, "cSHAKE256", op::DIGEST, true),
    (AlgName::Kt128, "KT128", op::DIGEST, true),
    (AlgName::Kt256, "KT256", op::DIGEST, true),
    (AlgName::Turbo128, "TurboSHAKE128", op::DIGEST, true),
    (AlgName::Turbo256, "TurboSHAKE256", op::DIGEST, true),
    (AlgName::Ecdh, "ECDH", KEY | op::DERIVE, false),
    (AlgName::Ecdsa, "ECDSA", SIGNS, false),
    (AlgName::Ed25519, "Ed25519", SIGNS, false),
    (AlgName::Hkdf, "HKDF", KDF, false),
    (AlgName::Hmac, "HMAC", SIGNS | op::LENGTH, false),
    (AlgName::MlDsa44, "ML-DSA-44", SIGNS, true),
    (AlgName::MlDsa65, "ML-DSA-65", SIGNS, true),
    (AlgName::MlDsa87, "ML-DSA-87", SIGNS, true),
    (AlgName::MlKem512, "ML-KEM-512", KEM, true),
    (AlgName::MlKem768, "ML-KEM-768", KEM, true),
    (AlgName::MlKem1024, "ML-KEM-1024", KEM, true),
    (AlgName::Kem768P256, "MLKEM768-P256", KEM, true),
    (AlgName::Kem768X25519, "MLKEM768-X25519", KEM, true),
    (AlgName::Kem1024P384, "MLKEM1024-P384", KEM, true),
    (AlgName::Pbkdf2, "PBKDF2", KDF, false),
    (AlgName::RsaOaep, "RSA-OAEP", CIPHER, false),
    (AlgName::RsaPss, "RSA-PSS", SIGNS, false),
    (AlgName::RsaPkcs1, "RSASSA-PKCS1-v1_5", SIGNS, false),
    (AlgName::Sha1, "SHA-1", op::DIGEST, false),
    (AlgName::Sha256, "SHA-256", op::DIGEST, false),
    (AlgName::Sha384, "SHA-384", op::DIGEST, false),
    (AlgName::Sha512, "SHA-512", op::DIGEST, false),
    (AlgName::Sha3_256, "SHA3-256", op::DIGEST, true),
    (AlgName::Sha3_384, "SHA3-384", op::DIGEST, true),
    (AlgName::Sha3_512, "SHA3-512", op::DIGEST, true),
    (AlgName::X25519, "X25519", KEY | op::DERIVE, false),
];

/// The names of a hash function in the JWK of a key: RSASSA-PKCS1-v1_5, RSA-PSS, RSA-OAEP, HMAC.
type JwkNames = [&'static str; 4];

impl AlgName {
    fn line(self) -> &'static AlgLine {
        // (each name has its line: the unit test looks at all)
        let mut lines = LINES.iter();
        lines.find(|line| line.0 == self).unwrap_or(&LINES[0])
    }

    pub(super) fn text(self) -> &'static str {
        self.line().1
    }

    pub(super) fn is_experiment(self) -> bool {
        self.line().3
    }

    /// The algorithm with the name `text`, in any case, if it has the operation `wanted`.
    pub(super) fn of(text: &str, wanted: u16) -> Option<AlgName> {
        let mut lines = LINES.iter().filter(|line| line.2 & wanted != 0);
        lines
            .find(|line| line.1.eq_ignore_ascii_case(text))
            .map(|line| line.0)
    }

    pub(super) fn is_aes(self) -> bool {
        matches!(
            self,
            AlgName::AesCbc | AlgName::AesCtr | AlgName::AesGcm | AlgName::AesKw
        )
    }

    pub(super) fn is_rsa(self) -> bool {
        matches!(self, AlgName::RsaOaep | AlgName::RsaPss | AlgName::RsaPkcs1)
    }

    pub(super) fn is_argon2(self) -> bool {
        matches!(
            self,
            AlgName::Argon2d | AlgName::Argon2i | AlgName::Argon2id
        )
    }

    /// The type of the keys of an algorithm whose keys have no parameter.
    pub(super) fn key_type(self) -> Option<KeyType> {
        KeyType::of_web_name(self.text())
    }

    /// The hash function.
    pub(super) fn hash(self) -> Option<Alg> {
        Some(match self {
            AlgName::Sha1 => Alg::Sha1,
            AlgName::Sha256 => Alg::Sha256,
            AlgName::Sha384 => Alg::Sha384,
            AlgName::Sha512 => Alg::Sha512,
            AlgName::Sha3_256 => Alg::Sha3_256,
            AlgName::Sha3_384 => Alg::Sha3_384,
            AlgName::Sha3_512 => Alg::Sha3_512,
            _ => return None,
        })
    }

    /// The bits of a block of a hash function. `None`: a key needs its own length.
    pub(super) fn block_bits(self) -> Option<u32> {
        match self {
            AlgName::Sha1 | AlgName::Sha256 => Some(512),
            AlgName::Sha384 | AlgName::Sha512 => Some(1024),
            _ => None,
        }
    }

    fn jwk_names(self) -> Option<JwkNames> {
        Some(match self {
            AlgName::Sha1 => ["RS1", "PS1", "RSA-OAEP", "HS1"],
            AlgName::Sha256 => ["RS256", "PS256", "RSA-OAEP-256", "HS256"],
            AlgName::Sha384 => ["RS384", "PS384", "RSA-OAEP-384", "HS384"],
            AlgName::Sha512 => ["RS512", "PS512", "RSA-OAEP-512", "HS512"],
            _ => return None,
        })
    }

    /// `alg` in the JWK of a key of this algorithm with the hash function `hash` and a length in bits.
    pub(super) fn jwk_alg(self, hash: Option<AlgName>, bits: u32) -> Option<String> {
        let of_hash = |at: usize| {
            let names = hash?.jwk_names()?;
            names.get(at).map(|name| (*name).to_owned())
        };
        match self {
            AlgName::RsaPkcs1 => of_hash(0),
            AlgName::RsaPss => of_hash(1),
            AlgName::RsaOaep => of_hash(2),
            AlgName::Hmac => of_hash(3),
            AlgName::AesCbc => Some(format!("A{bits}CBC")),
            AlgName::AesCtr => Some(format!("A{bits}CTR")),
            AlgName::AesGcm => Some(format!("A{bits}GCM")),
            AlgName::AesKw => Some(format!("A{bits}KW")),
            AlgName::ChaCha20 => Some("C20P".to_owned()),
            AlgName::Ed25519 => Some("Ed25519".to_owned()),
            _ => None,
        }
    }

    /// The usages of a public and of a private key; those of a secret key are the second.
    pub(super) fn usages(self) -> [u16; 2] {
        match self {
            _ if self.is_argon2() => [0, usage::DERIVE],
            AlgName::AesKw => [0, usage::WRAP | usage::UNWRAP],
            AlgName::AesCbc | AlgName::AesCtr | AlgName::AesGcm | AlgName::ChaCha20 => {
                [0, usage::OPENS | usage::SEALS]
            }
            AlgName::Hmac => [0, usage::SIGN | usage::VERIFY],
            AlgName::Hkdf | AlgName::Pbkdf2 | AlgName::Ecdh | AlgName::X25519 => [0, usage::DERIVE],
            AlgName::RsaOaep => [usage::SEALS, usage::OPENS],
            AlgName::RsaPss
            | AlgName::RsaPkcs1
            | AlgName::Ecdsa
            | AlgName::Ed25519
            | AlgName::MlDsa44
            | AlgName::MlDsa65
            | AlgName::MlDsa87 => [usage::VERIFY, usage::SIGN],
            AlgName::MlKem512
            | AlgName::MlKem768
            | AlgName::MlKem1024
            | AlgName::Kem768P256
            | AlgName::Kem768X25519
            | AlgName::Kem1024P384 => [usage::ENCAPSULATE, usage::DECAPSULATE],
            _ => [0, 0],
        }
    }
}

/// The curve of a `namedCurve`.
pub(super) fn curve_of(name: &str) -> Option<Curve> {
    match name {
        "P-256" => Some(Curve::P256),
        "P-384" => Some(Curve::P384),
        "P-521" => Some(Curve::P521),
        _ => None,
    }
}

/// The usages of keys, one bit each.
pub(super) mod usage {
    /// In node's order.
    pub(in super::super) const NAMES: [&str; 12] = [
        "encrypt",
        "decrypt",
        "sign",
        "verify",
        "deriveKey",
        "deriveBits",
        "wrapKey",
        "unwrapKey",
        "encapsulateKey",
        "encapsulateBits",
        "decapsulateKey",
        "decapsulateBits",
    ];

    pub(in super::super) const SEALS: u16 = 1 | 1 << 6;
    pub(in super::super) const OPENS: u16 = 1 << 1 | 1 << 7;
    pub(in super::super) const SIGN: u16 = 1 << 2;
    pub(in super::super) const VERIFY: u16 = 1 << 3;
    pub(in super::super) const DERIVE: u16 = 1 << 4 | 1 << 5;
    pub(in super::super) const WRAP: u16 = 1 << 6;
    pub(in super::super) const UNWRAP: u16 = 1 << 7;
    pub(in super::super) const ENCAPSULATE: u16 = 1 << 8 | 1 << 9;
    pub(in super::super) const DECAPSULATE: u16 = 1 << 10 | 1 << 11;

    /// The bit of a name; 0 for another text.
    pub(in super::super) fn of(name: &str) -> u16 {
        let at = NAMES.iter().position(|one| *one == name);
        at.map_or(0, |at| 1 << at)
    }

    /// The names of the bits `mask`.
    pub(in super::super) fn names(mask: u16) -> impl Iterator<Item = &'static str> {
        let all = NAMES.iter().enumerate();
        all.filter(move |(at, _)| mask >> at & 1 == 1)
            .map(|(_, name)| *name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_name_has_its_line() {
        for (at, line) in LINES.iter().enumerate() {
            assert_eq!(line.0 as usize, at, "{}", line.1);
            assert_eq!(AlgName::of(&line.1.to_lowercase(), line.2), Some(line.0));
            assert_eq!(line.0.text(), line.1);
        }
        assert_eq!(AlgName::of("sha-256", op::SIGN), None);
        assert_eq!(AlgName::of("AES-OCB", u16::MAX), None);
    }

    #[test]
    fn usages_come_in_nodes_order() {
        let mask = usage::of("unwrapKey") | usage::of("decrypt");
        assert_eq!(mask, usage::OPENS);
        let names: Vec<_> = usage::names(mask).collect();
        assert_eq!(names, ["decrypt", "unwrapKey"]);
        assert_eq!(usage::of("none"), 0);
    }
}

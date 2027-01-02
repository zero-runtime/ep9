// Ported for ep9 from Node.js lib/internal/crypto/{webcrypto,webcrypto_util,aes,cfrg,chacha20_poly1305,ec,mac,ml_dsa,
// ml_kem,rsa,keys}.js (v24.22.1).

//! Keys of `crypto.subtle` from bytes and JWKs, and back.

use std::sync::Arc;

use ep9_crypto::key::{Curve, Encoding, KeyData, KeyKind, KeyType};
use ep9_crypto::wiped::Wiped;
use ep9_vm::{Cx, JsObject, JsResult, Local, Throw};

use super::algs::{AlgName, usage};
use super::hybrid;
use super::idl::{AlgParams, Format};
use super::key::{CryptoKeyData, KeyAlgorithm};
use crate::node::crypto::args::{Fail, coded, dom, dom_of};
use crate::node::crypto::calls::{self, read};
use crate::node::crypto::keys::{self, JwkPart, base64url};

const INVALID: &str = "Invalid keyData";
const LENGTH: &str = "Invalid key length";
const NO_MATCH: &str = "JWK \"alg\" does not match the requested algorithm";

fn data_error(cx: &mut Cx<'_>, text: &str) -> Throw {
    dom(cx, text, "DataError")
}

/// `Invalid keyData` with the error of `createPublicKey` and its like as its cause.
fn invalid(cx: &mut Cx<'_>, fail: &Fail) -> Throw {
    let t = fail.throw(cx);
    dom_of(cx, INVALID, "DataError", t)
}

/// The bytes that the last bits of `bits` need.
pub(super) fn bits_to_bytes(bits: u32) -> usize {
    bits.div_ceil(8) as usize
}

/// Zeros behind the first `bits` bits of `bytes`, which has as many bytes as they need.
pub(super) fn clear_rest(bytes: &mut [u8], bits: u32) {
    let rest = bits % 8;
    if let Some(last) = bytes.last_mut().filter(|_| rest != 0) {
        *last &= 0xff << (8 - rest);
    }
}

// ---- in -------------------------------------------------------------------------------------------

/// What a new key comes from.
pub(super) enum KeySource<'s> {
    /// A KeyObject.
    Key(Arc<KeyData>),
    Bytes(Wiped),
    /// An object of `idl::jwk`.
    Jwk(Local<'s, JsObject>),
}

/// The bits `usages` must all be in `allowed`.
fn check_usages(cx: &mut Cx<'_>, usages: u16, allowed: u16, name: &str) -> JsResult<()> {
    if usages & !allowed == 0 {
        return Ok(());
    }
    let text = format!("Unsupported key usage for {name} key");
    Err(dom(cx, &text, "SyntaxError"))
}

fn has_jwk_text<'s>(cx: &mut Cx<'s>, jwk: Local<'s, JsObject>, name: &str) -> JsResult<bool> {
    Ok(read(cx, jwk.into(), name)?.is_string())
}

fn jwk_text<'s>(cx: &mut Cx<'s>, jwk: Local<'s, JsObject>, name: &str) -> JsResult<Option<String>> {
    match read(cx, jwk.into(), name)?.as_string() {
        Some(text) => Ok(Some(cx.to_rust_string(text)?)),
        None => Ok(None),
    }
}

/// `validateJwk(jwk, kty, extractable, usages, use)`.
fn check_jwk<'s>(
    cx: &mut Cx<'s>,
    jwk: Local<'s, JsObject>,
    kty: &str,
    usual_use: &str,
    (usages, is_extractable): (u16, bool),
) -> JsResult<()> {
    let Some(own_kty) = jwk_text(cx, jwk, "kty")? else {
        return Err(data_error(cx, INVALID));
    };
    if own_kty != kty {
        return Err(data_error(cx, "Invalid JWK \"kty\" Parameter"));
    }
    let needed: &[&str] = match kty {
        "RSA" => &["n", "e"],
        "EC" => &["crv", "x", "y"],
        "OKP" => &["crv", "x"],
        "oct" => &["k"],
        _ => &["alg", "pub"],
    };
    for name in needed {
        if !has_jwk_text(cx, jwk, name)? {
            return Err(data_error(cx, INVALID));
        }
    }
    if kty == "RSA" && has_jwk_text(cx, jwk, "d")? {
        for name in ["p", "q", "dp", "dq", "qi"] {
            if !has_jwk_text(cx, jwk, name)? {
                return Err(data_error(cx, INVALID));
            }
        }
    }
    if usages != 0
        && let Some(own) = jwk_text(cx, jwk, "use")?
        && own != usual_use
    {
        return Err(data_error(cx, "Invalid JWK \"use\" Parameter"));
    }
    if let Some(list) = read(cx, jwk.into(), "key_ops")?.as_array() {
        let mut mask = 0;
        let len = read(cx, list.into(), "length")?.as_number().unwrap_or(0.0) as u64;
        for i in 0..len {
            let name = cx.dense_element(list, i).unwrap_or(Local::undefined());
            let bit = usage::of(&cx.to_rust_string(name)?);
            if mask & bit != 0 {
                return Err(data_error(cx, "Duplicate key operation"));
            }
            mask |= bit;
        }
        if mask & usages != usages {
            return Err(data_error(cx, "Key operations and usage mismatch"));
        }
    }
    if is_extractable && read(cx, jwk.into(), "ext")?.as_bool() == Some(false) {
        let text = "JWK \"ext\" Parameter and extractable mismatch";
        return Err(data_error(cx, text));
    }
    Ok(())
}

/// The `alg` of a JWK, if it has one, must be `want`; with no `want` each one is good.
fn check_alg<'s>(cx: &mut Cx<'s>, jwk: Local<'s, JsObject>, want: Option<&str>) -> JsResult<()> {
    match (jwk_text(cx, jwk, "alg")?, want) {
        (Some(alg), Some(want)) if alg != want => Err(data_error(cx, NO_MATCH)),
        _ => Ok(()),
    }
}

/// The key of a JWK; an error is the cause of a DataError.
fn of_jwk<'s>(
    cx: &mut Cx<'s>,
    jwk: Local<'s, JsObject>,
    is_secret: bool,
) -> JsResult<Arc<KeyData>> {
    let made = match is_secret {
        true => keys::secret_of_jwk(cx, jwk.into()),
        false => keys::key_of_jwk(cx, jwk.into()),
    };
    made.map_err(|t| dom_of(cx, INVALID, "DataError", t))
}

/// `importDerKey`: SPKI of a public key, PKCS#8 of a private one.
fn of_der(cx: &mut Cx<'_>, bytes: &[u8], is_public: bool) -> JsResult<Arc<KeyData>> {
    let made = match is_public {
        true => KeyData::read_public_der(bytes, Encoding::Spki),
        false => KeyData::read_private(bytes, Encoding::Pkcs8, false, None),
    };
    made.map_err(|e| {
        let fail = match e {
            ep9_crypto::key::ReadError::Failed(e) => {
                Fail::ossl("Failed to read asymmetric key")(*e)
            }
            _ => Fail::failed("Failed to read asymmetric key"),
        };
        invalid(cx, &fail)
    })
}

/// A key from its plain bytes.
fn of_raw(cx: &mut Cx<'_>, made: Option<Arc<KeyData>>) -> JsResult<Arc<KeyData>> {
    let fail = Fail::failed("Failed to read asymmetric key");
    made.ok_or_else(|| invalid(cx, &fail))
}

/// `importKeySync`, and `toCryptoKey` of a KeyObject (`format` says nothing then).
pub(super) fn import<'s>(
    cx: &mut Cx<'s>,
    format: Format,
    source: KeySource<'s>,
    alg: &AlgParams,
    usages: u16,
    is_extractable: bool,
) -> JsResult<Arc<CryptoKeyData>> {
    let name = alg.name;
    let want = (usages, is_extractable);
    let key = if hybrid::is_hybrid(name) {
        import_hybrid(cx, format, &source, name, want)?
    } else if name.usages()[0] == 0 && name.key_type().is_none() && name != AlgName::Ecdh {
        import_secret(cx, format, source, alg, want)?
    } else {
        import_pair(cx, format, source, alg, want)?
    };
    let Some(key) = key else {
        let text = format!(
            "Unable to import {} using {} format",
            name.text(),
            format.text()
        );
        return Err(dom(cx, &text, "NotSupportedError"));
    };
    if key.usages == 0 && key.kind() != KeyKind::Public {
        let text = format!(
            "Usages cannot be empty when importing a {} key.",
            key.kind().name()
        );
        return Err(dom(cx, &text, "SyntaxError"));
    }
    Ok(Arc::new(key))
}

type Imported = JsResult<Option<CryptoKeyData>>;

/// AES, ChaCha20-Poly1305, HMAC, and the functions that derive keys.
fn import_secret<'s>(
    cx: &mut Cx<'s>,
    format: Format,
    source: KeySource<'s>,
    alg: &AlgParams,
    (usages, is_extractable): (u16, bool),
) -> Imported {
    let name = alg.name;
    let text = name.text();
    let is_kdf = matches!(name, AlgName::Hkdf | AlgName::Pbkdf2) || name.is_argon2();
    let allowed = name.usages()[1];
    if is_kdf {
        if is_extractable {
            let text = format!("{text} keys are not extractable");
            return Err(dom(cx, &text, "SyntaxError"));
        }
        if usages & !allowed != 0 {
            let text = format!("Unsupported key usage for a {text} key");
            return Err(dom(cx, &text, "SyntaxError"));
        }
    } else {
        check_usages(cx, usages, allowed, text)?;
    }
    let has_raw = !name.is_argon2() && name != AlgName::ChaCha20;
    let mut jwk = None;
    let mut key = match source {
        KeySource::Key(key) => key,
        KeySource::Bytes(bytes)
            if format == Format::RawSecret || (format == Format::Raw && has_raw) =>
        {
            KeyData::secret_of(bytes)
        }
        KeySource::Jwk(object) if !is_kdf => {
            let usual_use = if name == AlgName::Hmac { "sig" } else { "enc" };
            check_jwk(cx, object, "oct", usual_use, (usages, is_extractable))?;
            if name == AlgName::Hmac {
                check_alg(cx, object, name.jwk_alg(alg.hash, 0).as_deref())?;
            }
            jwk = Some(object);
            of_jwk(cx, object, true)?
        }
        _ => return Ok(None),
    };
    let mut own = KeyAlgorithm::plain(name);
    let len = key.secret_bytes().unwrap_or_default().len();
    let bits = (len as u64 * 8).min(u64::from(u32::MAX)) as u32;
    if name == AlgName::Hmac {
        own.hash = alg.hash;
        own.length = Some(alg.length.unwrap_or(bits));
        if bits == 0 {
            return Err(data_error(cx, "Zero-length key is not supported"));
        }
        if let Some(bits) = alg.length {
            if bits_to_bytes(bits) != len {
                return Err(data_error(cx, LENGTH));
            }
            if bits % 8 != 0 {
                let mut bytes = Wiped::from(key.secret_bytes().unwrap_or_default());
                clear_rest(&mut bytes, bits);
                key = KeyData::secret_of(bytes);
            }
        }
    } else if !is_kdf {
        let is_good = match name {
            AlgName::ChaCha20 => bits == 256,
            _ => matches!(bits, 128 | 192 | 256),
        };
        // (node looks at the `alg` of a JWK after the length for AES, before it for the other)
        if let Some(jwk) = jwk.filter(|_| is_good || name == AlgName::ChaCha20) {
            check_alg(cx, jwk, name.jwk_alg(None, bits).as_deref())?;
        }
        if !is_good {
            return Err(data_error(cx, LENGTH));
        }
        if name.is_aes() {
            own.length = Some(bits);
        }
    }
    Ok(Some(CryptoKeyData::new(key, own, usages, is_extractable)))
}

/// The keys with a public and a private part.
fn import_pair<'s>(
    cx: &mut Cx<'s>,
    format: Format,
    source: KeySource<'s>,
    alg: &AlgParams,
    (usages, is_extractable): (u16, bool),
) -> Imported {
    let name = alg.name;
    let text = name.text();
    let kind = name.key_type();
    let is_pqc = kind.is_some_and(|kind| kind.seed_len().is_some());
    let [public, private] = name.usages();
    let check = |cx: &mut Cx<'s>, is_public: bool| {
        let allowed = if is_public { public } else { private };
        check_usages(cx, usages, allowed, text)
    };
    let key = match source {
        KeySource::Key(key) => {
            check(cx, key.kind() == KeyKind::Public)?;
            key
        }
        KeySource::Jwk(jwk) => import_jwk(cx, jwk, alg, (usages, is_extractable))?,
        KeySource::Bytes(bytes) => match (format, kind, alg.curve) {
            (Format::Spki, ..) => {
                check(cx, true)?;
                of_der(cx, &bytes, true)?
            }
            (Format::Pkcs8, ..) => {
                check(cx, false)?;
                if let Some(kind) = kind
                    && Some(bytes.len()) == size_with_no_seed(kind)
                {
                    let family = if kind.is_kem() { "ML-KEM" } else { "ML-DSA" };
                    let text =
                        format!("Importing an {family} PKCS#8 key without a seed is not supported");
                    return Err(dom(cx, &text, "NotSupportedError"));
                }
                of_der(cx, &bytes, false)?
            }
            (Format::RawSeed, Some(kind), _) if is_pqc => {
                check(cx, false)?;
                of_raw(cx, KeyData::from_seed(kind, &bytes))?
            }
            (Format::RawPublic, Some(kind), _) => {
                check(cx, true)?;
                of_raw(cx, KeyData::from_raw_public(kind, &bytes))?
            }
            (Format::Raw, Some(kind), _) if !is_pqc => {
                check(cx, true)?;
                of_raw(cx, KeyData::from_raw_public(kind, &bytes))?
            }
            (Format::Raw | Format::RawPublic, None, Some(curve)) => {
                check(cx, true)?;
                of_raw(cx, KeyData::new_ec_public(curve, &bytes))?
            }
            _ => return Ok(None),
        },
    };
    let wanted = match name {
        _ if name.is_rsa() => Some(KeyType::Rsa),
        AlgName::Ecdh | AlgName::Ecdsa => Some(KeyType::Ec),
        _ => kind,
    };
    if key.key_type() != wanted {
        return Err(data_error(cx, "Invalid key type"));
    }
    let mut own = KeyAlgorithm::plain(name);
    if name.is_rsa() {
        let details = key.details();
        own.length = details.modulus_bits.map(|bits| bits as u32);
        own.exponent = details.exponent.unwrap_or_default().to_vec();
        own.hash = alg.hash;
    } else if alg.curve.is_some() {
        if key.details().curve != alg.curve {
            return Err(data_error(cx, "Named curve mismatch"));
        }
        own.curve = alg.curve;
    }
    Ok(Some(CryptoKeyData::new(key, own, usages, is_extractable)))
}

/// The length of a PKCS#8 structure of a key that has no seed.
fn size_with_no_seed(kind: KeyType) -> Option<usize> {
    Some(match kind {
        KeyType::MlDsa44 => 2588,
        KeyType::MlDsa65 => 4060,
        KeyType::MlDsa87 => 4924,
        KeyType::MlKem512 => 1660,
        KeyType::MlKem768 => 2428,
        KeyType::MlKem1024 => 3196,
        _ => return None,
    })
}

fn import_jwk<'s>(
    cx: &mut Cx<'s>,
    jwk: Local<'s, JsObject>,
    alg: &AlgParams,
    want: (u16, bool),
) -> JsResult<Arc<KeyData>> {
    let name = alg.name;
    let text = name.text();
    let is_akp = name
        .key_type()
        .is_some_and(|kind| kind.seed_len().is_some());
    let private = if is_akp { "priv" } else { "d" };
    let is_public = !has_jwk_text(cx, jwk, private)?;
    let [of_public, of_private] = name.usages();
    let allowed = if is_public { of_public } else { of_private };
    check_usages(cx, want.0, allowed, text)?;
    let kty = match name {
        _ if name.is_rsa() => "RSA",
        AlgName::Ecdh | AlgName::Ecdsa => "EC",
        _ if is_akp => "AKP",
        _ => "OKP",
    };
    let signs = (usage::SIGN | usage::VERIFY) & (of_public | of_private) != 0;
    check_jwk(cx, jwk, kty, if signs { "sig" } else { "enc" }, want)?;
    match kty {
        "RSA" => check_alg(cx, jwk, name.jwk_alg(alg.hash, 0).as_deref())?,
        "EC" => {
            let curve = alg.curve.and_then(Curve::jwk_name);
            if jwk_text(cx, jwk, "crv")?.as_deref() != curve {
                let text = "JWK \"crv\" does not match the requested algorithm";
                return Err(data_error(cx, text));
            }
            if name == AlgName::Ecdsa {
                let want = match alg.curve {
                    Some(Curve::P256) => "ES256",
                    Some(Curve::P384) => "ES384",
                    _ => "ES512",
                };
                check_alg(cx, jwk, Some(want))?;
            }
        }
        "OKP" => {
            if jwk_text(cx, jwk, "crv")?.as_deref() != Some(text) {
                let text = "JWK \"crv\" Parameter and algorithm name mismatch";
                return Err(data_error(cx, text));
            }
            if signs && jwk_text(cx, jwk, "alg")?.as_deref() != Some("EdDSA") {
                check_alg(cx, jwk, Some(text))?;
            }
        }
        _ => {
            if jwk_text(cx, jwk, "alg")?.as_deref() != Some(text) {
                let text = "JWK \"alg\" Parameter and algorithm name mismatch";
                return Err(data_error(cx, text));
            }
        }
    }
    of_jwk(cx, jwk, false)
}

fn import_hybrid<'s>(
    cx: &mut Cx<'s>,
    format: Format,
    source: &KeySource<'s>,
    name: AlgName,
    (usages, is_extractable): (u16, bool),
) -> Imported {
    let [public, private] = name.usages();
    let text = name.text();
    let made = match (source, format) {
        (KeySource::Bytes(bytes), Format::RawPublic) => {
            check_usages(cx, usages, public, text)?;
            hybrid::public(name, bytes, usages, is_extractable)
        }
        (KeySource::Bytes(bytes), Format::RawSeed) => {
            check_usages(cx, usages, private, text)?;
            hybrid::private(name, bytes, usages, is_extractable)
        }
        (KeySource::Jwk(jwk), _) => {
            let has_seed = has_jwk_text(cx, *jwk, "priv")?;
            let allowed = if !has_seed { public } else { private };
            check_usages(cx, usages, allowed, text)?;
            check_jwk(cx, *jwk, "AKP", "enc", (usages, is_extractable))?;
            if jwk_text(cx, *jwk, "alg")?.as_deref() != Some(text) {
                let text = "JWK \"alg\" Parameter and algorithm name mismatch";
                return Err(data_error(cx, text));
            }
            let public = read(cx, (*jwk).into(), "pub")?;
            let public = keys::part(cx, public)?.unwrap_or_else(|| Wiped::new(0));
            match has_seed {
                false => hybrid::public(name, &public, usages, is_extractable),
                true => {
                    let seed = read(cx, (*jwk).into(), "priv")?;
                    let seed = keys::part(cx, seed)?.unwrap_or_else(|| Wiped::new(0));
                    let made = hybrid::private(name, &seed, usages, is_extractable);
                    made.filter(|key| hybrid::raw_public(key).is_some_and(|own| own == public[..]))
                }
            }
        }
        _ => return Ok(None),
    };
    match made {
        Some(key) => Ok(Some(key)),
        None => Err(data_error(cx, INVALID)),
    }
}

// ---- out ------------------------------------------------------------------------------------------

/// The result of `exportKey`.
pub(super) enum Exported {
    Bytes(Wiped),
    /// The members of a JWK after `key_ops` and `ext`, in order.
    Jwk(Vec<JwkPart>),
}

/// The DER prefix of a PKCS#8 structure with a seed: the last byte of the OID, and the sizes.
fn seed_prefix(kind: KeyType) -> Option<[u8; 22]> {
    let (family, last) = match kind {
        KeyType::MlDsa44 => (3, 0x11),
        KeyType::MlDsa65 => (3, 0x12),
        KeyType::MlDsa87 => (3, 0x13),
        KeyType::MlKem512 => (4, 1),
        KeyType::MlKem768 => (4, 2),
        KeyType::MlKem1024 => (4, 3),
        _ => return None,
    };
    let len = kind.seed_len()? as u8;
    Some([
        0x30,
        len + 20,
        0x02,
        0x01,
        0x00,
        0x30,
        0x0b,
        0x06,
        0x09,
        0x60,
        0x86,
        0x48,
        0x01,
        0x65,
        0x03,
        0x04,
        family,
        last,
        0x04,
        len + 2,
        0x80,
        len,
    ])
}

fn pkcs8(key: &KeyData) -> Option<Wiped> {
    if let Some(prefix) = key.key_type().and_then(seed_prefix) {
        let seed = key.seed()?;
        let mut out = Wiped::new(prefix.len() + seed.len());
        let (head, tail) = out.split_at_mut_checked(prefix.len())?;
        head.copy_from_slice(&prefix);
        tail.copy_from_slice(&seed);
        return Some(out);
    }
    key.write_private(Encoding::Pkcs8, false, None).ok()
}

fn spki(key: &KeyData) -> Option<Vec<u8>> {
    // (a key that came as a short point goes out as a long one)
    let long = match key.details().curve {
        Some(curve) => Some(KeyData::new_ec_public(curve, &key.raw_public(false)?)?),
        None => None,
    };
    let key = long.as_deref().unwrap_or(key);
    key.write_public(Encoding::Spki, false).ok()
}

/// `exportKeySync(format, key)`.
pub(super) fn export(cx: &mut Cx<'_>, format: Format, key: &CryptoKeyData) -> JsResult<Exported> {
    let name = key.alg.name;
    let text = name.text();
    if matches!(name, AlgName::Hkdf | AlgName::Pbkdf2) || name.is_argon2() {
        let text = format!("{text} key export is not supported");
        return Err(dom(cx, &text, "NotSupportedError"));
    }
    if !key.is_extractable {
        return Err(dom(cx, "key is not extractable", "InvalidAccessError"));
    }
    let kind = key.kind();
    let is_hybrid = hybrid::is_hybrid(name);
    let is_secret = kind == KeyKind::Secret;
    let is_pqc = is_hybrid
        || name
            .key_type()
            .is_some_and(|kind| kind.seed_len().is_some());
    // `None`: this key has no such form. `Some(None)`: the library failed.
    let made = match format {
        Format::Spki | Format::Pkcs8 if !is_secret && !is_hybrid => {
            let (want, what) = match format {
                Format::Spki => (KeyKind::Public, "Key must be a public key"),
                _ => (KeyKind::Private, "Key must be a private key"),
            };
            if kind != want {
                return Err(dom(cx, what, "InvalidAccessError"));
            }
            Some(match format {
                Format::Spki => spki(&key.key).map(Wiped::from),
                _ => pkcs8(&key.key),
            })
        }
        Format::Jwk => return export_jwk(cx, key).map(Exported::Jwk),
        Format::Raw | Format::RawSecret if is_secret => {
            let has_form = format == Format::RawSecret || name != AlgName::ChaCha20;
            has_form.then(|| key.key.secret_bytes().map(Wiped::from))
        }
        Format::Raw | Format::RawPublic if kind == KeyKind::Public && !name.is_rsa() => {
            let has_form = format == Format::RawPublic || !is_pqc;
            has_form.then(|| {
                match is_hybrid {
                    true => hybrid::raw_public(key),
                    false => key.key.raw_public(false),
                }
                .map(Wiped::from)
            })
        }
        Format::RawSeed if kind == KeyKind::Private && is_pqc => Some(match is_hybrid {
            true => key.seed.clone(),
            false => key.key.seed(),
        }),
        _ => None,
    };
    match made {
        Some(Some(bytes)) => Ok(Exported::Bytes(bytes)),
        Some(None) => {
            let t = Fail::failed("Failed to export key").throw(cx);
            Err(dom_of(cx, FAILED, "OperationError", t))
        }
        None => {
            let text = format!(
                "Unable to export {text} {} key using {} format",
                kind.name(),
                format.text()
            );
            Err(dom(cx, &text, "NotSupportedError"))
        }
    }
}

/// The text of each operation that fails.
pub(super) const FAILED: &str = "The operation failed for an operation-specific reason";

fn export_jwk(cx: &mut Cx<'_>, key: &CryptoKeyData) -> JsResult<Vec<JwkPart>> {
    let name = key.alg.name;
    if hybrid::is_hybrid(name) {
        let none =
            |cx: &mut Cx<'_>| coded(cx, "ERR_CRYPTO_OPERATION_FAILED", "Failed to export JWK");
        let public = hybrid::raw_public(key).ok_or_else(|| none(cx))?;
        let mut out = <Vec<JwkPart>>::from([
            ("kty", Wiped::from(&b"AKP"[..])),
            ("alg", Wiped::from(name.text().as_bytes())),
            ("pub", base64url(&public)),
        ]);
        if let Some(seed) = &key.seed {
            out.push(("priv", base64url(seed)));
        }
        return Ok(out);
    }
    let mut out: Vec<JwkPart> = Vec::new();
    if let Some(alg) = name.jwk_alg(key.alg.hash, key.alg.length.unwrap_or(0)) {
        out.push(("alg", Wiped::from(alg.into_bytes())));
    }
    let members = keys::jwk_members(&key.key, true).map_err(|fail| fail.throw(cx))?;
    for (name, text) in members {
        out.push((name, text));
    }
    Ok(out)
}

/// The object of a JWK.
pub(super) fn jwk_object<'s>(
    cx: &mut Cx<'s>,
    key: &CryptoKeyData,
    members: &[JwkPart],
) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    let is_hybrid = hybrid::is_hybrid(key.alg.name);
    // (`priv` of a hybrid comes last)
    let (first, last) = match is_hybrid {
        true => members.split_at(members.len().min(3)),
        false => members.split_at(0),
    };
    for (name, text) in first {
        let text = cx.new_string_latin1(text)?.into();
        calls::add(cx, o, name, text)?;
    }
    let usages = super::key::usages(cx, key)?;
    calls::add(cx, o, "key_ops", usages)?;
    calls::add(cx, o, "ext", Local::boolean(key.is_extractable))?;
    for (name, text) in last {
        let text = cx.new_string_latin1(text)?.into();
        calls::add(cx, o, name, text)?;
    }
    Ok(o.into())
}

/// The bytes of a JWK for `wrapKey`, as `JSON.stringify` writes its object. (No member needs a `\`.)
/// When `pad8` is true, pads with trailing spaces to a multiple of 8 bytes (for AES-KW).
pub(super) fn jwk_json(key: &CryptoKeyData, members: &[JwkPart], pad8: bool) -> Wiped {
    let list = usage::names(key.usages)
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<String>>();
    let own = format!(
        "\"key_ops\":[{}],\"ext\":{}",
        list.join(","),
        key.is_extractable
    );
    let at = match hybrid::is_hybrid(key.alg.name) {
        true => members.len().min(3),
        false => 0,
    };
    let mut cap = 2 + own.len();
    for (name, text) in members {
        cap += 6 + name.len() + text.len();
    }
    if pad8 {
        cap = cap.next_multiple_of(8);
    }
    let mut buf: Vec<u8> = Vec::with_capacity(cap);
    buf.push(b'{');
    let mut first = true;
    let mut comma = |buf: &mut Vec<u8>| {
        if !first {
            buf.push(b',');
        }
        first = false;
    };
    let push = |buf: &mut Vec<u8>, name: &str, text: &[u8]| {
        buf.push(b'"');
        buf.extend_from_slice(name.as_bytes());
        buf.extend_from_slice(b"\":\"");
        buf.extend_from_slice(text);
        buf.push(b'"');
    };
    for (name, text) in members.get(..at).unwrap_or_default() {
        comma(&mut buf);
        push(&mut buf, name, text);
    }
    comma(&mut buf);
    buf.extend_from_slice(own.as_bytes());
    for (name, text) in members.get(at..).unwrap_or_default() {
        comma(&mut buf);
        push(&mut buf, name, text);
    }
    buf.push(b'}');
    if pad8 {
        buf.resize(buf.len().next_multiple_of(8), b' ');
    }
    Wiped::from(buf)
}

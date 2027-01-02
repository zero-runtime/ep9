// Ported for ep9 from Node.js lib/internal/crypto/keys.js and src/crypto/crypto_keys.cc (v24.22.1).

//! The classes of `KeyObject`, `createSecretKey`, `createPublicKey`, `createPrivateKey`, and how the other functions of
//! `node:crypto` read a key.
//!
//! ```text
//!  a key argument  ─► input(.., use)   node's checks in JS        ─► KeyInput
//!                  ─► KeyInput::load      what node does in C++      ─► Arc<KeyData>
//! ```
//!
//! The two parts are apart because node checks the other arguments of a call between them.

use std::sync::Arc;

use ep9_crypto::cipher::Cipher;
use ep9_crypto::key::{Curve, Encoding, KeyData, KeyKind, KeyType, ReadError};
use ep9_crypto::wiped::Wiped;
use ep9_vm::{Args, Cx, HostTable, JsObject, JsResult, Local, PropAttrs, Throw, WellKnownSymbol};

use super::args::{self, Fail, bytes, bytes_bigint, bytes_of, coded, ossl, text_bytes};
use super::calls::{self, read};
use super::checks::{self, old_kind};
use super::data::Data;
use super::native::{self, Class, Native};
use super::{Item, webcrypto};
use crate::keep::{self, Own};
use crate::node::buffer::{self, Enc};
use crate::node::errors;
use crate::node::process::is_view;
use crate::node::shared;

const FILE: &str = "node:internal/crypto/keys";

// ---- keys of a program ----------------------------------------------------------------------------

/// The key of a KeyObject.
pub(super) fn of_key_object<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
) -> JsResult<Option<Arc<KeyData>>> {
    let Some(id) = native::id_of(cx, data, v)? else {
        return Ok(None);
    };
    Ok(match shared(cx)?.crypto.live.borrow_mut().get(id) {
        Some(Native::KeyObject(key)) => Some(Arc::clone(key)),
        _ => None,
    })
}

pub(super) fn is_key_object<'s>(cx: &mut Cx<'s>, data: Data<'s>, v: Local<'s>) -> JsResult<bool> {
    Ok(of_key_object(cx, data, v)?.is_some())
}

/// The key of a KeyObject or a CryptoKey.
pub(super) fn of_any<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
) -> JsResult<Option<Arc<KeyData>>> {
    let Some(id) = native::id_of(cx, data, v)? else {
        return Ok(None);
    };
    let key = match shared(cx)?.crypto.live.borrow_mut().get(id) {
        Some(Native::KeyObject(key)) => return Ok(Some(Arc::clone(key))),
        Some(Native::CryptoKey(key)) => Arc::clone(&key.key),
        _ => return Ok(None),
    };
    let text = "Passing a CryptoKey to node:crypto functions is deprecated.";
    args::warn_once(cx, "DEP0203", text)?;
    Ok(Some(key))
}

/// A KeyObject of this key.
pub(super) fn key_object<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    key: Arc<KeyData>,
) -> JsResult<Local<'s>> {
    let class = match key.kind() {
        KeyKind::Secret => Class::SecretKeyObject,
        KeyKind::Public => Class::PublicKeyObject,
        KeyKind::Private => Class::PrivateKeyObject,
    };
    let none = Local::undefined();
    let o = class.object(cx, data, none, Some(Native::KeyObject(key)), &[none])?;
    Ok(o.into())
}

/// The bytes of a secret key: those of a key, or of a buffer or a text.
pub(super) enum Secret {
    Key(Arc<KeyData>),
    Bytes(Wiped),
}

impl Secret {
    pub(super) fn of(bytes: Vec<u8>) -> Secret {
        Secret::Bytes(Wiped::from(bytes))
    }

    pub(super) fn bytes(&self) -> &[u8] {
        match self {
            Secret::Key(key) => key.secret_bytes().unwrap_or_default(),
            Secret::Bytes(bytes) => bytes,
        }
    }
}

const BUFFERS: [&str; 4] = ["ArrayBuffer", "Buffer", "TypedArray", "DataView"];

/// The name of a type of arguments.
type TypeText = &'static str;

/// `getKeyTypes`.
fn key_types(has_key_object: bool, has_url: bool) -> Vec<TypeText> {
    let mut all = BUFFERS.to_vec();
    all.push("string");
    if has_key_object {
        all.extend(["KeyObject", "CryptoKey"]);
    }
    if has_url {
        all.push("URL");
    }
    all
}

#[cold]
fn wrong_kind(cx: &mut Cx<'_>, kind: KeyKind, want: &str) -> Throw {
    let text = format!("Invalid key object type {}, expected {want}.", kind.name());
    coded(cx, "ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE", &text)
}

/// `prepareSecretKey(key, encoding)`.
pub(super) fn secret<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    key: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<Secret> {
    if let Some(key) = of_any(cx, data, key)? {
        return match key.kind() {
            KeyKind::Secret => Ok(Secret::Key(key)),
            kind => Err(wrong_kind(cx, kind, "secret")),
        };
    }
    let want = key_types(true, false);
    Ok(Secret::of(args::bytes_or(cx, key, "key", encoding, &want)?))
}

// ---- the formats ----------------------------------------------------------------------------------

/// The `format` of an encoding.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyFormat {
    Pem,
    Der,
    Jwk,
    RawPublic { is_compressed: bool },
    RawPrivate,
    RawSeed,
}

/// The form in which a key goes out.
pub(super) struct KeyOutput {
    format: KeyFormat,
    encoding: Encoding,
    /// The name of a cipher and the passphrase.
    secret: Option<(String, Wiped)>,
}

/// `option(name, prefix)`.
fn option(name: &str, prefix: Option<&str>) -> String {
    format!("{}.{name}", prefix.unwrap_or("options"))
}

fn bad_value<'s>(cx: &mut Cx<'s>, name: &str, prefix: Option<&str>, v: Local<'s>) -> Throw {
    checks::invalid_arg_value(cx, &option(name, prefix), v, None)
}

fn incompatible(cx: &mut Cx<'_>, what: &str, why: &str) -> Throw {
    let text = format!("The selected key encoding {what} {why}.");
    coded(cx, "ERR_CRYPTO_INCOMPATIBLE_KEY_OPTIONS", &text)
}

fn text_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<String>> {
    match v.as_string() {
        Some(text) => cx.to_rust_string(text).map(Some),
        None => Ok(None),
    }
}

/// `parseKeyFormat`.
fn format_of<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    is_input: bool,
    prefix: Option<&str>,
) -> JsResult<KeyFormat> {
    if v.is_undefined() && is_input {
        return Ok(KeyFormat::Pem);
    }
    Ok(match text_of(cx, v)?.as_deref() {
        Some("pem") => KeyFormat::Pem,
        Some("der") => KeyFormat::Der,
        Some("jwk") => KeyFormat::Jwk,
        Some("raw-public") => KeyFormat::RawPublic {
            is_compressed: false,
        },
        Some("raw-private") => KeyFormat::RawPrivate,
        Some("raw-seed") => KeyFormat::RawSeed,
        _ => return Err(bad_value(cx, "format", prefix, v)),
    })
}

/// `parseKeyType`.
fn encoding_of<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    is_needed: bool,
    kind: Option<KeyType>,
    is_public: Option<bool>,
    prefix: Option<&str>,
) -> JsResult<Option<Encoding>> {
    if v.is_undefined() && !is_needed {
        return Ok(None);
    }
    Ok(Some(match text_of(cx, v)?.as_deref() {
        Some("pkcs1") => {
            if kind.is_some_and(|kind| kind != KeyType::Rsa) {
                return Err(incompatible(cx, "pkcs1", "can only be used for RSA keys"));
            }
            Encoding::Pkcs1
        }
        Some("spki") if is_public != Some(false) => Encoding::Spki,
        Some("pkcs8") if is_public != Some(true) => Encoding::Pkcs8,
        Some("sec1") if is_public != Some(true) => {
            if kind.is_some_and(|kind| kind != KeyType::Ec) {
                return Err(incompatible(cx, "sec1", "can only be used for EC keys"));
            }
            Encoding::Sec1
        }
        _ => return Err(bad_value(cx, "type", prefix, v)),
    }))
}

/// `parseKeyFormatAndType`. `kind`: the type of the key that goes out; `None` for a key that comes in.
fn format_and_encoding<'s>(
    cx: &mut Cx<'s>,
    enc: Local<'s>,
    kind: Option<KeyType>,
    is_public: Option<bool>,
    prefix: Option<&str>,
) -> JsResult<(KeyFormat, Option<Encoding>)> {
    let (format_v, type_v) = (read(cx, enc, "format")?, read(cx, enc, "type")?);
    let is_input = kind.is_none();
    let format = format_of(cx, format_v, is_input, prefix)?;
    match format {
        KeyFormat::RawPublic { .. } => {
            if is_public == Some(false) {
                return Err(bad_value(cx, "format", prefix, format_v));
            }
            let is_compressed = match text_of(cx, type_v)?.as_deref() {
                None if type_v.is_undefined() => false,
                Some("uncompressed") => false,
                Some("compressed") => true,
                _ => return Err(bad_value(cx, "type", prefix, type_v)),
            };
            Ok((KeyFormat::RawPublic { is_compressed }, None))
        }
        KeyFormat::RawPrivate | KeyFormat::RawSeed => {
            if is_public == Some(true) {
                return Err(bad_value(cx, "format", prefix, format_v));
            }
            if !type_v.is_undefined() {
                return Err(bad_value(cx, "type", prefix, type_v));
            }
            Ok((format, None))
        }
        _ => {
            let is_needed = (!is_input || format == KeyFormat::Der) && format != KeyFormat::Jwk;
            let encoding = encoding_of(cx, type_v, is_needed, kind, is_public, prefix)?;
            Ok((format, encoding))
        }
    }
}

/// What `parseKeyEncoding` gives.
struct ParsedForm<'s> {
    format: KeyFormat,
    encoding: Option<Encoding>,
    cipher: Local<'s>,
    passphrase: Option<Wiped>,
}

/// `parseKeyEncoding`.
fn parse_encoding<'s>(
    cx: &mut Cx<'s>,
    enc: Local<'s>,
    kind: Option<KeyType>,
    is_public: Option<bool>,
    prefix: Option<&str>,
) -> JsResult<ParsedForm<'s>> {
    let none = Local::undefined();
    let enc = checks::object(cx, enc, "options")?.into();
    let is_input = kind.is_none();
    let (format, encoding) = format_and_encoding(cx, enc, kind, is_public, prefix)?;
    let mut out = ParsedForm {
        format,
        encoding,
        cipher: none,
        passphrase: None,
    };
    if is_public == Some(true) {
        return Ok(out);
    }
    let cipher = read(cx, enc, "cipher")?;
    let passphrase = read(cx, enc, "passphrase")?;
    let text_encoding = read(cx, enc, "encoding")?;
    let has_cipher = !cipher.is_undefined_or_null();
    if matches!(format, KeyFormat::RawPrivate | KeyFormat::RawSeed) {
        if has_cipher || !passphrase.is_undefined() {
            return Err(incompatible(
                cx,
                "raw format",
                "does not support encryption",
            ));
        }
        return Ok(out);
    }
    if !is_input {
        if has_cipher {
            if !cipher.is_string() {
                return Err(bad_value(cx, "cipher", prefix, cipher));
            }
            let name = match encoding {
                Some(Encoding::Pkcs1) => "pkcs1",
                Some(Encoding::Sec1) => "sec1",
                _ => "",
            };
            if format == KeyFormat::Der && !name.is_empty() {
                return Err(incompatible(cx, name, "does not support encryption"));
            }
        } else if !passphrase.is_undefined() {
            let reason = Some("is required when a passphrase is specified");
            return Err(checks::invalid_arg_value(
                cx,
                &option("cipher", prefix),
                cipher,
                reason,
            ));
        }
    }
    let is_checked = match is_input {
        true => !passphrase.is_undefined(),
        false => has_cipher,
    };
    if is_checked {
        let bytes = match passphrase.is_string() {
            true => Some(text_bytes(cx, passphrase, text_encoding)?),
            false => bytes_of(cx, passphrase)?,
        };
        let Some(bytes) = bytes else {
            return Err(bad_value(cx, "passphrase", prefix, passphrase));
        };
        out.passphrase = Some(Wiped::from(bytes));
    }
    out.cipher = cipher;
    Ok(out)
}

/// The form of a key that goes out, of the options `enc`.
pub(super) fn output<'s>(
    cx: &mut Cx<'s>,
    enc: Local<'s>,
    kind: KeyType,
    is_public: bool,
    prefix: Option<&str>,
) -> JsResult<KeyOutput> {
    let parsed = parse_encoding(cx, enc, Some(kind), Some(is_public), prefix)?;
    let secret = match (parsed.cipher.as_string(), parsed.passphrase) {
        (Some(name), Some(pass)) => Some((cx.to_rust_string(name)?, pass)),
        _ => None,
    };
    if let Some((name, _)) = &secret
        && Cipher::of_name(name).is_none()
    {
        return Err(coded(cx, "ERR_CRYPTO_UNKNOWN_CIPHER", "Unknown cipher"));
    }
    Ok(KeyOutput {
        format: parsed.format,
        encoding: parsed.encoding.unwrap_or(Encoding::Pkcs8),
        secret,
    })
}

/// A key in the form `out`. `is_public`: its public part.
pub(super) fn write<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    key: &Arc<KeyData>,
    out: &KeyOutput,
    is_public: bool,
) -> JsResult<Local<'s>> {
    let k = data.object(cx, Item::Keep)?;
    let is_pem = match out.format {
        KeyFormat::Pem => true,
        KeyFormat::Der => false,
        KeyFormat::Jwk => {
            let key = match is_public {
                true => key.public(),
                false => Some(Arc::clone(key)),
            };
            return match key {
                Some(key) => jwk(cx, &key, false).map(Into::into),
                None => Err(coded(
                    cx,
                    "ERR_CRYPTO_OPERATION_FAILED",
                    "Failed to export JWK",
                )),
            };
        }
        KeyFormat::RawPublic { is_compressed } => {
            return raw(cx, k, key, Raw::Public { is_compressed });
        }
        KeyFormat::RawPrivate => return raw(cx, k, key, Raw::Private),
        KeyFormat::RawSeed => return raw(cx, k, key, Raw::Seed),
    };
    let bytes = match is_public {
        true => key.write_public(out.encoding, is_pem).map(Wiped::from),
        false => {
            let secret = out.secret.as_ref();
            let secret = secret.map(|(name, pass)| (name.as_str(), &**pass));
            key.write_private(out.encoding, is_pem, secret)
        }
    };
    let bytes = bytes.map_err(|e| ossl(cx, &e, "Failed to encode key"))?;
    match is_pem {
        true => Ok(cx.new_string_latin1(&bytes)?.into()),
        false => buffer::new_buffer(cx, k, &bytes),
    }
}

/// The kinds of raw bytes of a key.
#[derive(Clone, Copy)]
enum Raw {
    Public { is_compressed: bool },
    Private,
    Seed,
}

fn no_raw(cx: &mut Cx<'_>) -> Throw {
    let text = "The selected key encoding is incompatible with the key type";
    coded(cx, "ERR_CRYPTO_INCOMPATIBLE_KEY_OPTIONS", text)
}

/// The raw bytes of a key as a Buffer.
fn raw<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    key: &KeyData,
    which: Raw,
) -> JsResult<Local<'s>> {
    let kind = key.key_type();
    let is_ec = kind == Some(KeyType::Ec);
    let has_seed = kind.is_some_and(|kind| kind.seed_len().is_some());
    let has_raw = is_ec || kind.is_some_and(KeyType::has_raw);
    let (is_there, text) = match which {
        Raw::Public { .. } if is_ec => (true, "Failed to export EC public key"),
        Raw::Public { .. } => (has_raw, "Failed to get raw public key"),
        Raw::Private if is_ec => (true, "Failed to export EC private key"),
        Raw::Private => (has_raw && !has_seed, "Failed to get raw private key"),
        Raw::Seed => (has_seed, "Failed to get raw seed"),
    };
    if !is_there {
        return Err(no_raw(cx));
    }
    let bytes = match which {
        Raw::Public { is_compressed } => key.raw_public(is_compressed).map(Wiped::from),
        Raw::Private => key.raw_private(),
        Raw::Seed => key.seed(),
    };
    match bytes {
        Some(bytes) => buffer::new_buffer(cx, k, &bytes),
        None => Err(coded(cx, "ERR_CRYPTO_OPERATION_FAILED", text)),
    }
}

// ---- JWK ------------------------------------------------------------------------------------------

/// The text of a part of a JWK.
pub(super) fn base64url(bytes: &[u8]) -> Wiped {
    let mut out: Vec<u8> = Vec::new();
    ep9_platform::simd_codec::base64_encode_vec(bytes, true, false, &mut out);
    Wiped::from(out)
}

/// A member of a JWK: its name and its ASCII text (wiped on drop so secret members do not linger).
pub(super) type JwkPart = (&'static str, Wiped);

/// The members of the JWK of a key. `has_pss`: also of an RSA-PSS key.
pub(super) fn jwk_members(key: &KeyData, has_pss: bool) -> Result<Vec<JwkPart>, Fail> {
    if let Some(bytes) = key.secret_bytes() {
        let parts = [("kty", Wiped::from(&b"oct"[..])), ("k", base64url(bytes))];
        return Ok(<Vec<JwkPart>>::from(parts));
    }
    let failed = || Fail::failed("Failed to export JWK");
    let is_private = key.is_private();
    let mut out: Vec<JwkPart> = Vec::new();
    match key.key_type() {
        Some(kind) if kind == KeyType::Rsa || (has_pss && kind == KeyType::RsaPss) => {
            out.push(("kty", Wiped::from(&b"RSA"[..])));
            let parts = key.rsa_parts();
            let parts = parts.ok_or_else(|| Fail::failed("Failed to export RSA private key"))?;
            out.extend(parts.iter().map(|(name, bytes)| (*name, base64url(bytes))));
        }
        Some(KeyType::Ec) => {
            let curve = key.details().curve.ok_or_else(failed)?;
            let (x, y) = key.ec_point().ok_or_else(failed)?;
            let Some(name) = curve.jwk_name() else {
                let text = format!("Unsupported JWK EC curve: {}.", curve.name());
                return Err(Fail::code("ERR_CRYPTO_JWK_UNSUPPORTED_CURVE", text));
            };
            out.push(("kty", Wiped::from(&b"EC"[..])));
            out.push(("x", base64url(&x)));
            out.push(("y", base64url(&y)));
            out.push(("crv", Wiped::from(name.as_bytes())));
            if is_private {
                out.push(("d", base64url(&key.raw_private().ok_or_else(failed)?)));
            }
        }
        Some(kind) if kind.has_raw() => {
            let is_akp = kind.seed_len().is_some();
            let [kty, name, public, private] = match is_akp {
                true => ["AKP", "alg", "pub", "priv"],
                false => ["OKP", "crv", "x", "d"],
            };
            let kind = kind.web_name().unwrap_or_default();
            out.push(("kty", Wiped::from(kty.as_bytes())));
            out.push((name, Wiped::from(kind.as_bytes())));
            out.push((
                public,
                base64url(&key.raw_public(false).ok_or_else(failed)?),
            ));
            if is_private {
                let bytes = match is_akp {
                    true => key.seed(),
                    false => key.raw_private(),
                };
                let none = || Fail::failed("key does not have an available seed");
                out.push((private, base64url(&bytes.ok_or_else(none)?)));
            }
        }
        _ => {
            let text = "Unsupported JWK Key Type.";
            return Err(Fail::code("ERR_CRYPTO_JWK_UNSUPPORTED_KEY_TYPE", text));
        }
    }
    Ok(out)
}

/// The JWK of a key.
pub(super) fn jwk<'s>(
    cx: &mut Cx<'s>,
    key: &KeyData,
    has_pss: bool,
) -> JsResult<Local<'s, JsObject>> {
    let members = jwk_members(key, has_pss).map_err(|fail| fail.throw(cx))?;
    let o = cx.new_object();
    for (name, text) in &members {
        let text = cx.new_string_latin1(text)?.into();
        calls::add(cx, o, name, text)?;
    }
    Ok(o)
}

#[cold]
fn bad_jwk(cx: &mut Cx<'_>, text: &str) -> Throw {
    coded(cx, "ERR_CRYPTO_INVALID_JWK", text)
}

/// The bytes of the property `name` of a JWK; `None` if it is no string.
pub(super) fn part<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Wiped>> {
    match v.as_string() {
        Some(text) => Ok(Some(Wiped::from(buffer::text_bytes(
            cx,
            text,
            Enc::Base64url,
        )?))),
        None => Ok(None),
    }
}

/// The secret key of a JWK.
pub(super) fn secret_of_jwk<'s>(cx: &mut Cx<'s>, jwk: Local<'s>) -> JsResult<Arc<KeyData>> {
    let v = read(cx, jwk, "k")?;
    match part(cx, v)? {
        Some(bytes) => Ok(KeyData::secret_of(bytes)),
        None => Err(bad_jwk(cx, "Invalid JWK secret key format")),
    }
}

/// `ImportJWKFromArgs`: the public or private key of a JWK.
pub(super) fn key_of_jwk<'s>(cx: &mut Cx<'s>, jwk: Local<'s>) -> JsResult<Arc<KeyData>> {
    let kty = read(cx, jwk, "kty")?;
    let Some(kty) = text_of(cx, kty)? else {
        return Err(bad_jwk(cx, "Invalid JWK format"));
    };
    match kty.as_str() {
        "RSA" => rsa_of_jwk(cx, jwk),
        "EC" => ec_of_jwk(cx, jwk),
        "OKP" => raw_of_jwk(cx, jwk, false),
        "AKP" => raw_of_jwk(cx, jwk, true),
        _ => Err(bad_jwk(
            cx,
            &format!("{kty} is not a supported JWK key type"),
        )),
    }
}

fn rsa_of_jwk<'s>(cx: &mut Cx<'s>, jwk: Local<'s>) -> JsResult<Arc<KeyData>> {
    const TEXT: &str = "Invalid JWK RSA key";
    let mut values = [Local::undefined(); 4];
    for (to, name) in values.iter_mut().zip(["n", "e", "d", "oth"]) {
        *to = read(cx, jwk, name)?;
    }
    let [n, e, d, oth] = values;
    let is_public = d.is_undefined();
    // (a key of more than 2 primes is one that the library does not take)
    if !n.is_string() || !e.is_string() || !(is_public || d.is_string()) || !oth.is_undefined() {
        return Err(bad_jwk(cx, TEXT));
    }
    let (n, e) = (part(cx, n)?, part(cx, e)?);
    let (Some(n), Some(e)) = (n, e) else {
        return Err(bad_jwk(cx, TEXT));
    };
    let key = if is_public {
        KeyData::new_rsa([&n, &e], None)
    } else {
        let mut parts: [Option<Wiped>; 6] = Default::default();
        for (to, name) in parts.iter_mut().zip(["d", "p", "q", "dp", "dq", "qi"]) {
            let v = read(cx, jwk, name)?;
            *to = part(cx, v)?;
        }
        let [Some(d), Some(p), Some(q), Some(dp), Some(dq), Some(qi)] = &parts else {
            return Err(bad_jwk(cx, TEXT));
        };
        KeyData::new_rsa([&n, &e], Some([d, p, q, dp, dq, qi]))
    };
    key.ok_or_else(|| bad_jwk(cx, TEXT))
}

fn ec_of_jwk<'s>(cx: &mut Cx<'s>, jwk: Local<'s>) -> JsResult<Arc<KeyData>> {
    const TEXT: &str = "Invalid JWK EC key";
    let curve = read(cx, jwk, "crv")?;
    let Some(curve) = text_of(cx, curve)? else {
        return Err(bad_jwk(cx, TEXT));
    };
    let Some(curve) = Curve::of_name(&curve) else {
        return Err(coded(
            cx,
            "ERR_CRYPTO_INVALID_CURVE",
            "Invalid EC curve name",
        ));
    };
    let mut values = [Local::undefined(); 3];
    for (to, name) in values.iter_mut().zip(["x", "y", "d"]) {
        *to = read(cx, jwk, name)?;
    }
    let [x, y, d] = values;
    let (x, y, secret) = (part(cx, x)?, part(cx, y)?, part(cx, d)?);
    let (Some(x), Some(y)) = (x, y) else {
        return Err(bad_jwk(cx, TEXT));
    };
    if !d.is_undefined() && secret.is_none() {
        return Err(bad_jwk(cx, TEXT));
    }
    let key = KeyData::new_ec(curve, &x, &y, secret.as_deref());
    key.ok_or_else(|| bad_jwk(cx, TEXT))
}

fn raw_of_jwk<'s>(cx: &mut Cx<'s>, jwk: Local<'s>, is_akp: bool) -> JsResult<Arc<KeyData>> {
    let (names, text) = match is_akp {
        true => (["alg", "pub", "priv"], "Invalid JWK AKP key"),
        false => (["crv", "x", "d"], "Invalid JWK OKP key"),
    };
    let mut values = [Local::undefined(); 3];
    for (to, name) in values.iter_mut().zip(names) {
        *to = read(cx, jwk, name)?;
    }
    let [name, public, private] = values;
    let is_good = public.is_string() && (private.is_undefined() || private.is_string());
    // (an OKP key has its types checked first, an AKP key its algorithm)
    if !is_akp && (!name.is_string() || !is_good) {
        return Err(bad_jwk(cx, text));
    }
    let name = text_of(cx, name)?.unwrap_or_default();
    let kind = KeyType::of_web_name(&name)
        .filter(|kind| kind.has_raw() && kind.seed_len().is_some() == is_akp);
    let Some(kind) = kind else {
        let text = match is_akp {
            true => "Unsupported JWK AKP \"alg\"",
            false => text,
        };
        return Err(bad_jwk(cx, text));
    };
    let (public, private) = (part(cx, public)?, part(cx, private)?);
    let Some(public) = public.filter(|_| is_good) else {
        return Err(bad_jwk(cx, text));
    };
    let key = match &private {
        None => KeyData::from_raw_public(kind, &public),
        Some(private) => {
            let key = match is_akp {
                true => KeyData::from_seed(kind, private),
                false => KeyData::from_raw_private(kind, private),
            };
            // (the two parts must be of one key)
            key.filter(|key| key.raw_public(false).is_some_and(|own| own == *public))
        }
    };
    key.ok_or_else(|| bad_jwk(cx, text))
}

// ---- a key that comes in --------------------------------------------------------------------------

/// What a key argument is for (`kConsumePublic` and the others).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Use {
    ConsumePublic,
    ConsumePrivate,
    CreatePublic,
    CreatePrivate,
}

impl Use {
    fn is_private(self) -> bool {
        matches!(self, Use::ConsumePrivate | Use::CreatePrivate)
    }
}

/// A key argument after node's checks.
pub(super) enum KeyInput<'s> {
    Key(Arc<KeyData>),
    Text {
        bytes: Wiped,
        is_pem: bool,
        encoding: Option<Encoding>,
        passphrase: Option<Wiped>,
    },
    Jwk(Local<'s>),
    Raw {
        bytes: Wiped,
        format: KeyFormat,
        kind: String,
        curve: String,
    },
    /// The path of a file, for a URL.
    Store {
        path: String,
        passphrase: Option<Wiped>,
    },
}

fn check_kind<'s>(cx: &mut Cx<'s>, kind: KeyKind, usage: Use, v: Local<'s>) -> JsResult<()> {
    if usage == Use::CreatePrivate {
        let want = key_types(false, true);
        return Err(checks::invalid_arg_type(cx, "key", &want, v));
    }
    if kind != KeyKind::Private {
        if usage != Use::ConsumePublic {
            return Err(wrong_kind(cx, kind, "private"));
        }
        if kind != KeyKind::Public {
            return Err(wrong_kind(cx, kind, "private or public"));
        }
    }
    Ok(())
}

/// The `href` of a URL object, or `None`.
fn url_href<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Local<'s>>> {
    if !v.is_object() {
        return Ok(None);
    }
    let brands = keep::own(cx, Own::UrlBrands)?;
    let Some(brand) = brands.as_array().and_then(|b| cx.dense_element(b, 0)) else {
        return Ok(None);
    };
    let Some(brand) = cx.as_key(brand) else {
        return Ok(None);
    };
    match cx.private_get(v, brand) {
        Some(_) => read(cx, v, "href").map(Some),
        None => Ok(None),
    }
}

/// `prepareStorePrivateKey`: a key behind a URL. Only files are there.
fn store<'s>(
    cx: &mut Cx<'s>,
    url: Local<'s>,
    href: Local<'s>,
    name: &str,
    passphrase: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<KeyInput<'s>> {
    let mut path = text_of(cx, href)?.unwrap_or_default();
    if path.starts_with("file:") {
        let k = keep::of_global(cx)?;
        let module = crate::node::get(cx, k, "node:url")?;
        let f = read(cx, module, "fileURLToPath")?;
        let v = calls::call(cx, f, Local::undefined(), &[href])?;
        path = text_of(cx, v)?.unwrap_or_default();
    }
    if path.contains('\0') {
        let reason = Some("must be a URL without null bytes");
        return Err(checks::invalid_arg_value(cx, name, url, reason));
    }
    let passphrase = match passphrase.is_undefined() {
        true => None,
        false => {
            let bytes = match passphrase.is_string() {
                true => Some(text_bytes(cx, passphrase, encoding)?),
                false => bytes_of(cx, passphrase)?,
            };
            match bytes {
                Some(bytes) => Some(Wiped::from(bytes)),
                None => return Err(bad_value(cx, "passphrase", Some(name), passphrase)),
            }
        }
    };
    Ok(KeyInput::Store { path, passphrase })
}

/// `prepareAsymmetricKey(key, ctx, name)`.
pub(super) fn input<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
    usage: Use,
    name: &str,
) -> JsResult<KeyInput<'s>> {
    let none = Local::undefined();
    let pem = |bytes: Vec<u8>| KeyInput::Text {
        bytes: Wiped::from(bytes),
        is_pem: true,
        encoding: None,
        passphrase: None,
    };
    if v.is_string() {
        return Ok(pem(text_bytes(cx, v, none)?));
    }
    if is_view(cx, v) {
        return Ok(pem(bytes_of(cx, v)?.unwrap_or_default()));
    }
    if let Some(key) = of_any(cx, data, v)? {
        check_kind(cx, key.kind(), usage, v)?;
        return Ok(KeyInput::Key(key));
    }
    if usage.is_private()
        && let Some(href) = url_href(cx, v)?
    {
        return store(cx, v, href, name, none, none);
    }
    if let Some(bytes) = bytes_of(cx, v)? {
        return Ok(pem(bytes));
    }
    // (`typeof key === 'object'`: null too, whose `key` cannot be read)
    if v.is_null() {
        let text = "Cannot destructure property 'key' of 'key' as it is null.";
        return Err(calls::type_error(cx, text));
    }
    if !v.is_object() || v.is_callable() {
        let want = key_types(usage != Use::CreatePrivate, usage.is_private());
        return Err(checks::invalid_arg_type(cx, name, &want, v));
    }
    input_of_options(cx, data, v, usage, name)
}

/// `prepareAsymmetricKeyOptions`.
fn input_of_options<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
    usage: Use,
    name: &str,
) -> JsResult<KeyInput<'s>> {
    let mut values = [Local::undefined(); 4];
    for (to, name) in values
        .iter_mut()
        .zip(["key", "encoding", "format", "properties"])
    {
        *to = read(cx, v, name)?;
    }
    let [key, encoding, format, _] = values;
    let key_name = format!("{name}.key");
    if let Some(inner) = of_any(cx, data, key)? {
        check_kind(cx, inner.kind(), usage, key)?;
        return Ok(KeyInput::Key(inner));
    }
    if usage.is_private()
        && let Some(href) = url_href(cx, key)?
    {
        let passphrase = read(cx, v, "passphrase")?;
        return store(cx, key, href, name, passphrase, encoding);
    }
    let format_name = text_of(cx, format)?.unwrap_or_default();
    match format_name.as_str() {
        "jwk" => {
            let key = checks::object(cx, key, &key_name)?;
            return Ok(KeyInput::Jwk(key.into()));
        }
        "raw-public" | "raw-private" | "raw-seed" => {
            if usage.is_private() && format_name == "raw-public" {
                return Err(bad_value(cx, "format", Some(name), format));
            }
            let Some(bytes) = bytes_of(cx, key)? else {
                return Err(checks::invalid_arg_type(cx, &key_name, &BUFFERS, key));
            };
            let kind = read(cx, v, "asymmetricKeyType")?;
            let kind = checks::string(cx, kind, &format!("{name}.asymmetricKeyType"))?;
            let kind = cx.to_rust_string(kind)?;
            let curve = read(cx, v, "namedCurve")?;
            if kind == "ec" {
                checks::string(cx, curve, &format!("{name}.namedCurve"))?;
            }
            return Ok(KeyInput::Raw {
                bytes: Wiped::from(bytes),
                format: match format_name.as_str() {
                    "raw-public" => KeyFormat::RawPublic {
                        is_compressed: false,
                    },
                    "raw-private" => KeyFormat::RawPrivate,
                    _ => KeyFormat::RawSeed,
                },
                kind,
                curve: text_of(cx, curve)?.unwrap_or_default(),
            });
        }
        _ => {}
    }
    let bytes = match key.is_string() {
        true => Some(text_bytes(cx, key, encoding)?),
        false => bytes_of(cx, key)?,
    };
    let Some(bytes) = bytes else {
        let want = key_types(usage != Use::CreatePrivate, usage.is_private());
        return Err(checks::invalid_arg_type(cx, &key_name, &want, key));
    };
    let is_public = usage.is_private().then_some(false);
    let parsed = parse_encoding(cx, v, None, is_public, Some(name))?;
    Ok(KeyInput::Text {
        bytes: Wiped::from(bytes),
        is_pem: parsed.format == KeyFormat::Pem,
        encoding: parsed.encoding,
        passphrase: parsed.passphrase,
    })
}

#[cold]
fn read_failed(cx: &mut Cx<'_>, e: ReadError, text: &str) -> Throw {
    match e {
        ReadError::NeedPassphrase => {
            let text = "Passphrase required for encrypted key";
            coded(cx, "ERR_MISSING_PASSPHRASE", text)
        }
        ReadError::NotRecognized => calls::error(cx, text),
        ReadError::Failed(e) => ossl(cx, &e, text),
    }
}

impl<'s> KeyInput<'s> {
    /// The key. `is_private`: it must be a private one; else it is one of both kinds.
    pub(super) fn load(self, cx: &mut Cx<'s>, is_private: bool) -> JsResult<Arc<KeyData>> {
        const PRIVATE: &str = "Failed to read private key";
        const ANY: &str = "Failed to read asymmetric key";
        match self {
            KeyInput::Key(key) => Ok(key),
            KeyInput::Jwk(jwk) => {
                let key = key_of_jwk(cx, jwk)?;
                match is_private && !key.is_private() {
                    true => Err(bad_jwk(cx, "JWK does not contain private key material")),
                    false => Ok(key),
                }
            }
            KeyInput::Raw {
                bytes,
                format,
                kind,
                curve,
            } => of_raw(cx, &bytes, format, &kind, &curve),
            KeyInput::Store { path, passphrase } => {
                const TEXT: &str = "Failed to load private key through an OpenSSL STORE loader";
                let fail = |cx: &mut Cx<'_>, text| coded(cx, "ERR_CRYPTO_OPERATION_FAILED", text);
                let Ok(bytes) = std::fs::read(&path) else {
                    return Err(fail(cx, TEXT));
                };
                let bytes = Wiped::from(bytes);
                let pass = passphrase.as_deref();
                match KeyData::read_private(&bytes, Encoding::Pkcs8, true, pass) {
                    Ok(key) => Ok(key),
                    Err(ReadError::NotRecognized) => {
                        let der = KeyData::read_private(&bytes, Encoding::Pkcs8, false, pass);
                        der.map_err(|_| {
                            fail(cx, "No private key found through the OpenSSL STORE loader")
                        })
                    }
                    Err(e) => Err(read_failed(cx, e, TEXT)),
                }
            }
            KeyInput::Text {
                bytes,
                is_pem,
                encoding,
                passphrase,
            } => {
                let pass = passphrase.as_deref();
                if !is_private {
                    let read = match (is_pem, encoding) {
                        (true, _) => Some(KeyData::read_public_pem(&bytes)),
                        (_, Some(Encoding::Spki)) => {
                            Some(KeyData::read_public_der(&bytes, Encoding::Spki))
                        }
                        (_, Some(Encoding::Pkcs1)) if !KeyData::looks_private_pkcs1(&bytes) => {
                            Some(KeyData::read_public_der(&bytes, Encoding::Pkcs1))
                        }
                        _ => None,
                    };
                    match read {
                        Some(Ok(key)) => return Ok(key),
                        // (a PEM that holds no public key: maybe a private one)
                        Some(Err(ReadError::NotRecognized)) if is_pem => {}
                        Some(Err(e)) => return Err(read_failed(cx, e, ANY)),
                        None => {}
                    }
                }
                // (a PEM says itself what it is)
                let encoding = encoding.unwrap_or(Encoding::Pkcs8);
                KeyData::read_private(&bytes, encoding, is_pem, pass)
                    .map_err(|e| read_failed(cx, e, PRIVATE))
            }
        }
    }
}

/// `ImportRawKey`.
fn of_raw(
    cx: &mut Cx<'_>,
    bytes: &[u8],
    format: KeyFormat,
    name: &str,
    curve: &str,
) -> JsResult<Arc<KeyData>> {
    let bad = |cx: &mut Cx<'_>, text: &str| coded(cx, "ERR_INVALID_ARG_VALUE", text);
    let Some(kind) = KeyType::of_name(name) else {
        // (node's text ends where a text of C ends)
        let name = name.split('\0').next().unwrap_or_default();
        return Err(bad(cx, &format!("Invalid asymmetricKeyType: {name}")));
    };
    let private = match kind.seed_len() {
        Some(_) => KeyFormat::RawSeed,
        None => KeyFormat::RawPrivate,
    };
    let is_public = matches!(format, KeyFormat::RawPublic { .. });
    if !(kind == KeyType::Ec || kind.has_raw()) || !(is_public || format == private) {
        return Err(no_raw(cx));
    }
    let key = if kind == KeyType::Ec {
        let Some(curve) = Curve::of_name(curve) else {
            return Err(coded(
                cx,
                "ERR_CRYPTO_INVALID_CURVE",
                "Invalid EC curve name",
            ));
        };
        match is_public {
            true => KeyData::new_ec_public(curve, bytes),
            false => KeyData::new_ec_private(curve, bytes),
        }
    } else {
        match format {
            KeyFormat::RawPublic { .. } => KeyData::from_raw_public(kind, bytes),
            KeyFormat::RawSeed => KeyData::from_seed(kind, bytes),
            _ => KeyData::from_raw_private(kind, bytes),
        }
    };
    key.ok_or_else(|| bad(cx, "Invalid key data"))
}

/// The public part of a key.
pub(super) fn public_of(cx: &mut Cx<'_>, key: &KeyData) -> JsResult<Arc<KeyData>> {
    match key.public() {
        Some(key) => Ok(key),
        None => Err(Fail::failed("Failed to read asymmetric key").throw(cx)),
    }
}

// ---- createSecretKey and the others ---------------------------------------------------------------

fn create_secret_key<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let v = args.get(0);
    let bytes = match v.is_string() {
        true => bytes(cx, v, "key", args.get(1))?,
        false => match bytes_of(cx, v)? {
            Some(bytes) => bytes,
            None => return Err(checks::invalid_arg_type(cx, "key", &BUFFERS, v)),
        },
    };
    let key = KeyData::secret_of(Wiped::from(bytes));
    let o = key_object(cx, data, key)?;
    old_kind(cx, nt, o)
}

fn create_public_key<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let input = input(cx, data, args.get(0), Use::CreatePublic, "key")?;
    let key = input.load(cx, false)?;
    let key = match key.is_private() {
        true => public_of(cx, &key)?,
        false => key,
    };
    let o = key_object(cx, data, key)?;
    old_kind(cx, nt, o)
}

fn create_private_key<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let input = input(cx, data, args.get(0), Use::CreatePrivate, "key")?;
    let key = input.load(cx, true)?;
    let o = key_object(cx, data, key)?;
    old_kind(cx, nt, o)
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 3] = [
    ("createSecretKey", 2, create_secret_key),
    ("createPublicKey", 1, create_public_key),
    ("createPrivateKey", 1, create_private_key),
];

// ---- the classes ----------------------------------------------------------------------------------

pub(super) fn class(t: &mut HostTable) {
    const TAG: PropAttrs = PropAttrs {
        writable: false,
        enumerable: false,
        configurable: true,
    };
    t.file(FILE);
    t.class("KeyObject", 2, new_key_object);
    t.getter("type", get_type);
    t.method("toCryptoKey", 3, to_crypto_key);
    t.method("equals", 1, equals);
    t.text(WellKnownSymbol::TO_STRING_TAG, "KeyObject")
        .attrs(TAG);
    t.on_class();
    t.method("from", 1, from);
}

pub(super) fn secret_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("SecretKeyObject", 1, no_handle);
    t.getter("symmetricKeySize", get_size);
    t.method("export", 1, export_secret);
}

pub(super) fn asymmetric_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("AsymmetricKeyObject", 0, no_handle);
    t.getter("asymmetricKeyType", get_key_type);
    t.getter("asymmetricKeyDetails", get_details);
}

pub(super) fn public_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("PublicKeyObject", 1, no_handle);
    t.method("export", 1, export_public);
}

pub(super) fn private_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("PrivateKeyObject", 1, no_handle);
    t.method("export", 1, export_private);
}

/// `new KeyObject(type, handle)`: a program has no handle to give.
fn new_key_object<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(webcrypto::no_call(cx, &args));
    }
    let kind = args.get(0);
    let name = text_of(cx, kind)?.unwrap_or_default();
    if !["secret", "public", "private"].contains(&name.as_str()) {
        return Err(checks::invalid_arg_value(cx, "type", kind, None));
    }
    Err(checks::invalid_arg_type(
        cx,
        "handle",
        &["object"],
        args.get(1),
    ))
}

fn no_handle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(webcrypto::no_call(cx, &args));
    }
    Err(checks::invalid_arg_type(
        cx,
        "handle",
        &["object"],
        args.get(0),
    ))
}

/// The key of `this`.
fn key_of_this<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(Data<'s>, Arc<KeyData>)> {
    let data = Data::of(cx, args)?;
    match of_key_object(cx, data, this)? {
        Some(key) => Ok((data, key)),
        None => Err(errors::invalid_this(cx, "KeyObject")),
    }
}

/// [`key_of_this`] for a class of public and private keys (`is_secret`: for the one of secret keys).
fn key_of_class<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    is_secret: bool,
) -> JsResult<(Data<'s>, Arc<KeyData>)> {
    let (data, key) = key_of_this(cx, this, args)?;
    if (key.kind() == KeyKind::Secret) == is_secret {
        return Ok((data, key));
    }
    let class = match is_secret {
        true => "SecretKeyObject",
        false => "AsymmetricKeyObject",
    };
    Err(errors::invalid_this(cx, class))
}

fn get_type<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, key) = key_of_this(cx, this, &args)?;
    Ok(cx.key(key.kind().name()).value())
}

fn get_size<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, key) = key_of_class(cx, this, &args, true)?;
    let len = key.secret_bytes().unwrap_or_default().len();
    Ok(Local::number(len as f64))
}

fn get_key_type<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, key) = key_of_class(cx, this, &args, false)?;
    Ok(match key.key_type() {
        Some(kind) => cx.key(kind.name()).value(),
        None => Local::undefined(),
    })
}

/// `asymmetricKeyDetails`: a new object each time, a copy of the one that the key keeps.
fn get_details<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, key) = key_of_class(cx, this, &args, false)?;
    let kept = native::first(cx, data, this)?;
    if let Some(kept) = kept.as_array() {
        let count = cx.dense_element(kept, 0).and_then(|n| n.as_int32());
        let like = cx.dense_element(kept, 1).and_then(|o| o.as_object());
        let mut values = [Local::undefined(); 8];
        for (i, to) in (2..).zip(values.iter_mut()) {
            *to = cx.dense_element(kept, i).unwrap_or(Local::undefined());
        }
        let count = count.and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
        if let (Some(like), Some(values)) = (like, values.get(..count))
            && let Some(o) = cx.new_object_from(like, values)
        {
            return Ok(o.into());
        }
    }
    let (list, count) = details(cx, &key)?;
    let list = list.get(..count).unwrap_or_default();
    let o = cx.new_object();
    for (name, v) in list {
        calls::add(cx, o, name, *v)?;
    }
    if count != 0 {
        let none = Local::undefined();
        let proto = cx.intrinsic(ep9_vm::IntrinsicId::ObjectPrototype);
        let mut fields = [(cx.key(""), none); DETAILS];
        let mut kept = [none; DETAILS + 2];
        for ((field, v), (name, own)) in fields.iter_mut().zip(kept.iter_mut().skip(2)).zip(list) {
            *field = (cx.key(name), *own);
            *v = *own;
        }
        let like = cx.new_template(proto, fields.get(..count).unwrap_or_default());
        kept[0] = Local::int32(count as i32);
        kept[1] = like.into();
        let kept = cx.new_record(kept.get(..count + 2).unwrap_or_default());
        native::set_first(cx, data, this, kept.into())?;
    }
    Ok(o.into())
}

/// The most properties of an `asymmetricKeyDetails`.
const DETAILS: usize = 8;

/// The properties of `asymmetricKeyDetails`, and their count.
pub(super) fn details<'s>(
    cx: &mut Cx<'s>,
    key: &KeyData,
) -> JsResult<([(&'static str, Local<'s>); DETAILS], usize)> {
    let details = key.details();
    let mut out = [("", Local::undefined()); DETAILS];
    let mut count = 0;
    let mut push = |one| {
        if let Some(to) = out.get_mut(count) {
            *to = one;
            count += 1;
        }
    };
    if let Some(bits) = details.modulus_bits {
        push(("modulusLength", Local::number(bits as f64)));
    }
    if let Some(e) = &details.exponent {
        push(("publicExponent", bytes_bigint(cx, e)?));
    }
    if let Some(bits) = details.divisor_bits {
        push(("divisorLength", Local::number(bits as f64)));
    }
    if let Some(curve) = details.curve {
        push(("namedCurve", calls::text(cx, curve.name())?));
    }
    if let Some(pss) = &details.pss {
        push(("hashAlgorithm", calls::text(cx, pss.hash.name())?));
        push(("mgf1HashAlgorithm", calls::text(cx, pss.mgf1.name())?));
        push(("saltLength", Local::number(f64::from(pss.salt))));
    }
    Ok((out, count))
}

fn equals<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let other = args.get(0);
    let Some(b) = of_key_object(cx, data, other)? else {
        let want = ["KeyObject"];
        return Err(checks::invalid_arg_type(cx, "otherKeyObject", &want, other));
    };
    let (_, a) = key_of_this(cx, this, &args)?;
    Ok(Local::boolean(a.equals(&b)))
}

fn to_crypto_key<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let values = [args.get(0), args.get(1), args.get(2)];
    webcrypto::of_key_object(cx, data, values, |cx| Ok(key_of_this(cx, this, &args)?.1))
}

/// `KeyObject.from(cryptoKey)`.
fn from<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let v = args.get(0);
    let Some(key) = webcrypto::of_crypto_key(cx, data, v)? else {
        return Err(checks::invalid_arg_type(cx, "key", &["CryptoKey"], v));
    };
    if !key.is_extractable {
        let text = "Passing a non-extractable CryptoKey to KeyObject.from() is deprecated.";
        args::warn_once(cx, "DEP0204", text)?;
    }
    if key.second.is_some() {
        let reason = Some("cannot be represented by a single KeyObject");
        return Err(checks::invalid_arg_value(cx, "key", v, reason));
    }
    key_object(cx, data, Arc::clone(&key.key))
}

fn export_secret<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, key) = key_of_class(cx, this, &args, true)?;
    let options = args.get(0);
    if !options.is_undefined() {
        let options = checks::object(cx, options, "options")?;
        let format = read(cx, options.into(), "format")?;
        match text_of(cx, format)?.as_deref() {
            Some("jwk") => return Ok(jwk(cx, &key, false)?.into()),
            Some("buffer") => {}
            None if format.is_undefined() => {}
            _ => {
                let reason = Some("must be one of: undefined, 'buffer', 'jwk'");
                let name = "options.format";
                return Err(checks::invalid_arg_value(cx, name, format, reason));
            }
        }
    }
    let k = data.object(cx, Item::Keep)?;
    buffer::new_buffer(cx, k, key.secret_bytes().unwrap_or_default())
}

/// `options?.format`, as a text.
fn format_text<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<(Local<'s>, String)> {
    if options.is_undefined_or_null() {
        return Ok((Local::undefined(), String::new()));
    }
    let v = read(cx, options, "format")?;
    let text = text_of(cx, v)?.unwrap_or_default();
    Ok((v, text))
}

fn export_public<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, key) = key_of_class(cx, this, &args, false)?;
    let options = args.get(0);
    let (_, format) = format_text(cx, options)?;
    let kind = key.key_type();
    match format.as_str() {
        "jwk" => return Ok(jwk(cx, &key, false)?.into()),
        "raw-public" => {
            let mut is_compressed = false;
            if kind == Some(KeyType::Ec) {
                let v = read(cx, options, "type")?;
                is_compressed = match text_of(cx, v)?.as_deref() {
                    None if v.is_undefined() => false,
                    Some("uncompressed") => false,
                    Some("compressed") => true,
                    _ => {
                        let reason = Some("must be one of: 'compressed', 'uncompressed'");
                        return Err(checks::invalid_arg_value(cx, "options.type", v, reason));
                    }
                };
            }
            let k = data.object(cx, Item::Keep)?;
            return raw(cx, k, &key, Raw::Public { is_compressed });
        }
        _ => {}
    }
    let out = output(cx, options, kind.unwrap_or(KeyType::Dh), true, None)?;
    write(cx, data, &key, &out, true)
}

fn export_private<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, key) = key_of_class(cx, this, &args, false)?;
    let options = args.get(0);
    if !options.is_undefined_or_null() && !read(cx, options, "passphrase")?.is_undefined() {
        let (v, format) = format_text(cx, options)?;
        if format != "pem" && format != "der" {
            let text = match v.is_undefined() {
                true => "undefined".to_owned(),
                false => cx.to_rust_string(v)?,
            };
            return Err(incompatible(cx, &text, "does not support encryption"));
        }
    }
    let k = data.object(cx, Item::Keep)?;
    let (_, format) = format_text(cx, options)?;
    match format.as_str() {
        "jwk" => return Ok(jwk(cx, &key, false)?.into()),
        "raw-private" => return raw(cx, k, &key, Raw::Private),
        "raw-seed" => return raw(cx, k, &key, Raw::Seed),
        _ => {}
    }
    let kind = key.key_type().unwrap_or(KeyType::Dh);
    let out = output(cx, options, kind, false, None)?;
    write(cx, data, &key, &out, false)
}

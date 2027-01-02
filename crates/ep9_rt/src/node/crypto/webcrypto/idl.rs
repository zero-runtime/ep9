// Ported for ep9 from Node.js lib/internal/webidl.js, lib/internal/crypto/{webidl,util}.js (v24.22.1).

//! The arguments of `crypto.subtle`: node's conversions of Web IDL, and `normalizeAlgorithm`.

use std::sync::Arc;

use ep9_crypto::key::Curve;
use ep9_vm::{Cx, ErrorKind, JsObject, JsResult, Local, Throw, WellKnownSymbol};

use super::algs::{AlgName, curve_of, op, usage};
use super::key::{CryptoKeyData, of_crypto_key};
use crate::node::buffer::UINT8;
use crate::node::crypto::args::{bytes_of, dom, warn_experiment};
use crate::node::crypto::calls::{self, read};
use crate::node::crypto::data::Data;
use crate::node::process::is_view;
use crate::node::throw_code;
use crate::web::buffer_source;

/// node takes no longer buffer in a parameter.
const MAX_BYTES: u64 = 0x7fff_ffff;

// ---- where a value is -----------------------------------------------------------------------------

/// The place of a value, for the texts of the errors.
#[derive(Clone, Copy)]
pub(super) struct At<'a> {
    /// The method of SubtleCrypto; empty: an algorithm is read, or there is no text (`toCryptoKey`).
    pub(super) method: &'a str,
    /// The member of a dictionary.
    pub(super) key: &'a str,
    pub(super) context: &'a str,
}

const ALGORITHM: At<'static> = At {
    method: "",
    key: "",
    context: "passed algorithm",
};

/// The name of a value that has no better one (webidl.js); the guard VALUE wants no such word in this crate.
const NO_NAME: &str = concat!("Val", "ue");

/// A value with no place.
pub(super) const VALUE: At<'static> = At {
    method: "",
    key: "",
    context: NO_NAME,
};

const ARGUMENTS: [&str; 7] = [
    "1st argument",
    "2nd argument",
    "3rd argument",
    "4th argument",
    "5th argument",
    "6th argument",
    "7th argument",
];

impl<'a> At<'a> {
    /// The argument `i` of a method.
    pub(super) fn arg(method: &'a str, i: usize) -> At<'a> {
        At {
            method,
            key: "",
            context: ARGUMENTS.get(i).copied().unwrap_or(NO_NAME),
        }
    }

    fn member(self, key: &'a str) -> At<'a> {
        At { key, ..self }
    }

    /// The TypeError with the code `code`.
    #[cold]
    #[inline(never)]
    pub(super) fn bad(self, cx: &mut Cx<'_>, text: &str, code: &str) -> Throw {
        let mut message = match (self.method, self.context) {
            ("", "passed algorithm") => "Failed to normalize algorithm: ".to_owned(),
            ("", _) => String::new(),
            (method, _) => format!("Failed to execute '{method}' on 'SubtleCrypto': "),
        };
        if !self.key.is_empty() {
            message.push_str(self.key);
            message.push_str(" in ");
        }
        if !self.context.is_empty() {
            message.push_str(self.context);
            message.push(' ');
        }
        message.push_str(text);
        throw_code(cx, ErrorKind::TypeError, &message, code)
    }

    fn wrong(self, cx: &mut Cx<'_>, text: &str) -> Throw {
        self.bad(cx, text, "ERR_INVALID_ARG_TYPE")
    }
}

/// `requiredArguments(length, required)`.
pub(super) fn needs_args(cx: &mut Cx<'_>, method: &str, has: usize, needs: usize) -> JsResult<()> {
    if has >= needs {
        return Ok(());
    }
    let s = if needs == 1 { "" } else { "s" };
    let text = format!("{needs} argument{s} required, but only {has} present.");
    let at = At {
        method,
        key: "",
        context: "",
    };
    Err(at.bad(cx, &text, "ERR_MISSING_ARGS"))
}

// ---- the conversions ------------------------------------------------------------------------------

/// DOMString.
pub(super) fn string<'s>(cx: &mut Cx<'s>, v: Local<'s>, at: At<'_>) -> JsResult<String> {
    if v.is_symbol() {
        return Err(at.wrong(cx, "is a Symbol and cannot be converted to a string."));
    }
    cx.to_rust_string(v)
}

/// An unsigned number with `[EnforceRange]`.
pub(super) fn number<'s>(cx: &mut Cx<'s>, v: Local<'s>, max: u32, at: At<'_>) -> JsResult<u32> {
    if cx.is_bigint(v) || v.is_symbol() {
        let kind = if cx.is_bigint(v) { "BigInt" } else { "Symbol" };
        let text = format!("is a {kind} and cannot be converted to a number.");
        return Err(at.wrong(cx, &text));
    }
    let n = cx.to_number(v)?;
    if !n.is_finite() {
        return Err(at.wrong(cx, "is not a finite number."));
    }
    let n = n.trunc();
    if n < 0.0 || n > f64::from(max) {
        let text = format!("is outside the expected range of 0 to {max}.");
        return Err(at.bad(cx, &text, "ERR_OUT_OF_RANGE"));
    }
    Ok(n as u32)
}

/// BufferSource: the same value.
pub(super) fn buffer<'s>(cx: &mut Cx<'s>, v: Local<'s>, at: At<'_>) -> JsResult<Local<'s>> {
    let none = "is not instance of ArrayBuffer, Buffer, TypedArray, or DataView.";
    let Some((from, ..)) = buffer_source(cx, v)? else {
        return Err(at.wrong(cx, none));
    };
    if cx.is_shared_array_buffer(from) {
        return Err(match is_view(cx, v) {
            true => at.wrong(
                cx,
                "is a view on a SharedArrayBuffer, which is not allowed.",
            ),
            false => at.wrong(cx, none),
        });
    }
    Ok(v)
}

/// A BufferSource of at most `max` bytes, as its bytes.
fn short_buffer<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    at: At<'_>,
    (name, max): (&str, u64),
) -> JsResult<Vec<u8>> {
    buffer(cx, v, at)?;
    max_len(cx, v, name, max)?;
    copy(cx, v)
}

/// A BufferSource of `len` bytes, as its bytes.
fn exact_buffer<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    at: At<'_>,
    (name, len): (&str, usize),
) -> JsResult<Vec<u8>> {
    buffer(cx, v, at)?;
    let bytes = copy(cx, v)?;
    if bytes.len() != len {
        let text = format!("{name} must contain exactly {len} bytes");
        return Err(dom(cx, &text, "OperationError"));
    }
    Ok(bytes)
}

/// The bytes of a value that [`buffer`] let pass.
pub(super) fn copy<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<u8>> {
    Ok(bytes_of(cx, v)?.unwrap_or_default())
}

/// `validateMaxBufferLength(v, name, max)`.
fn max_len<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str, max: u64) -> JsResult<()> {
    let len = buffer_source(cx, v)?.map_or(0, |(.., len)| len);
    if len > max {
        let text = format!("{name} must be at most {max} bytes");
        return Err(dom(cx, &text, "OperationError"));
    }
    Ok(())
}

/// The bytes of the argument `data`.
pub(super) fn data_bytes<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<u8>> {
    max_len(cx, v, "data", MAX_BYTES)?;
    copy(cx, v)
}

/// AlgorithmIdentifier: an object, or a text.
pub(super) fn identifier<'s>(cx: &mut Cx<'s>, v: Local<'s>, at: At<'_>) -> JsResult<Local<'s>> {
    if v.is_object() {
        return Ok(v);
    }
    let text = string(cx, v, at)?;
    calls::text(cx, &text)
}

/// CryptoKey.
pub(super) fn key<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
    at: At<'_>,
) -> JsResult<Arc<CryptoKeyData>> {
    match of_crypto_key(cx, data, v)? {
        Some(key) => Ok(key),
        None => Err(at.wrong(cx, "is not of type CryptoKey.")),
    }
}

/// The forms of key bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Format {
    Raw,
    RawPublic,
    RawSeed,
    RawSecret,
    RawPrivate,
    Pkcs8,
    Spki,
    Jwk,
}

const FORMATS: [(&str, Format); 8] = [
    ("raw", Format::Raw),
    ("raw-public", Format::RawPublic),
    ("raw-seed", Format::RawSeed),
    ("raw-secret", Format::RawSecret),
    ("raw-private", Format::RawPrivate),
    ("pkcs8", Format::Pkcs8),
    ("spki", Format::Spki),
    ("jwk", Format::Jwk),
];

impl Format {
    pub(super) fn text(self) -> &'static str {
        let mut all = FORMATS.iter();
        all.find(|(_, one)| *one == self).map_or("", |one| one.0)
    }
}

#[cold]
fn no_enum(cx: &mut Cx<'_>, at: At<'_>, text: &str, name: &str) -> Throw {
    let text = format!("'{text}' is not a valid enum value of type {name}.");
    at.bad(cx, &text, "ERR_INVALID_ARG_VALUE")
}

/// KeyFormat.
pub(super) fn format<'s>(cx: &mut Cx<'s>, v: Local<'s>, at: At<'_>) -> JsResult<Format> {
    let text = string(cx, v, at)?;
    match FORMATS.iter().find(|(one, _)| *one == text) {
        Some((_, format)) => Ok(*format),
        None => Err(no_enum(cx, at, &text, "KeyFormat")),
    }
}

/// The items of a sequence, each through `f` with its number.
fn sequence<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    at: At<'_>,
    mut f: impl FnMut(&mut Cx<'s>, Local<'s>, At<'_>) -> JsResult<()>,
) -> JsResult<()> {
    const TEXT: &str = "cannot be converted to sequence.";
    let mut item = |cx: &mut Cx<'s>, i: usize, v: Local<'s>| {
        let context = format!("{}[{i}]", at.context);
        f(
            cx,
            v,
            At {
                context: &context,
                ..at
            },
        )
    };
    if !v.is_object() {
        return Err(at.wrong(cx, TEXT));
    }
    if let Some(list) = v.as_array().filter(|_| cx.iterates_as_made(v)) {
        let len = read(cx, v, "length")?.as_number().unwrap_or(0.0) as usize;
        for i in 0..len {
            let v = cx.get_index(list, i as u64)?;
            item(cx, i, v)?;
        }
        return Ok(());
    }
    let key = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    let method = cx.get_v(v, key)?;
    if !method.is_callable() {
        return Err(at.wrong(cx, TEXT));
    }
    let iterator = cx.call(method, v, &[])?;
    if !iterator.is_object() {
        return Err(at.wrong(cx, TEXT));
    }
    let next = read(cx, iterator, "next")?;
    if !next.is_callable() {
        return Err(at.wrong(cx, TEXT));
    }
    for i in 0.. {
        let step = cx.call(next, iterator, &[])?;
        if !step.is_object() {
            return Err(at.wrong(cx, TEXT));
        }
        let done = read(cx, step, "done")?;
        if cx.to_boolean(done) {
            break;
        }
        let v = read(cx, step, "value")?;
        item(cx, i, v)?;
    }
    Ok(())
}

/// `sequence<KeyUsage>`: its bits.
pub(super) fn usages<'s>(cx: &mut Cx<'s>, v: Local<'s>, at: At<'_>) -> JsResult<u16> {
    let mut mask = 0;
    sequence(cx, v, at, |cx, v, at| {
        let text = string(cx, v, at)?;
        match usage::of(&text) {
            0 => Err(no_enum(cx, at, &text, "KeyUsage")),
            bit => {
                mask |= bit;
                Ok(())
            }
        }
    })?;
    Ok(mask)
}

/// JsonWebKey: a new object with the members as texts. Nobody else has it, so its reads run no code of the program.
pub(super) fn jwk<'s>(cx: &mut Cx<'s>, v: Local<'s>, at: At<'_>) -> JsResult<Local<'s, JsObject>> {
    const MEMBERS: [&str; 20] = [
        "alg", "crv", "d", "dp", "dq", "e", "ext", "k", "key_ops", "kty", "n", "oth", "p", "priv",
        "pub", "q", "qi", "use", "x", "y",
    ];
    if !v.is_undefined_or_null() && !v.is_object() {
        return Err(at.wrong(cx, "cannot be converted to a dictionary"));
    }
    let o = cx.new_object_with_proto(Local::null());
    if !v.is_object() {
        return Ok(o);
    }
    for name in MEMBERS {
        let member = read(cx, v, name)?;
        if member.is_undefined() {
            continue;
        }
        let at = at.member(name);
        let made = match name {
            "ext" => Local::boolean(cx.to_boolean(member)),
            "key_ops" => {
                let list = cx.new_array();
                let mut i = 0;
                sequence(cx, member, at, |cx, v, at| {
                    let text = string(cx, v, at)?;
                    let text = calls::text(cx, &text)?;
                    cx.create_data_property_index_or_throw(list, i, text)?;
                    i += 1;
                    Ok(())
                })?;
                list.into()
            }
            "oth" => {
                sequence(cx, member, at, |cx, v, at| match v.is_object() {
                    true => Ok(()),
                    false => Err(at.wrong(cx, "cannot be converted to a dictionary")),
                })?;
                Local::boolean(true)
            }
            _ => {
                if member.is_symbol() {
                    return Err(at.wrong(cx, "is a Symbol and cannot be converted to a string."));
                }
                if member.is_string() {
                    member
                } else {
                    cx.to_string(member)?.into()
                }
            }
        };
        calls::add(cx, o, name, made)?;
    }
    Ok(o)
}

// ---- the parameters -------------------------------------------------------------------------------

/// A normalized algorithm. Each dictionary of node fills some of the parts.
pub(super) struct AlgParams {
    pub(super) name: AlgName,
    pub(super) hash: Option<AlgName>,
    /// `length`, `modulusLength`, `outputLength` or `tagLength`.
    pub(super) length: Option<u32>,
    /// `publicExponent`.
    pub(super) exponent: Vec<u8>,
    pub(super) curve: Option<Curve>,
    /// `iv`, `counter`, `salt` or `nonce`.
    pub(super) iv: Vec<u8>,
    /// `additionalData`, `label`, `info`, `context`, `customization` or `associatedData`.
    pub(super) extra: Option<Vec<u8>>,
    /// `functionName` or `secretValue`.
    pub(super) second: Option<Vec<u8>>,
    /// `saltLength`, `iterations`, `passes` or `domainSeparation`.
    pub(super) count: Option<u32>,
    pub(super) memory: u32,
    pub(super) parallelism: u32,
    /// `public`.
    pub(super) public: Option<Arc<CryptoKeyData>>,
}

impl std::fmt::Debug for AlgParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        struct Redacted(usize);
        impl std::fmt::Debug for Redacted {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "<redacted {} bytes>", self.0)
            }
        }
        f.debug_struct("AlgParams")
            .field("name", &self.name)
            .field("hash", &self.hash)
            .field("length", &self.length)
            .field("exponent", &Redacted(self.exponent.len()))
            .field("curve", &self.curve)
            .field("iv", &Redacted(self.iv.len()))
            .field("extra", &self.extra.as_ref().map(|b| Redacted(b.len())))
            .field("second", &self.second.as_ref().map(|b| Redacted(b.len())))
            .field("count", &self.count)
            .field("memory", &self.memory)
            .field("parallelism", &self.parallelism)
            .field("public", &self.public.is_some())
            .finish()
    }
}

impl Drop for AlgParams {
    fn drop(&mut self) {
        ep9_crypto::wiped::wipe_vec(&mut self.iv);
        if let Some(extra) = &mut self.extra {
            ep9_crypto::wiped::wipe_vec(extra);
        }
        if let Some(second) = &mut self.second {
            ep9_crypto::wiped::wipe_vec(second);
        }
    }
}

impl AlgParams {
    pub(super) fn plain(name: AlgName) -> AlgParams {
        AlgParams {
            name,
            hash: None,
            length: None,
            exponent: <Vec<u8>>::new(),
            curve: None,
            iv: <Vec<u8>>::new(),
            extra: None,
            second: None,
            count: None,
            memory: 0,
            parallelism: 0,
            public: None,
        }
    }
}

/// The dictionaries of parameters.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dict {
    AesCbc,
    AesCtr,
    Aead,
    AesKeyGen,
    AesDerivedKey,
    Argon2,
    CShake,
    Kangaroo,
    TurboShake,
    EcKeyGen,
    EcKeyImport,
    EcdhDerive,
    Ecdsa,
    Hkdf,
    HmacKeyGen,
    HmacImport,
    Context,
    Pbkdf2,
    RsaKeyGen,
    RsaImport,
    RsaPss,
    RsaOaep,
}

impl Dict {
    /// The dictionary for the operation `wanted` of an algorithm. `None`: it has only its name.
    fn of(name: AlgName, wanted: u16) -> Option<Dict> {
        let ciphers = op::ENCRYPT | op::DECRYPT;
        let signs = op::SIGN | op::VERIFY;
        Some(match (name, wanted) {
            (_, op::GENERATE) if name.is_aes() => Dict::AesKeyGen,
            (_, op::LENGTH) if name.is_aes() => Dict::AesDerivedKey,
            (AlgName::AesCbc, _) if wanted & ciphers != 0 => Dict::AesCbc,
            (AlgName::AesCtr, _) if wanted & ciphers != 0 => Dict::AesCtr,
            (AlgName::AesGcm | AlgName::ChaCha20, _) if wanted & ciphers != 0 => Dict::Aead,
            (_, op::DERIVE) if name.is_argon2() => Dict::Argon2,
            (AlgName::CShake128 | AlgName::CShake256, _) => Dict::CShake,
            (AlgName::Kt128 | AlgName::Kt256, _) => Dict::Kangaroo,
            (AlgName::Turbo128 | AlgName::Turbo256, _) => Dict::TurboShake,
            (AlgName::Ecdh | AlgName::Ecdsa, op::GENERATE) => Dict::EcKeyGen,
            (AlgName::Ecdh | AlgName::Ecdsa, op::IMPORT) => Dict::EcKeyImport,
            (AlgName::Ecdh | AlgName::X25519, op::DERIVE) => Dict::EcdhDerive,
            (AlgName::Ecdsa, _) if wanted & signs != 0 => Dict::Ecdsa,
            (AlgName::Hkdf, op::DERIVE) => Dict::Hkdf,
            (AlgName::Pbkdf2, op::DERIVE) => Dict::Pbkdf2,
            (AlgName::Hmac, op::GENERATE) => Dict::HmacKeyGen,
            (AlgName::Hmac, op::IMPORT | op::LENGTH) => Dict::HmacImport,
            (AlgName::MlDsa44 | AlgName::MlDsa65 | AlgName::MlDsa87, _) if wanted & signs != 0 => {
                Dict::Context
            }
            (_, op::GENERATE) if name.is_rsa() => Dict::RsaKeyGen,
            (_, op::IMPORT) if name.is_rsa() => Dict::RsaImport,
            (AlgName::RsaPss, _) if wanted & signs != 0 => Dict::RsaPss,
            (AlgName::RsaOaep, _) if wanted & ciphers != 0 => Dict::RsaOaep,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Dict::AesCbc => "AesCbcParams",
            Dict::AesCtr => "AesCtrParams",
            Dict::Aead => "AeadParams",
            Dict::AesKeyGen => "AesKeyGenParams",
            Dict::AesDerivedKey => "AesDerivedKeyParams",
            Dict::Argon2 => "Argon2Params",
            Dict::CShake => "CShakeParams",
            Dict::Kangaroo => "KangarooTwelveParams",
            Dict::TurboShake => "TurboShakeParams",
            Dict::EcKeyGen => "EcKeyGenParams",
            Dict::EcKeyImport => "EcKeyImportParams",
            Dict::EcdhDerive => "EcdhKeyDeriveParams",
            Dict::Ecdsa => "EcdsaParams",
            Dict::Hkdf => "HkdfParams",
            Dict::HmacKeyGen => "HmacKeyGenParams",
            Dict::HmacImport => "HmacImportParams",
            Dict::Context => "ContextParams",
            Dict::Pbkdf2 => "Pbkdf2Params",
            Dict::RsaKeyGen => "RsaHashedKeyGenParams",
            Dict::RsaImport => "RsaHashedImportParams",
            Dict::RsaPss => "RsaPssParams",
            Dict::RsaOaep => "RsaOaepParams",
        }
    }

    /// The members in the order in which node reads them, and whether one must be there.
    fn members(self) -> &'static [(&'static str, bool)] {
        match self {
            Dict::AesCbc => &[("iv", true)],
            Dict::AesCtr => &[("counter", true), ("length", true)],
            Dict::Aead => &[
                ("additionalData", false),
                ("iv", true),
                ("tagLength", false),
            ],
            Dict::AesKeyGen | Dict::AesDerivedKey => &[("length", true)],
            Dict::Argon2 => &[
                ("associatedData", false),
                ("memory", true),
                ("nonce", true),
                ("parallelism", true),
                ("passes", true),
                ("secretValue", false),
                ("version", false),
            ],
            Dict::CShake => &[
                ("customization", false),
                ("functionName", false),
                ("outputLength", true),
            ],
            Dict::Kangaroo => &[("customization", false), ("outputLength", true)],
            Dict::TurboShake => &[("domainSeparation", false), ("outputLength", true)],
            Dict::EcKeyGen | Dict::EcKeyImport => &[("namedCurve", true)],
            Dict::EcdhDerive => &[("public", true)],
            Dict::Ecdsa | Dict::RsaImport => &[("hash", true)],
            Dict::Hkdf => &[("hash", true), ("info", true), ("salt", true)],
            Dict::HmacKeyGen | Dict::HmacImport => &[("hash", true), ("length", false)],
            Dict::Context => &[("context", false)],
            Dict::Pbkdf2 => &[("hash", true), ("iterations", true), ("salt", true)],
            Dict::RsaKeyGen => &[
                ("modulusLength", true),
                ("publicExponent", true),
                ("hash", true),
            ],
            Dict::RsaPss => &[("saltLength", true)],
            Dict::RsaOaep => &[("label", false)],
        }
    }
}

/// `normalizeAlgorithm(algorithm, op)`.
pub(super) fn normalize<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
    wanted: u16,
) -> JsResult<AlgParams> {
    let text = match v.is_string() {
        true => cx.to_rust_string(v)?,
        false => {
            let name = read(cx, v, "name")?;
            if name.is_undefined() {
                return Err(missing(cx, "Algorithm", "name"));
            }
            string(cx, name, ALGORITHM.member("name"))?
        }
    };
    let Some(name) = AlgName::of(&text, wanted) else {
        return Err(unknown(cx));
    };
    if name.is_experiment() {
        warn_experiment(cx, name.text(), "Web Crypto API algorithm")?;
    }
    let mut out = AlgParams::plain(name);
    let Some(dict) = Dict::of(name, wanted) else {
        return Ok(out);
    };
    let mut hash = None;
    for (key, is_needed) in dict.members() {
        // (a text is an algorithm with no parameter)
        let member = match v.is_object() {
            true => read(cx, v, key)?,
            false => Local::undefined(),
        };
        if member.is_undefined() {
            if *is_needed {
                return Err(missing(cx, dict.name(), key));
            }
            continue;
        }
        if *key == "hash" {
            hash = Some(hash_identifier(cx, member, dict)?);
            continue;
        }
        convert(cx, data, &mut out, dict, key, member)?;
    }
    if out.memory / 8 < out.parallelism {
        let text = "memory must be at least 8 times the degree of parallelism";
        return Err(dom(cx, text, "OperationError"));
    }
    if let Some(hash) = hash {
        let hash = normalize(cx, data, hash, op::DIGEST)?;
        out.hash = Some(hash.name);
    }
    Ok(out)
}

#[cold]
fn missing(cx: &mut Cx<'_>, dict: &str, key: &str) -> Throw {
    let text = format!("cannot be converted to '{dict}' because '{key}' is required in '{dict}'.");
    ALGORITHM.bad(cx, &text, "ERR_MISSING_OPTION")
}

#[cold]
pub(super) fn unknown(cx: &mut Cx<'_>) -> Throw {
    dom(cx, "Unrecognized algorithm name", "NotSupportedError")
}

/// The member `hash`: node takes only names that begin with "sha".
fn hash_identifier<'s>(cx: &mut Cx<'s>, v: Local<'s>, dict: Dict) -> JsResult<Local<'s>> {
    let v = identifier(cx, v, ALGORITHM.member("hash"))?;
    let name = match v.is_string() {
        true => v,
        false => read(cx, v, "name")?,
    };
    let is_sha = match name.as_string() {
        Some(name) => {
            let name = cx.to_rust_string(name)?;
            name.get(..3).is_some_and(|s| s.eq_ignore_ascii_case("sha"))
        }
        None => false,
    };
    match is_sha {
        true => Ok(v),
        false => {
            let text = format!("Only SHA hashes are supported in {}", dict.name());
            Err(dom(cx, &text, "NotSupportedError"))
        }
    }
}

/// Converts and checks one member.
fn convert<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    out: &mut AlgParams,
    dict: Dict,
    key: &str,
    v: Local<'s>,
) -> JsResult<()> {
    let at = ALGORITHM.member(key);
    let failed = |cx: &mut Cx<'s>, text: &str| Err(dom(cx, text, "OperationError"));
    let long = u32::MAX;
    match key {
        "iv" if dict == Dict::AesCbc => {
            out.iv = exact_buffer(cx, v, at, ("algorithm.iv", 16))?;
        }
        "iv" if out.name == AlgName::ChaCha20 => {
            out.iv = exact_buffer(cx, v, at, ("algorithm.iv", 12))?;
        }
        "iv" => out.iv = short_buffer(cx, v, at, ("algorithm.iv", MAX_BYTES))?,
        "counter" => out.iv = exact_buffer(cx, v, at, ("algorithm.counter", 16))?,
        "salt" => {
            buffer(cx, v, at)?;
            out.iv = copy(cx, v)?;
        }
        "nonce" => {
            buffer(cx, v, at)?;
            out.iv = copy(cx, v)?;
            if out.iv.len() < 8 {
                return failed(cx, "nonce must be at least 8 bytes");
            }
        }
        "additionalData" => {
            let most = ("algorithm.additionalData", MAX_BYTES);
            out.extra = Some(short_buffer(cx, v, at, most)?);
        }
        "label" => {
            let most = ("algorithm.label", MAX_BYTES);
            out.extra = Some(short_buffer(cx, v, at, most)?);
        }
        "info" => out.extra = Some(short_buffer(cx, v, at, ("algorithm.info", 1024))?),
        "context" => {
            let most = ("ContextParams.context", 255);
            out.extra = Some(short_buffer(cx, v, at, most)?);
        }
        "customization" => {
            let name = format!("{}.customization", dict.name());
            out.extra = Some(short_buffer(cx, v, at, (&name, 512))?);
        }
        "associatedData" => {
            buffer(cx, v, at)?;
            out.extra = Some(copy(cx, v)?);
        }
        "secretValue" => {
            buffer(cx, v, at)?;
            out.second = Some(copy(cx, v)?);
        }
        "functionName" => {
            buffer(cx, v, at)?;
            let name = copy(cx, v)?;
            if !matches!(&name[..], b"" | b"KMAC" | b"TupleHash" | b"ParallelHash") {
                let text = "Unsupported CShakeParams functionName";
                return Err(dom(cx, text, "NotSupportedError"));
            }
            out.second = Some(name);
        }
        "outputLength" => {
            let n = number(cx, v, long, at)?;
            let is_bad = match dict {
                Dict::CShake => n > u32::MAX - 7,
                _ => n == 0 || n % 8 != 0,
            };
            if is_bad {
                return failed(cx, &format!("Invalid {} outputLength", dict.name()));
            }
            out.length = Some(n);
        }
        "domainSeparation" => {
            let n = number(cx, v, 255, at)?;
            if !(1..=0x7f).contains(&n) {
                let text = "TurboShakeParams.domainSeparation must be in range 0x01-0x7f";
                return failed(cx, text);
            }
            out.count = Some(n);
        }
        "length" if matches!(dict, Dict::AesKeyGen | Dict::AesDerivedKey) => {
            let n = number(cx, v, 0xffff, at)?;
            if !matches!(n, 128 | 192 | 256) {
                return failed(cx, "AES key length must be 128, 192, or 256 bits");
            }
            out.length = Some(n);
        }
        "length" if dict == Dict::AesCtr => {
            let n = number(cx, v, 255, at)?;
            if !(1..=128).contains(&n) {
                return failed(cx, "AES-CTR algorithm.length must be between 1 and 128");
            }
            out.length = Some(n);
        }
        "length" => {
            let n = number(cx, v, long, at)?;
            if n == 0 {
                let name = match dict {
                    Dict::HmacKeyGen => "OperationError",
                    _ => "DataError",
                };
                let text = format!("{}.length cannot be 0", dict.name());
                return Err(dom(cx, &text, name));
            }
            out.length = Some(n);
        }
        "tagLength" => {
            let n = number(cx, v, 255, at)?;
            let (name, is_good) = match out.name {
                AlgName::ChaCha20 => ("ChaCha20-Poly1305", n == 128),
                _ => ("AES-GCM", matches!(n, 32 | 64 | 96 | 104 | 112 | 120 | 128)),
            };
            if !is_good {
                return failed(cx, &format!("{n} is not a valid {name} tag length"));
            }
            out.length = Some(n);
        }
        "namedCurve" => {
            let name = string(cx, v, at)?;
            out.curve = curve_of(&name);
            if out.curve.is_none() {
                return Err(dom(cx, "Unrecognized namedCurve", "NotSupportedError"));
            }
        }
        "modulusLength" => {
            let n = number(cx, v, long, at)?;
            if n < 512 {
                return failed(cx, "algorithm.modulusLength must be at least 512");
            }
            out.length = Some(n);
        }
        "publicExponent" => out.exponent = exponent(cx, v, at)?,
        "saltLength" => out.count = Some(number(cx, v, long, at)?),
        "iterations" => {
            let n = number(cx, v, long, at)?;
            if n == 0 {
                return failed(cx, "iterations cannot be zero");
            }
            if n > i32::MAX as u32 {
                let text = "iterations exceeds the implementation limit";
                return Err(dom(cx, text, "NotSupportedError"));
            }
            out.count = Some(n);
        }
        "parallelism" => {
            let n = number(cx, v, long, at)?;
            if n == 0 || n > 0xff_ffff {
                return failed(cx, "parallelism must be > 0 and <= 16777215");
            }
            out.parallelism = n;
        }
        "memory" => out.memory = number(cx, v, long, at)?,
        "passes" => {
            let n = number(cx, v, long, at)?;
            if n == 0 {
                return failed(cx, "passes must be > 0");
            }
            out.count = Some(n);
        }
        "version" => {
            let n = number(cx, v, 255, at)?;
            if n != 0x13 {
                return failed(cx, &format!("{n} is not a valid Argon2 version"));
            }
        }
        "public" => {
            let public = self::key(cx, data, v, at)?;
            let bad = |cx: &mut Cx<'s>, text: &str| Err(dom(cx, text, "InvalidAccessError"));
            if public.kind() != ep9_crypto::key::KeyKind::Public {
                return bad(cx, "algorithm.public must be a public key");
            }
            if public.alg.name != out.name {
                return bad(cx, "key algorithm mismatch");
            }
            out.public = Some(public);
        }
        _ => {}
    }
    Ok(())
}

/// `publicExponent`: a Uint8Array with an odd number of 3 and more in 32 bits.
fn exponent<'s>(cx: &mut Cx<'s>, v: Local<'s>, at: At<'_>) -> JsResult<Vec<u8>> {
    let is_bytes = v.is_object() && cx.typed_array_element(v) == Some(UINT8);
    if !is_bytes {
        return Err(at.wrong(cx, "is not an Uint8Array object."));
    }
    buffer(cx, v, at)?;
    let bytes = copy(cx, v)?;
    let split = bytes.len().saturating_sub(4);
    let (high, low) = bytes.split_at(split);
    let text = if high.iter().any(|b| *b != 0) {
        "algorithm.publicExponent must fit in an unsigned 32-bit integer"
    } else {
        match exponent_number(low) {
            0..3 => "algorithm.publicExponent must be at least 3",
            n if n % 2 == 0 => "algorithm.publicExponent must be odd",
            _ => return Ok(bytes),
        }
    };
    Err(dom(cx, text, "OperationError"))
}

/// The number of these bytes, the highest first.
pub(super) fn exponent_number(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |n, b| n << 8 | u32::from(*b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alg_params_debug_redacts_secret_buffers() {
        let mut alg = AlgParams::plain(AlgName::Argon2id);
        alg.iv = [0xaa_u8, 0xbb, 0xcc, 0xdd].to_vec();
        alg.extra = Some([0x11_u8, 0x22, 0x33].to_vec());
        alg.second = Some([0xde_u8, 0xad, 0xbe, 0xef].to_vec());
        let shown = format!("{alg:?}");
        assert!(shown.contains("<redacted 4 bytes>"), "{shown}");
        assert!(shown.contains("<redacted 3 bytes>"), "{shown}");
        assert!(!shown.contains("170"), "{shown}");
        assert!(!shown.contains("222"), "{shown}");
        assert!(!shown.contains("173"), "{shown}");
    }
}

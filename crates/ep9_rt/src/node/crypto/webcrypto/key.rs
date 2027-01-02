// Ported for ep9 from Node.js lib/internal/crypto/keys.js and src/crypto/crypto_keys.cc (v24.22.1).

//! The class `CryptoKey`.

use std::sync::Arc;

use ep9_crypto::key::{Curve, KeyData, KeyKind};
use ep9_crypto::wiped::Wiped;
use ep9_vm::{
    Args, Cx, HostKey, HostTable, IntrinsicId, JsObject, JsResult, Local, WellKnownSymbol,
};

use super::algs::{AlgName, usage};
use super::{FILE, illegal};
use crate::node::crypto::args::array_buffer;
use crate::node::crypto::calls;
use crate::node::crypto::data::Data;
use crate::node::crypto::native::{self, Class, Native};
use crate::node::crypto::x509::shown;
use crate::node::errors;
use crate::node::shared;

/// The algorithm of a key, as its property `algorithm` shows it.
#[derive(Clone, Debug)]
pub(super) struct KeyAlgorithm {
    pub(super) name: AlgName,
    /// `length` in bits, or `modulusLength`.
    pub(super) length: Option<u32>,
    pub(super) hash: Option<AlgName>,
    /// `publicExponent` of an RSA key.
    pub(super) exponent: Vec<u8>,
    pub(super) curve: Option<Curve>,
}

impl KeyAlgorithm {
    pub(super) fn plain(name: AlgName) -> KeyAlgorithm {
        KeyAlgorithm {
            name,
            length: None,
            hash: None,
            exponent: <Vec<u8>>::new(),
            curve: None,
        }
    }
}

/// What a CryptoKey is. A clone in another thread has the same.
pub(crate) struct CryptoKeyData {
    pub(in crate::node::crypto) key: Arc<KeyData>,
    /// The key of the group of a hybrid, and the seed of a private one.
    pub(in crate::node::crypto) second: Option<Arc<KeyData>>,
    pub(super) seed: Option<Wiped>,
    pub(super) alg: KeyAlgorithm,
    pub(super) usages: u16,
    pub(in crate::node::crypto) is_extractable: bool,
}

impl std::fmt::Debug for CryptoKeyData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CryptoKeyData({:?})", self.alg)
    }
}

impl CryptoKeyData {
    pub(super) fn new(
        key: Arc<KeyData>,
        alg: KeyAlgorithm,
        usages: u16,
        is_extractable: bool,
    ) -> CryptoKeyData {
        CryptoKeyData {
            key,
            second: None,
            seed: None,
            alg,
            usages,
            is_extractable,
        }
    }

    pub(super) fn kind(&self) -> KeyKind {
        self.key.kind()
    }

    pub(super) fn can(&self, usage: &str) -> bool {
        self.usages & usage::of(usage) != 0
    }

    /// `isDeepStrictEqual` of node.
    pub(in crate::node) fn equals(&self, other: &CryptoKeyData) -> bool {
        let alg = |key: &CryptoKeyData| {
            let alg = &key.alg;
            let curve = alg.curve.map(Curve::name);
            (alg.name, alg.length, alg.hash, alg.exponent.clone(), curve)
        };
        let second = match (&self.second, &other.second) {
            (Some(a), Some(b)) => a.equals(b),
            (None, None) => true,
            _ => false,
        };
        self.is_extractable == other.is_extractable
            && self.usages == other.usages
            && alg(self) == alg(other)
            && self.key.equals(&other.key)
            && second
    }
}

/// The CryptoKey of this key.
pub(crate) fn crypto_key<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    key: Arc<CryptoKeyData>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let native = Some(Native::CryptoKey(key));
    let o = Class::CryptoKey.object(cx, data, none, native, &[none, none])?;
    Ok(o.into())
}

/// What a CryptoKey is; `None` for another value.
pub(in crate::node) fn of_crypto_key<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
) -> JsResult<Option<Arc<CryptoKeyData>>> {
    let Some(id) = native::id_of(cx, data, v)? else {
        return Ok(None);
    };
    Ok(match shared(cx)?.crypto.live.borrow_mut().get(id) {
        Some(Native::CryptoKey(key)) => Some(Arc::clone(key)),
        _ => None,
    })
}

pub(in crate::node::crypto) fn crypto_key_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("CryptoKey", 0, illegal);
    t.method(HostKey::For("nodejs.util.inspect.custom"), 2, inspect);
    for name in ["type", "extractable", "algorithm", "usages"] {
        t.getter(name, get).enumerable();
    }
    t.text(WellKnownSymbol::TO_STRING_TAG, "CryptoKey");
}

fn this_key<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(Data<'s>, Arc<CryptoKeyData>)> {
    let data = Data::of(cx, args)?;
    match of_crypto_key(cx, data, this)? {
        Some(key) => Ok((data, key)),
        None => Err(errors::invalid_this(cx, "CryptoKey")),
    }
}

/// The value of a property. `algorithm` and `usages` are objects that the key keeps.
fn value<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    key: &CryptoKeyData,
    name: &str,
) -> JsResult<Local<'s>> {
    match name {
        "type" => calls::text(cx, key.kind().name()),
        "extractable" => Ok(Local::boolean(key.is_extractable)),
        "algorithm" => {
            let made = native::first(cx, data, this)?;
            if !made.is_undefined() {
                return Ok(made);
            }
            let made = algorithm(cx, &key.alg)?;
            native::set_first(cx, data, this, made.into())?;
            Ok(made.into())
        }
        _ => {
            let made = native::second(cx, data, this)?;
            if !made.is_undefined() {
                return Ok(made);
            }
            let made = usages(cx, key)?;
            native::set_second(cx, data, this, made)?;
            Ok(made)
        }
    }
}

/// A new Array of the usages.
pub(super) fn usages<'s>(cx: &mut Cx<'s>, key: &CryptoKeyData) -> JsResult<Local<'s>> {
    Ok(calls::texts(cx, &mut usage::names(key.usages))?.into())
}

fn algorithm<'s>(cx: &mut Cx<'s>, alg: &KeyAlgorithm) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    let name = calls::text(cx, alg.name.text())?;
    calls::add(cx, o, "name", name)?;
    if let Some(length) = alg.length {
        let name = match alg.name.is_rsa() {
            true => "modulusLength",
            false => "length",
        };
        calls::add(cx, o, name, Local::number(f64::from(length)))?;
    }
    if alg.name.is_rsa() {
        let bytes = array_buffer(cx, &alg.exponent)?;
        let class = cx.intrinsic(IntrinsicId::Uint8Array);
        let bytes = calls::construct(cx, class.into(), &[bytes])?;
        calls::add(cx, o, "publicExponent", bytes)?;
    }
    if let Some(curve) = alg.curve {
        let curve = calls::text(cx, curve.jwk_name().unwrap_or_default())?;
        calls::add(cx, o, "namedCurve", curve)?;
    }
    if let Some(hash) = alg.hash {
        let inner = cx.new_object();
        let hash = calls::text(cx, hash.text())?;
        calls::add(cx, inner, "name", hash)?;
        calls::add(cx, o, "hash", inner.into())?;
    }
    Ok(o)
}

fn get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = calls::own_name(cx, &args)?;
    let name = name.strip_prefix("get ").unwrap_or(&name).to_owned();
    let (data, key) = this_key(cx, this, &args)?;
    value(cx, data, this, &key, &name)
}

fn inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if args.get(0).as_number().is_some_and(|depth| depth < 0.0) {
        return Ok(this);
    }
    let (data, key) = this_key(cx, this, &args)?;
    let o = cx.new_object();
    for name in ["type", "extractable", "algorithm", "usages"] {
        // (not the objects that a program may have changed)
        let v = match name {
            "algorithm" => algorithm(cx, &key.alg)?.into(),
            "usages" => usages(cx, &key)?,
            _ => value(cx, data, this, &key, name)?,
        };
        calls::add(cx, o, name, v)?;
    }
    shown(cx, &args, "CryptoKey", o)
}

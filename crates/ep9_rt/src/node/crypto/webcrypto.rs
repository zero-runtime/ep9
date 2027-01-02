// Ported for ep9 from Node.js lib/internal/crypto/{webcrypto,keys}.js (v24.22.1).

//! The object `crypto` (`crypto.webcrypto` and the global), `crypto.subtle`, and `CryptoKey`.
//!
//! ```text
//!  subtle.f(..)  ─► idl.rs      the arguments, the algorithm with its parameters
//!                ─► work.rs     on a thread, or here if it is short; `jobs.rs`
//!                ─► a promise: the value, a CryptoKey (import.rs), or a DOMException
//! ```
//!
//! | File | Contents |
//! |---|---|
//! | `webcrypto/algs.rs` | the algorithms, their operations and the names in JWKs; the usages |
//! | `webcrypto/idl.rs` | the conversions of Web IDL, `normalizeAlgorithm` |
//! | `webcrypto/key.rs` | the class `CryptoKey` |
//! | `webcrypto/import.rs` | `importKey`, `exportKey` and their forms |
//! | `webcrypto/work.rs`, `webcrypto/hybrid.rs` | what the functions compute |

mod algs;
mod hybrid;
mod idl;
mod import;
mod key;
mod work;

use std::sync::Arc;

use ep9_crypto::key::{Curve, KeyData, KeyKind};
use ep9_crypto::wiped::Wiped;
use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsArray, JsResult, Local, WellKnownSymbol};

use self::algs::{AlgName, op};
use self::idl::{AlgParams, At, Format, VALUE};
use self::import::{Exported, FAILED, KeySource, bits_to_bytes};
use super::args::{Fail, array_buffer, dom, dom_value, warn_experiment};
use super::calls;
use super::checks::old_kind;
use super::data::Data;
use super::jobs::{self, Cost, JobEnd, JobValue, item};
use super::lists::numbers;
use super::native::Class;
use super::{Item, random_values};
use crate::node::errors::{self, Code};

pub(super) use self::key::crypto_key_class;
pub(in crate::node) use self::key::of_crypto_key;
pub(crate) use self::key::{CryptoKeyData, crypto_key};

const FILE: &str = "node:internal/crypto/webcrypto";

/// The functions of `SubtleCrypto` with their `length`.
const SUBTLE: &str = "encrypt=3 decrypt=3 sign=3 verify=4 digest=2 generateKey=3 deriveKey=5 deriveBits=2 \
     importKey=5 exportKey=2 wrapKey=4 unwrapKey=7 getPublicKey=2 encapsulateBits=2 encapsulateKey=5 \
     decapsulateBits=3 decapsulateKey=6";

fn subtle_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("SubtleCrypto", 0, illegal);
    t.text(WellKnownSymbol::TO_STRING_TAG, "SubtleCrypto");
    for (name, length) in numbers(SUBTLE) {
        t.method(name, length as u32, method)
            .enumerable()
            .constructs();
    }
    t.on_class();
    t.method("supports", 2, supports).enumerable();
}

fn crypto_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("Crypto", 0, illegal);
    t.getter("subtle", subtle).enumerable();
    t.text(WellKnownSymbol::TO_STRING_TAG, "Crypto");
    t.method("getRandomValues", 1, get_random_values)
        .enumerable()
        .constructs();
    t.method("randomUUID", 0, random_uuid)
        .enumerable()
        .constructs();
}

/// The object `Item::Crypto` or `Item::Subtle`, made at its first use.
pub(super) fn object<'s>(cx: &mut Cx<'s>, data: Data<'s>, which: Item) -> JsResult<Local<'s>> {
    let made = data.item(cx, which);
    if !made.is_undefined() {
        return Ok(made);
    }
    for (which, class, table) in [
        (
            Item::Subtle,
            Item::SubtleClass,
            subtle_class as fn(&mut HostTable),
        ),
        (Item::Crypto, Item::CryptoClass, crypto_class),
    ] {
        let made = cx.new_host_class(table, data.value(), None)?;
        let proto = calls::read(cx, made.into(), "prototype")?;
        let o = cx.new_object_with_proto(proto);
        data.put(cx, class, made)?;
        data.put(cx, which, o)?;
    }
    Ok(data.item(cx, which))
}

/// The global class with the name `name`: `Crypto`, `CryptoKey`, `SubtleCrypto`.
pub(super) fn global_class<'s>(cx: &mut Cx<'s>, data: Data<'s>, name: &str) -> JsResult<Local<'s>> {
    if name == "CryptoKey" {
        return Ok(Class::CryptoKey.ctor(cx, data)?.into());
    }
    object(cx, data, Item::Crypto)?;
    Ok(data.item(
        cx,
        match name {
            "Crypto" => Item::CryptoClass,
            _ => Item::SubtleClass,
        },
    ))
}

/// The constructor of the classes.
fn illegal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(no_call(cx, &args));
    }
    Err(errors::throw_with(cx, Code::IllegalConstructor, &[]))
}

/// The error of a call of a class with no `new`.
pub(in crate::node) fn no_call<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> ep9_vm::Throw {
    let name = match calls::own_name(cx, args) {
        Ok(name) => name,
        Err(t) => return t,
    };
    let text = format!("Class constructor {name} cannot be invoked without 'new'");
    calls::type_error(cx, &text)
}

// ---- crypto ---------------------------------------------------------------------------------------

/// The record, if `this` is the object `crypto`.
fn branded<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>) -> JsResult<Data<'s>> {
    let data = Data::of(cx, args)?;
    if data.item(cx, Item::Crypto).is_same_bits(&this) {
        return Ok(data);
    }
    Err(errors::invalid_this(cx, "Crypto"))
}

fn subtle<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = branded(cx, this, &args)?;
    Ok(data.item(cx, Item::Subtle))
}

fn get_random_values<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = branded(cx, this, &args)?;
    if args.is_empty() {
        let text = "Failed to execute 'getRandomValues' on 'Crypto': 1 argument required, but only 0 present.";
        let kind = ep9_vm::ErrorKind::TypeError;
        return Err(crate::node::throw_code(cx, kind, text, "ERR_MISSING_ARGS"));
    }
    let k = data.object(cx, Item::Keep)?;
    random_values::random_values(cx, k, args.get(0))
}

fn random_uuid<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    branded(cx, this, &args)?;
    random_values::uuid(cx, None, false)
}

/// `crypto.getRandomValues` of node:crypto: it calls the function that the object `crypto` has now.
pub(super) fn exported_random_values<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let crypto = object(cx, data, Item::Crypto)?;
    let f = calls::read(cx, crypto, "getRandomValues")?;
    let name = "lazyWebCrypto(...).crypto.getRandomValues";
    let v = calls::call_as(cx, f, crypto, name, &[args.get(0)])?;
    old_kind(cx, nt, v)
}

// ---- promises -------------------------------------------------------------------------------------

/// What a function of `subtle` gives.
enum SubtleAnswer<'s> {
    /// The value is there.
    Now(Local<'s>),
    /// The promise of a job.
    Promise(Local<'s>),
}

/// A job whose value is `after(result)`. `name`: the type of node's resource.
fn job<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    name: &str,
    cost: Cost,
    work: impl FnOnce() -> JobEnd + Send + 'static,
    after: impl for<'t> FnOnce(&mut Cx<'t>, Data<'t>, JobValue) -> JsResult<Local<'t>> + 'static,
) -> JsResult<SubtleAnswer<'s>> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    jobs::begin(
        cx,
        data,
        name,
        cost,
        Box::new(work),
        move |cx, data, kept, done| settle(cx, data, kept, done, after),
        &[promise.into()],
    )?;
    Ok(SubtleAnswer::Promise(promise.into()))
}

/// The end of a [`job`]: its promise is the item 0 of `kept`.
fn settle<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    kept: Local<'s, JsArray>,
    done: JobEnd,
    after: impl FnOnce(&mut Cx<'s>, Data<'s>, JobValue) -> JsResult<Local<'s>>,
) -> JsResult<()> {
    let Some(promise) = item(cx, kept, 0).as_object() else {
        return Ok(());
    };
    let value = match done {
        Ok(out) => after(cx, data, out),
        Err(Fail::Dom(text, name)) => Err(dom(cx, text, name)),
        Err(fail) => {
            let cause = fail.value(cx)?;
            let e = dom_value(cx, FAILED, "OperationError", Some(cause))?;
            Err(cx.throw(e))
        }
    };
    match value {
        // (no look at `then`: node hides the one of a changed prototype)
        Ok(v) => cx.fulfill_promise(promise, v),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            cx.reject_promise(promise, e);
        }
    }
    Ok(())
}

/// The value of a result.
fn give<'s>(cx: &mut Cx<'s>, data: Data<'s>, out: JobValue) -> JsResult<Local<'s>> {
    Ok(match out {
        JobValue::Bytes(bytes) => array_buffer(cx, &bytes)?,
        JobValue::Hidden(bytes) => array_buffer(cx, &bytes)?,
        JobValue::Flag(is_good) => Local::boolean(is_good),
        JobValue::CryptoKey(key) => crypto_key(cx, data, key)?,
        JobValue::Two(secret, text) => {
            let secret = array_buffer(cx, &secret)?;
            let text = array_buffer(cx, &text)?;
            pair(cx, [("sharedKey", secret), ("ciphertext", text)])?
        }
        JobValue::CryptoKeys([public, private]) => {
            let public = crypto_key(cx, data, public)?;
            let private = crypto_key(cx, data, private)?;
            pair(cx, [("publicKey", public), ("privateKey", private)])?
        }
        _ => Local::undefined(),
    })
}

fn pair<'s>(cx: &mut Cx<'s>, items: [(&str, Local<'s>); 2]) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    for (name, v) in items {
        calls::add(cx, o, name, v)?;
    }
    Ok(o.into())
}

/// The functions of `SubtleCrypto`: each error comes in a promise.
fn method<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    match run(cx, this, &args) {
        Ok(SubtleAnswer::Promise(promise)) => Ok(promise),
        Ok(SubtleAnswer::Now(v)) => {
            let promise = cx.new_promise(proto);
            cx.fulfill_promise(promise, v);
            Ok(promise.into())
        }
        Err(t) => {
            let e = cx.catch_exception(t)?;
            let promise = cx.intrinsic(IntrinsicId::Promise);
            cx.promise_reject(promise, e)
        }
    }
}

fn run<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>) -> JsResult<SubtleAnswer<'s>> {
    let data = Data::of(cx, args)?;
    let name = calls::own_name(cx, args)?;
    let is_new = matches!(
        &*name,
        "getPublicKey"
            | "encapsulateBits"
            | "encapsulateKey"
            | "decapsulateBits"
            | "decapsulateKey"
    );
    let line = numbers(SUBTLE).find(|(one, _)| *one == &*name);
    let Some((name, needs)) = line else {
        return Ok(SubtleAnswer::Now(Local::undefined()));
    };
    if is_new {
        warn_experiment(cx, name, "Web Crypto API method")?;
    }
    if !data.item(cx, Item::Subtle).is_same_bits(&this) {
        return Err(errors::invalid_this(cx, "SubtleCrypto"));
    }
    idl::needs_args(cx, name, args.len(), needs as usize)?;
    let call = SubtleCall { data, name, args };
    match name {
        "digest" => call.digest(cx),
        "encrypt" => call.cipher(cx, true),
        "decrypt" => call.cipher(cx, false),
        "sign" => call.sign(cx, false),
        "verify" => call.sign(cx, true),
        "generateKey" => call.generate(cx),
        "deriveBits" => call.derive_bits(cx),
        "deriveKey" => call.derive_key(cx),
        "importKey" => call.import(cx),
        "exportKey" => call.export(cx),
        "wrapKey" => call.wrap(cx),
        "unwrapKey" => call.unwrap(cx),
        "getPublicKey" => call.public(cx),
        "encapsulateBits" | "encapsulateKey" => call.encapsulate(cx),
        _ => call.decapsulate(cx),
    }
}

// ---- the functions --------------------------------------------------------------------------------

/// How a secret that a job gives becomes a key.
struct NewKey {
    alg: AlgParams,
    usages: u16,
    is_extractable: bool,
}

impl NewKey {
    fn import<'s>(
        &self,
        cx: &mut Cx<'s>,
        data: Data<'s>,
        format: Format,
        source: KeySource<'s>,
    ) -> JsResult<Local<'s>> {
        let key = import::import(
            cx,
            format,
            source,
            &self.alg,
            self.usages,
            self.is_extractable,
        )?;
        crypto_key(cx, data, key)
    }
}

const NO_MATCH: &str = "Key algorithm mismatch";

fn no_access(cx: &mut Cx<'_>, text: &str) -> ep9_vm::Throw {
    dom(cx, text, "InvalidAccessError")
}

/// The result of [`derived_length`] is `None` for a function that takes a secret of any length.
fn derived_length(cx: &mut Cx<'_>, alg: &AlgParams) -> JsResult<Option<u32>> {
    match alg.name {
        _ if alg.name.is_aes() => Ok(alg.length),
        AlgName::Hmac => match alg.length.or_else(|| alg.hash?.block_bits()) {
            Some(bits) => Ok(Some(bits)),
            None => {
                let text = "Explicit algorithm length member is required";
                Err(dom(cx, text, "NotSupportedError"))
            }
        },
        AlgName::ChaCha20 => Ok(Some(256)),
        _ => Ok(None),
    }
}

/// One call of a function with its arguments.
#[derive(Clone, Copy)]
struct SubtleCall<'a, 's> {
    data: Data<'s>,
    name: &'static str,
    args: &'a Args<'s>,
}

impl<'s> SubtleCall<'_, 's> {
    fn at(&self, i: usize) -> At<'static> {
        At::arg(self.name, i)
    }

    fn algorithm(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<Local<'s>> {
        idl::identifier(cx, self.args.get(i), self.at(i))
    }

    fn key(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<Arc<CryptoKeyData>> {
        idl::key(cx, self.data, self.args.get(i), self.at(i))
    }

    fn buffer(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<Local<'s>> {
        idl::buffer(cx, self.args.get(i), self.at(i))
    }

    fn format(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<Format> {
        idl::format(cx, self.args.get(i), self.at(i))
    }

    /// The arguments `extractable` and `keyUsages` from `i` on.
    fn wants(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<(bool, u16)> {
        let is_extractable = cx.to_boolean(self.args.get(i));
        let usages = idl::usages(cx, self.args.get(i + 1), self.at(i + 1))?;
        Ok((is_extractable, usages))
    }

    fn digest(self, cx: &mut Cx<'s>) -> JsResult<SubtleAnswer<'s>> {
        let alg = self.algorithm(cx, 0)?;
        let v = self.buffer(cx, 1)?;
        let alg = idl::normalize(cx, self.data, alg, op::DIGEST)?;
        let bytes = idl::data_bytes(cx, v)?;
        let len = bytes.len() + bits_to_bytes(alg.length.unwrap_or(0));
        let work = move || work::digest(&alg, &bytes);
        job(
            cx,
            self.data,
            "HASHREQUEST",
            Cost::of_bytes(len),
            work,
            give,
        )
    }

    /// Runs the cipher of `alg` over `bytes` on behalf of `encrypt`, `wrapKey` and the other two.
    fn through(
        self,
        cx: &mut Cx<'s>,
        (alg, key): (AlgParams, Arc<CryptoKeyData>),
        encrypts: bool,
        bytes: Wiped,
        after: impl for<'t> FnOnce(&mut Cx<'t>, Data<'t>, JobValue) -> JsResult<Local<'t>> + 'static,
    ) -> JsResult<SubtleAnswer<'s>> {
        let is_rsa = alg.name == AlgName::RsaOaep;
        if is_rsa && (key.kind() == KeyKind::Public) != encrypts {
            let text = "The requested operation is not valid for the provided key";
            return Err(no_access(cx, text));
        }
        // (the private operation of RSA takes half a millisecond and more)
        let cost = match is_rsa {
            true => Cost::short_if(encrypts),
            false => Cost::of_bytes(bytes.len()),
        };
        let work = move || work::cipher(&alg, &key, encrypts, &bytes);
        job(cx, self.data, "CIPHERREQUEST", cost, work, after)
    }

    fn cipher(self, cx: &mut Cx<'s>, encrypts: bool) -> JsResult<SubtleAnswer<'s>> {
        let alg = self.algorithm(cx, 0)?;
        let key = self.key(cx, 1)?;
        let v = self.buffer(cx, 2)?;
        let wanted = if encrypts { op::ENCRYPT } else { op::DECRYPT };
        let alg = idl::normalize(cx, self.data, alg, wanted)?;
        self.check_key(cx, &alg, &key)?;
        let bytes = Wiped::from(idl::data_bytes(cx, v)?);
        self.through(cx, (alg, key), encrypts, bytes, give)
    }

    /// The key must be one for this algorithm and for this function.
    fn check_key(&self, cx: &mut Cx<'s>, alg: &AlgParams, key: &CryptoKeyData) -> JsResult<()> {
        if alg.name != key.alg.name {
            return Err(no_access(cx, NO_MATCH));
        }
        if !key.can(self.name) {
            let text = format!("Unable to use this key to {}", self.name);
            return Err(no_access(cx, &text));
        }
        Ok(())
    }

    fn sign(self, cx: &mut Cx<'s>, verifies: bool) -> JsResult<SubtleAnswer<'s>> {
        let alg = self.algorithm(cx, 0)?;
        let key = self.key(cx, 1)?;
        let signature = match verifies {
            true => Some(self.buffer(cx, 2)?),
            false => None,
        };
        let v = self.buffer(cx, if verifies { 3 } else { 2 })?;
        let wanted = if verifies { op::VERIFY } else { op::SIGN };
        let alg = idl::normalize(cx, self.data, alg, wanted)?;
        self.check_key(cx, &alg, &key)?;
        let want = if verifies {
            KeyKind::Public
        } else {
            KeyKind::Private
        };
        if alg.name != AlgName::Hmac && key.kind() != want {
            let text = format!("Key must be a {} key", want.name());
            return Err(no_access(cx, &text));
        }
        if alg.count.is_some_and(|salt| salt > i32::MAX as u32) {
            return match verifies {
                true => Ok(SubtleAnswer::Now(Local::boolean(false))),
                false => Err(dom(cx, FAILED, "OperationError")),
            };
        }
        let bytes = idl::copy(cx, v)?;
        let signature = match signature {
            Some(v) => Some(idl::copy(cx, v)?),
            None => None,
        };
        let cost = work::cost_of_sign(&key, !verifies, bytes.len());
        let name = match alg.name {
            AlgName::Hmac => "HMACREQUEST",
            _ => "SIGNREQUEST",
        };
        let work = move || work::signs(&alg, &key, bytes, signature);
        job(cx, self.data, name, cost, work, give)
    }

    fn generate(self, cx: &mut Cx<'s>) -> JsResult<SubtleAnswer<'s>> {
        let alg = self.algorithm(cx, 0)?;
        let (is_extractable, usages) = self.wants(cx, 1)?;
        let alg = idl::normalize(cx, self.data, alg, op::GENERATE)?;
        let [public, private] = alg.name.usages();
        if usages & !(public | private) != 0 {
            let text = format!("Unsupported key usage for {} key", alg.name.text());
            return Err(dom(cx, &text, "SyntaxError"));
        }
        let mut alg = alg;
        if alg.name == AlgName::Hmac {
            alg.length = derived_length(cx, &alg)?;
        }
        if usages & private == 0 {
            let text = "Usages cannot be empty when creating a key.";
            return Err(dom(cx, text, "SyntaxError"));
        }
        let (name, cost) = match public {
            0 => ("KEYGENREQUEST", Cost::Tiny),
            _ => (
                "KEYPAIRGENREQUEST",
                Cost::short_if(work::generates_fast(&alg)),
            ),
        };
        let work = move || work::generate(&alg, usages, is_extractable);
        job(cx, self.data, name, cost, work, give)
    }

    /// The bits that `deriveBits` and `deriveKey` give.
    fn derive(
        self,
        cx: &mut Cx<'s>,
        (alg, key): (AlgParams, Arc<CryptoKeyData>),
        length: Option<u32>,
        after: impl for<'t> FnOnce(&mut Cx<'t>, Data<'t>, JobValue) -> JsResult<Local<'t>> + 'static,
    ) -> JsResult<SubtleAnswer<'s>> {
        if !key.can(self.name) {
            let text = format!("baseKey does not have {} usage", self.name);
            return Err(no_access(cx, &text));
        }
        if key.alg.name != alg.name {
            return Err(no_access(cx, NO_MATCH));
        }
        work::check_derive(&alg, &key, length).map_err(|fail| fail.throw(cx))?;
        let cost = work::cost_of_derive(&alg, length);
        let work = move || work::derive(&alg, &key, length);
        job(cx, self.data, "DERIVEBITSREQUEST", cost, work, after)
    }

    fn derive_bits(self, cx: &mut Cx<'s>) -> JsResult<SubtleAnswer<'s>> {
        let alg = self.algorithm(cx, 0)?;
        let key = self.key(cx, 1)?;
        let v = self.args.get(2);
        let length = match v.is_undefined_or_null() {
            true => None,
            false => Some(idl::number(cx, v, u32::MAX, self.at(2))?),
        };
        let alg = idl::normalize(cx, self.data, alg, op::DERIVE)?;
        self.derive(cx, (alg, key), length, give)
    }

    fn derive_key(self, cx: &mut Cx<'s>) -> JsResult<SubtleAnswer<'s>> {
        let alg = self.algorithm(cx, 0)?;
        let key = self.key(cx, 1)?;
        let other = self.algorithm(cx, 2)?;
        let (is_extractable, usages) = self.wants(cx, 3)?;
        let alg = idl::normalize(cx, self.data, alg, op::DERIVE)?;
        let new = NewKey {
            alg: idl::normalize(cx, self.data, other, op::IMPORT)?,
            usages,
            is_extractable,
        };
        let for_length = idl::normalize(cx, self.data, other, op::LENGTH)?;
        if !key.can(self.name) {
            return Err(no_access(cx, "baseKey does not have deriveKey usage"));
        }
        if key.alg.name != alg.name {
            return Err(no_access(cx, NO_MATCH));
        }
        let length = derived_length(cx, &for_length)?;
        self.derive(cx, (alg, key), length, move |cx, data, out| {
            let source = KeySource::Bytes(bytes_of_out(out));
            new.import(cx, data, Format::RawSecret, source)
        })
    }

    fn import(self, cx: &mut Cx<'s>) -> JsResult<SubtleAnswer<'s>> {
        let format = self.format(cx, 0)?;
        let v = self.args.get(1);
        let jwk = match format {
            Format::Jwk => Some(idl::jwk(cx, v, self.at(1))?),
            _ => {
                self.buffer(cx, 1)?;
                None
            }
        };
        let alg = self.algorithm(cx, 2)?;
        let (is_extractable, usages) = self.wants(cx, 3)?;
        let new = NewKey {
            alg: idl::normalize(cx, self.data, alg, op::IMPORT)?,
            usages,
            is_extractable,
        };
        let source = match jwk {
            Some(jwk) => KeySource::Jwk(jwk),
            None => KeySource::Bytes(idl::copy(cx, v)?.into()),
        };
        Ok(SubtleAnswer::Now(
            new.import(cx, self.data, format, source)?,
        ))
    }

    fn export(self, cx: &mut Cx<'s>) -> JsResult<SubtleAnswer<'s>> {
        let format = self.format(cx, 0)?;
        let key = self.key(cx, 1)?;
        let v = match import::export(cx, format, &key)? {
            Exported::Bytes(bytes) => array_buffer(cx, &bytes)?,
            Exported::Jwk(members) => import::jwk_object(cx, &key, &members)?,
        };
        Ok(SubtleAnswer::Now(v))
    }

    /// The algorithm of `wrapKey` or `unwrapKey`: one of its own, or the one of the cipher.
    fn wrap_algorithm(
        &self,
        cx: &mut Cx<'s>,
        alg: Local<'s>,
        [own, cipher]: [u16; 2],
    ) -> JsResult<AlgParams> {
        match idl::normalize(cx, self.data, alg, own) {
            Ok(alg) => Ok(alg),
            Err(t) => {
                cx.catch_exception(t)?;
                idl::normalize(cx, self.data, alg, cipher)
            }
        }
    }

    fn wrap(self, cx: &mut Cx<'s>) -> JsResult<SubtleAnswer<'s>> {
        let format = self.format(cx, 0)?;
        let key = self.key(cx, 1)?;
        let wrapping = self.key(cx, 2)?;
        let alg = self.algorithm(cx, 3)?;
        let alg = self.wrap_algorithm(cx, alg, [op::WRAP, op::ENCRYPT])?;
        self.check_key(cx, &alg, &wrapping)?;
        let bytes = match import::export(cx, format, &key)? {
            Exported::Bytes(bytes) => bytes,
            Exported::Jwk(members) => import::jwk_json(&key, &members, alg.name == AlgName::AesKw),
        };
        self.through(cx, (alg, wrapping), true, bytes, give)
    }

    fn unwrap(self, cx: &mut Cx<'s>) -> JsResult<SubtleAnswer<'s>> {
        let format = self.format(cx, 0)?;
        let v = self.buffer(cx, 1)?;
        let key = self.key(cx, 2)?;
        let alg = self.algorithm(cx, 3)?;
        let other = self.algorithm(cx, 4)?;
        let (is_extractable, usages) = self.wants(cx, 5)?;
        let alg = self.wrap_algorithm(cx, alg, [op::UNWRAP, op::DECRYPT])?;
        let new = NewKey {
            alg: idl::normalize(cx, self.data, other, op::IMPORT)?,
            usages,
            is_extractable,
        };
        self.check_key(cx, &alg, &key)?;
        let bytes = Wiped::from(idl::data_bytes(cx, v)?);
        self.through(cx, (alg, key), false, bytes, move |cx, data, out| {
            let bytes = bytes_of_out(out);
            let source = match format {
                Format::Jwk => KeySource::Jwk(parse_jwk(cx, &bytes)?),
                _ => KeySource::Bytes(bytes),
            };
            new.import(cx, data, format, source)
        })
    }

    fn public(self, cx: &mut Cx<'s>) -> JsResult<SubtleAnswer<'s>> {
        let key = self.key(cx, 0)?;
        let usages = idl::usages(cx, self.args.get(1), self.at(1))?;
        let text = "key must be a private key";
        match key.kind() {
            KeyKind::Private => {}
            KeyKind::Secret => return Err(dom(cx, text, "NotSupportedError")),
            KeyKind::Public => return Err(no_access(cx, text)),
        }
        let mut alg = AlgParams::plain(key.alg.name);
        alg.hash = key.alg.hash;
        alg.curve = key.alg.curve;
        let (format, source) = match hybrid::raw_public(&key) {
            Some(bytes) => (Format::RawPublic, KeySource::Bytes(bytes.into())),
            None => match key.key.public() {
                Some(public) => (Format::Raw, KeySource::Key(public)),
                None => return Err(dom(cx, FAILED, "OperationError")),
            },
        };
        let public = import::import(cx, format, source, &alg, usages, true)?;
        Ok(SubtleAnswer::Now(crypto_key(cx, self.data, public)?))
    }

    /// The key of `encapsulate..` and `decapsulate..`, which must be of the kind `want`.
    fn kem_key(
        &self,
        cx: &mut Cx<'s>,
        alg: &AlgParams,
        key: &CryptoKeyData,
        want: KeyKind,
    ) -> JsResult<()> {
        if alg.name != key.alg.name {
            return Err(no_access(cx, "key algorithm mismatch"));
        }
        if !key.can(self.name) {
            let side = match want {
                KeyKind::Public => "encapsulationKey",
                _ => "decapsulationKey",
            };
            let text = format!("{side} does not have {} usage", self.name);
            return Err(no_access(cx, &text));
        }
        if key.kind() != want {
            let text = format!("Key must be a {} key", want.name());
            return Err(no_access(cx, &text));
        }
        Ok(())
    }

    /// The new key of `encapsulateKey` and `decapsulateKey`, whose algorithm is the argument `i`.
    fn shared_key(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<(Local<'s>, bool, u16)> {
        let other = self.algorithm(cx, i)?;
        let (is_extractable, usages) = self.wants(cx, i + 1)?;
        Ok((other, is_extractable, usages))
    }

    fn new_key(
        &self,
        cx: &mut Cx<'s>,
        (alg, is_extractable, usages): (Local<'s>, bool, u16),
    ) -> JsResult<NewKey> {
        Ok(NewKey {
            alg: idl::normalize(cx, self.data, alg, op::IMPORT)?,
            usages,
            is_extractable,
        })
    }

    fn encapsulate(self, cx: &mut Cx<'s>) -> JsResult<SubtleAnswer<'s>> {
        let alg = self.algorithm(cx, 0)?;
        let key = self.key(cx, 1)?;
        let other = match self.name {
            "encapsulateKey" => Some(self.shared_key(cx, 2)?),
            _ => None,
        };
        let alg = idl::normalize(cx, self.data, alg, op::ENCAPSULATE)?;
        let new = match other {
            Some(other) => Some(self.new_key(cx, other)?),
            None => None,
        };
        self.kem_key(cx, &alg, &key, KeyKind::Public)?;
        let work = move || work::encapsulate(&key);
        job(
            cx,
            self.data,
            "ENCAPSULATEREQUEST",
            Cost::Short,
            work,
            |cx, data, out| {
                let Some(new) = new else {
                    return give(cx, data, out);
                };
                let JobValue::Two(secret, text) = out else {
                    return Ok(Local::undefined());
                };
                let source = KeySource::Bytes(secret);
                let shared = new.import(cx, data, Format::RawSecret, source)?;
                let text = array_buffer(cx, &text)?;
                pair(cx, [("ciphertext", text), ("sharedKey", shared)])
            },
        )
    }

    fn decapsulate(self, cx: &mut Cx<'s>) -> JsResult<SubtleAnswer<'s>> {
        let alg = self.algorithm(cx, 0)?;
        let key = self.key(cx, 1)?;
        let v = self.buffer(cx, 2)?;
        let other = match self.name {
            "decapsulateKey" => Some(self.shared_key(cx, 3)?),
            _ => None,
        };
        let alg = idl::normalize(cx, self.data, alg, op::DECAPSULATE)?;
        let new = match other {
            Some(other) => Some(self.new_key(cx, other)?),
            None => None,
        };
        self.kem_key(cx, &alg, &key, KeyKind::Private)?;
        let sealed = idl::copy(cx, v)?;
        let work = move || work::decapsulate(&key, &sealed);
        job(
            cx,
            self.data,
            "DECAPSULATEREQUEST",
            Cost::Short,
            work,
            |cx, data, out| match new {
                Some(new) => {
                    let source = KeySource::Bytes(bytes_of_out(out));
                    new.import(cx, data, Format::RawSecret, source)
                }
                None => give(cx, data, out),
            },
        )
    }
}

fn bytes_of_out(out: JobValue) -> Wiped {
    match out {
        JobValue::Hidden(bytes) => bytes,
        JobValue::Bytes(bytes) => bytes.into(),
        _ => Wiped::default(),
    }
}

/// `parseJwk(bytes)`.
fn parse_jwk<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> JsResult<Local<'s, ep9_vm::JsObject>> {
    const TEXT: &str = "Invalid wrapped JWK key";
    let bad = |cx: &mut Cx<'s>, t| super::args::dom_of(cx, TEXT, "DataError", t);
    let bytes = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(bytes);
    let Ok(text) = std::str::from_utf8(bytes) else {
        let t = calls::type_error(cx, "The encoded data was not valid for encoding utf-8");
        return Err(bad(cx, t));
    };
    let parsed = calls::text(cx, text).and_then(|text| {
        let k = crate::keep::of_global(cx)?;
        let parse = crate::keep::json_parse(cx, k)?;
        let v = calls::call(cx, parse, Local::undefined(), &[text])?;
        idl::jwk(cx, v, VALUE)
    });
    let jwk = parsed.map_err(|t| bad(cx, t))?;
    match calls::read(cx, jwk.into(), "kty")?.is_undefined() {
        true => Err(dom(cx, TEXT, "DataError")),
        false => Ok(jwk),
    }
}

/// `keyObject.toCryptoKey(algorithm, extractable, usages)`. `key`: reads the key of `this`, after the arguments.
pub(super) fn of_key_object<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    [alg, is_extractable, usages]: [Local<'s>; 3],
    key: impl FnOnce(&mut Cx<'s>) -> JsResult<Arc<KeyData>>,
) -> JsResult<Local<'s>> {
    let alg = idl::identifier(cx, alg, VALUE)?;
    let alg = idl::normalize(cx, data, alg, op::IMPORT)?;
    let is_extractable = cx.to_boolean(is_extractable);
    let usages = idl::usages(cx, usages, VALUE)?;
    let key = key(cx)?;
    let is_secret = key.kind() == KeyKind::Secret;
    let [public, _] = alg.name.usages();
    let takes_secret = public == 0 && alg.curve.is_none() && alg.name.key_type().is_none();
    if is_secret != takes_secret || hybrid::is_hybrid(alg.name) {
        return Err(idl::unknown(cx));
    }
    let source = KeySource::Key(key);
    let key = import::import(cx, Format::Raw, source, &alg, usages, is_extractable)?;
    crypto_key(cx, data, key)
}

// ---- SubtleCrypto.supports ------------------------------------------------------------------------

/// `SubtleCrypto.supports(operation, algorithm, lengthOrAdditionalAlgorithm)`.
fn supports<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    const NAME: &str = "supports";
    let data = Data::of(cx, &args)?;
    warn_experiment(cx, NAME, "Web Crypto API method")?;
    if !data.item(cx, Item::SubtleClass).is_same_bits(&this) {
        return Err(errors::invalid_this(cx, "SubtleCrypto constructor"));
    }
    idl::needs_args(cx, NAME, args.len(), 2)?;
    let operation = idl::string(cx, args.get(0), At::arg(NAME, 0))?;
    let alg = idl::identifier(cx, args.get(1), At::arg(NAME, 1))?;
    if !numbers(SUBTLE).any(|(one, _)| one == operation) {
        return Ok(Local::boolean(false));
    }
    let v = match args.get(2).is_undefined() {
        true => Local::null(),
        false => args.get(2),
    };
    let at = At::arg(NAME, 2);
    let mut length = None;
    let mut wanted = operation.as_str();
    let other = match wanted {
        "deriveKey" | "wrapKey" | "unwrapKey" | "encapsulateKey" | "decapsulateKey" => {
            idl::identifier(cx, v, at)?
        }
        _ => Local::undefined(),
    };
    let is_good = match wanted {
        "deriveKey" => {
            wanted = "deriveBits";
            can(cx, data, other, "importKey", None)?
                && match caught(cx, |cx| {
                    let alg = idl::normalize(cx, data, other, op::LENGTH)?;
                    derived_length(cx, &alg)
                })? {
                    Some(bits) => {
                        length = bits;
                        true
                    }
                    None => false,
                }
        }
        "wrapKey" => can(cx, data, other, "exportKey", None)?,
        "unwrapKey" => can(cx, data, other, "importKey", None)?,
        "deriveBits" => {
            if !v.is_null() {
                length = Some(idl::number(cx, v, u32::MAX, at)?);
            }
            true
        }
        "getPublicKey" => {
            let alg = caught(cx, |cx| idl::normalize(cx, data, alg, op::EXPORT))?;
            let has_public = alg.is_some_and(|alg| {
                matches!(alg.name, AlgName::Ecdh | AlgName::X25519) || alg.name.usages()[0] != 0
            });
            return Ok(Local::boolean(has_public));
        }
        "encapsulateKey" | "decapsulateKey" => {
            let made = caught(cx, |cx| {
                idl::normalize(cx, data, alg, op::SHARED)?;
                idl::normalize(cx, data, other, op::IMPORT)
            })?;
            // (each shared key has 256 bits)
            made.is_some_and(|alg| match alg.name {
                AlgName::Hmac => alg.length.is_none_or(|bits| bits_to_bytes(bits) == 32),
                name => name.usages()[0] == 0 && name.key_type().is_none() && name != AlgName::Ecdh,
            })
        }
        _ => true,
    };
    let is_good = is_good && can(cx, data, alg, wanted, length)?;
    Ok(Local::boolean(is_good))
}

/// The value of `f`, or `None` for an error.
fn caught<'s, R>(
    cx: &mut Cx<'s>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<R>,
) -> JsResult<Option<R>> {
    match f(cx) {
        Ok(v) => Ok(Some(v)),
        Err(t) => {
            cx.catch_exception(t)?;
            Ok(None)
        }
    }
}

/// `check(op, alg, length)`.
fn can<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    alg: Local<'s>,
    operation: &str,
    length: Option<u32>,
) -> JsResult<bool> {
    let (wanted, other) = match operation {
        "digest" => (op::DIGEST, 0),
        "encrypt" => (op::ENCRYPT, 0),
        "decrypt" => (op::DECRYPT, 0),
        "wrapKey" => (op::WRAP, op::ENCRYPT),
        "unwrapKey" => (op::UNWRAP, op::DECRYPT),
        "sign" => (op::SIGN, 0),
        "verify" => (op::VERIFY, 0),
        "generateKey" => (op::GENERATE, 0),
        "importKey" => (op::IMPORT, 0),
        "exportKey" => (op::EXPORT, 0),
        "deriveBits" => (op::DERIVE, 0),
        "encapsulateBits" | "encapsulateKey" => (op::ENCAPSULATE, 0),
        _ => (op::DECAPSULATE, 0),
    };
    let mut made = caught(cx, |cx| idl::normalize(cx, data, alg, wanted))?;
    if made.is_none() && other != 0 {
        made = caught(cx, |cx| idl::normalize(cx, data, alg, other))?;
    }
    let Some(alg) = made else {
        return Ok(false);
    };
    Ok(match wanted {
        op::DERIVE => match &alg.public {
            Some(public) => {
                let most = match public.alg.curve {
                    Some(Curve::P384) => 384,
                    Some(Curve::P521) => 528,
                    _ => 256,
                };
                length.unwrap_or(0) <= most
            }
            None => work::check_length(&alg, length).is_ok(),
        },
        op::GENERATE if alg.name == AlgName::Hmac && alg.length.is_none() => {
            alg.hash.is_some_and(|hash| hash.block_bits().is_some())
        }
        _ => true,
    })
}

//! The object `crypto` (`crypto.webcrypto` and the global): the classes `Crypto` and `SubtleCrypto` of
//! `lib/internal/crypto/webcrypto.js` of node v24.22.1 (MIT). Of `SubtleCrypto` only the names are here:
//! each function gives a rejected promise. The global classes `Crypto`, `CryptoKey` and `SubtleCrypto` of
//! node are not there: each lazy global costs each start of a program.

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsObject, JsResult, Local, WellKnownSymbol};

use super::calls;
use super::checks::{self, old_kind};
use super::data::Data;
use super::lists::numbers;
use super::random_values;
use crate::keep;
use crate::node::errors::{self, Code};

const FILE: &str = "node:internal/crypto/webcrypto";

/// The `K.mods` key of the record of the 2 objects. Not a module id.
const RECORD: &str = "ep9:webcrypto";

/// The items of the record.
#[derive(Clone, Copy)]
pub(super) enum Which {
    Keep,
    Crypto,
    Subtle,
}

const ITEMS: usize = Which::Subtle as usize + 1;

impl From<Which> for u64 {
    fn from(which: Which) -> u64 {
        which as u64
    }
}

/// The functions of `SubtleCrypto` with their `length`.
const SUBTLE: &str = "encrypt=3 decrypt=3 sign=3 verify=4 digest=2 generateKey=3 deriveKey=5 deriveBits=2 \
     importKey=5 exportKey=2 wrapKey=4 unwrapKey=7 getPublicKey=2 encapsulateBits=2 encapsulateKey=5 \
     decapsulateBits=3 decapsulateKey=6";

fn subtle_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("SubtleCrypto", 0, illegal);
    t.text(WellKnownSymbol::TO_STRING_TAG, "SubtleCrypto");
    for (name, length) in numbers(SUBTLE) {
        t.method(name, length as u32, no_subtle)
            .enumerable()
            .constructs();
    }
}

fn crypto_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("Crypto", 0, illegal);
    t.getter("subtle", subtle).enumerable();
    t.text(WellKnownSymbol::TO_STRING_TAG, "Crypto");
    t.method("getRandomValues", 1, get_random_values)
        .enumerable()
        .constructs();
    t.method("randomUUID", 0, random_uuid).enumerable();
}

/// The object `which`, made at its first use.
pub(super) fn object<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    which: Which,
) -> JsResult<Local<'s>> {
    if let Some(data) = keep::mods_get(cx, k, RECORD)?.and_then(Data::from) {
        return Ok(data.item(cx, which));
    }
    let data = Data::new::<ITEMS>(cx);
    data.put(cx, Which::Keep, k)?;
    for (which, table) in [
        (Which::Subtle, subtle_class as fn(&mut HostTable)),
        (Which::Crypto, crypto_class),
    ] {
        let class = cx.new_host_class(table, data.value(), None)?;
        let proto = calls::read(cx, class.into(), "prototype")?;
        let o = cx.new_object_with_proto(proto);
        data.put(cx, which, o)?;
    }
    keep::mods_set(cx, k, RECORD, data.value())?;
    Ok(data.item(cx, which))
}

/// The constructor of both classes.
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

/// The record, if `this` is the object `crypto`.
fn branded<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>) -> JsResult<Data<'s>> {
    let data = Data::of(cx, args)?;
    if data.item(cx, Which::Crypto).is_same_bits(&this) {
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
    Ok(data.item(cx, Which::Subtle))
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
    let k = data.object(cx, Which::Keep)?;
    random_values::random_values(cx, k, args.get(0))
}

fn random_uuid<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    branded(cx, this, &args)?;
    random_values::uuid(cx, None)
}

/// The functions of `SubtleCrypto`: each error comes in a promise.
fn no_subtle<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let t = if data.item(cx, Which::Subtle).is_same_bits(&this) {
        let name = calls::own_name(cx, &args)?;
        checks::not_built(cx, &format!("crypto.subtle.{name}()"))
    } else {
        errors::invalid_this(cx, "SubtleCrypto")
    };
    let e = cx.catch_exception(t)?;
    let promise = cx.intrinsic(IntrinsicId::Promise);
    cx.promise_reject(promise, e)
}

/// `crypto.getRandomValues` of node:crypto: it calls the function that the object `crypto` has now.
pub(super) fn exported_random_values<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let k = data.object(cx, super::Item::Keep)?;
    let crypto = object(cx, k, Which::Crypto)?;
    let f = calls::read(cx, crypto, "getRandomValues")?;
    let name = "lazyWebCrypto(...).crypto.getRandomValues";
    let v = calls::call_as(cx, f, crypto, name, &[args.get(0)])?;
    old_kind(cx, nt, v)
}

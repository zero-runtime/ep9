// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/crypto.js (v24.22.1).

//! `node:crypto`, the part with hash functions and random values, and the global `crypto`: what
//! bundlers and their plugins call. A port of parts of node's files (v24.22.1, MIT). Each other function of
//! node's module is there and throws an error with its name. No JS file runs.
//!
//! | File | What |
//! |---|---|
//! | `hash.rs` | `createHash`, `hash`, `getHashes`, the class `Hash` |
//! | `stream.rs` | a `Hash` as a stream: node:stream is loaded at the first use as one |
//! | `digest.rs` | the hash functions themselves, plain Rust |
//! | `random_values.rs`, `random.rs` | the random functions; the store of random bytes |
//! | `webcrypto.rs` | the object `crypto` with the classes `Crypto` and `SubtleCrypto` |
//! | `constants.rs` | `crypto.constants` |
//! | `checks.rs`, `data.rs` | the errors and checks of node; the record of the functions |
//! | `calls.rs`, `lists.rs` | one copy of the calls into the engine that are made at many places; the lists of names |
//!
//! Each function is a host function of a table (`ep9_vm::HostTable`), whose closure data is one record
//! ([`Item`]).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

pub(super) mod calls;
pub(super) mod checks;
mod constants;
pub(super) mod data;
mod digest;
mod hash;
pub(super) mod lists;
mod random;
mod random_values;
mod stream;
pub(super) mod webcrypto;

use ep9_vm::{
    Args, Cx, ErrorKind, HostTable, IntrinsicId, JsObject, JsResult, Local, PropAttrs,
    PropertyDescriptor,
};

use self::checks::old_kind;
use self::data::Data;
use self::lists::words;
use self::webcrypto::Which;
use super::{k_of, throw_code};
use crate::web::buffer_source;

/// The items of the record.
#[derive(Clone, Copy)]
enum Item {
    /// `K`, the table of the runtime (keep.rs).
    Keep,
    /// The class `Hash`, its first `prototype`, and the prototype of the handles.
    Hash,
    HashProto,
    HandleProto,
    /// The names `update` and `digest`, and the functions that the class of the handles has there at first.
    KeyUpdate,
    KeyDigest,
    FirstUpdate,
    FirstDigest,
    /// node's symbols `kHandle`, `kState` and `kFinalized`, and the key `_options`.
    KeyHandle,
    KeyState,
    KeyFinalized,
    KeyOptions,
    /// The model objects of a Hash, its state and its handle.
    LikeHash,
    LikeState,
    LikeHandle,
    /// `LazyTransform` and its prototype, and the object behind it until node:stream is loaded.
    Lazy,
    LazyProto,
    Closed,
    /// The class `Transform` and its prototype, from then on.
    Transform,
    TransformProto,
    /// The count of numbers that node's store of `randomInt` has now.
    StoreLeft,
    Constants,
    /// The function `getRandomValues` of the module, made at its first read.
    RandomValues,
    /// The private names of the fields of a handle (the last ones here).
    Fields,
}

const ITEMS: usize = Item::Fields as usize + hash::FIELDS.len();

impl From<Item> for u64 {
    fn from(item: Item) -> u64 {
        item as u64
    }
}

// ---- the module -----------------------------------------------------------------------------------

/// The names of node's module, in its order: those before the random functions, those after them up to
/// `hash`, and the rest.
const FIRST: &str = "argon2 argon2Sync checkPrime checkPrimeSync createCipheriv createDecipheriv \
     createDiffieHellman createDiffieHellmanGroup createECDH createHash createHmac createMac \
     createPrivateKey createPublicKey createSecretKey createSign createVerify diffieHellman generatePrime \
     generatePrimeSync getCiphers getCipherInfo getCurves getDiffieHellman getHashes getMacs hkdf hkdfSync \
     parsePKCS12 pbkdf2 pbkdf2Sync generateKeyPair generateKeyPairSync generateKey generateKeySync \
     privateDecrypt privateEncrypt publicDecrypt publicEncrypt";
const SECOND: &str = "scrypt scryptSync sign setEngine timingSafeEqual getFips setFips verify";
const LAST: &str = "encapsulate decapsulate Certificate Cipheriv Decipheriv DiffieHellman \
     DiffieHellmanGroup ECDH Hash Hmac KeyObject Sign Verify X509Certificate secureHeapUsed";

fn list(t: &mut HostTable, names: &'static str) {
    t.file("node:crypto");
    for name in words(names) {
        match name {
            "createHash" => t.method(name, 2, hash::create_hash),
            "getHashes" => t.method(name, 0, hash::get_hashes),
            "timingSafeEqual" => t.method(name, 0, timing_safe_equal),
            "getFips" => t.method(name, 0, get_fips),
            "Hash" => t.item(name, Item::Hash as u32),
            _ => t.method(name, 0, absent),
        }
        .enumerable()
        .constructs();
    }
}

fn first(t: &mut HostTable) {
    list(t, FIRST);
}

fn second(t: &mut HostTable) {
    list(t, SECOND);
}

fn one_shot(t: &mut HostTable) {
    t.file(hash::FILE);
    t.method("hash", 3, hash::one_shot)
        .enumerable()
        .constructs();
}

fn last(t: &mut HostTable) {
    list(t, LAST);
}

/// The names that node adds with `Object.defineProperties`.
fn defined(t: &mut HostTable) {
    const SHOWN: PropAttrs = PropAttrs {
        writable: false,
        enumerable: true,
        configurable: false,
    };
    t.file("node:crypto");
    t.item("constants", Item::Constants as u32).attrs(SHOWN);
    t.getter("webcrypto", get_webcrypto)
        .named("get")
        .attrs(SHOWN);
    t.getter("subtle", get_subtle).named("get").attrs(SHOWN);
    t.getter("getRandomValues", get_random_values)
        .named("get")
        .attrs(SHOWN);
}

/// Makes `node:crypto`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let data = record(cx, k)?;
    let exports = cx.new_object();
    for table in [
        first as fn(&mut HostTable),
        random_values::members,
        second,
        one_shot,
        last,
    ] {
        cx.define_host_members(exports, table, data.value())?;
    }
    // crypto.fips is deprecated. DEP0093. Use crypto.getFips()/crypto.setFips()
    let fips = PropertyDescriptor {
        get: Some(calls::read(cx, exports.into(), "getFips")?),
        set: Some(calls::read(cx, exports.into(), "setFips")?),
        ..PropertyDescriptor::default()
    };
    calls::define(cx, exports, "fips", fips)?;
    cx.define_host_members(exports, defined, data.value())?;
    // Aliases for randomBytes are deprecated.
    // The ecosystem needs those to exist for backwards compatibility.
    let random_bytes = calls::read(cx, exports.into(), "randomBytes")?;
    for name in ["prng", "pseudoRandomBytes", "rng"] {
        alias(cx, exports, name, random_bytes, false)?;
    }
    Ok(exports.into())
}

/// The record, with the class `Hash`.
fn record<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Data<'s>> {
    let data = Data::new::<ITEMS>(cx);
    data.put(cx, Item::Keep, k)?;
    for (item, text) in [
        (Item::KeyHandle, "kHandle"),
        (Item::KeyState, "kState"),
        (Item::KeyFinalized, "kFinalized"),
    ] {
        let text = calls::text(cx, text)?;
        let symbol = cx.new_symbol(text)?;
        data.put(cx, item, symbol)?;
    }
    let options = cx.key("_options");
    data.put(cx, Item::KeyOptions, options.value())?;
    let constants = constants::object(cx)?;
    data.put(cx, Item::Constants, constants)?;

    let lazy = cx.new_host_class(stream::lazy_transform, data.value(), None)?;
    let lazy_proto = calls::read(cx, lazy.into(), "prototype")?;
    let closed = cx.new_object();
    cx.define_host_members(closed, stream::closed, data.value())?;
    if let Some(proto) = lazy_proto.as_object() {
        cx.set_prototype_of(proto, closed)?;
    }
    let class = cx.new_host_class(hash::hash_class, data.value(), Some(lazy))?;
    let class_proto = calls::read(cx, class.into(), "prototype")?;
    let handle = cx.new_host_class(hash::handle_class, data.value(), None)?;
    let handle_proto = calls::read(cx, handle.into(), "prototype")?;
    for (item, v) in [
        (Item::Lazy, lazy.into()),
        (Item::LazyProto, lazy_proto),
        (Item::Closed, closed.into()),
        (Item::Hash, class.into()),
        (Item::HashProto, class_proto),
        (Item::HandleProto, handle_proto),
    ] {
        data.put(cx, item, v)?;
    }
    for (name, key, first) in [
        ("update", Item::KeyUpdate, Item::FirstUpdate),
        ("digest", Item::KeyDigest, Item::FirstDigest),
    ] {
        let name = cx.key(name);
        data.put(cx, key, name.value())?;
        let f = calls::read_key(cx, handle_proto, name)?;
        data.put(cx, first, f)?;
    }

    let none = Local::undefined();
    let mut fields = [(options, none); hash::FIELDS.len()];
    for (i, ((slot, name), v)) in (0..).zip(
        fields
            .iter_mut()
            .zip(hash::FIELDS)
            .zip(hash::model_values()),
    ) {
        let name = cx.new_private_name(name);
        data.put(cx, Item::Fields as u64 + i, name.value())?;
        *slot = (name, v);
    }
    let proto = data.object(cx, Item::HandleProto)?;
    let like = cx.new_template(proto, &fields);
    data.put(cx, Item::LikeHandle, like)?;
    let key = data.key(cx, Item::KeyFinalized)?;
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let like = cx.new_template(proto, &[(key, Local::boolean(false))]);
    data.put(cx, Item::LikeState, like)?;
    // (in the order of node's writes; a program sees the string key first)
    let fields = [
        (data.key(cx, Item::KeyHandle)?, none),
        (data.key(cx, Item::KeyState)?, none),
        (options, none),
    ];
    let proto = data.object(cx, Item::HashProto)?;
    let like = cx.new_template(proto, &fields);
    data.put(cx, Item::LikeHash, like)?;
    Ok(data)
}

/// A function or a class of node that is not here.
fn absent<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = calls::own_name(cx, &args)?;
    Err(checks::not_built(cx, &format!("crypto.{name}()")))
}

fn get_fips<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    old_kind(cx, nt, Local::int32(0))
}

fn get_webcrypto<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = Data::of(cx, &args)?.object(cx, Item::Keep)?;
    webcrypto::object(cx, k, Which::Crypto)
}

fn get_subtle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = Data::of(cx, &args)?.object(cx, Item::Keep)?;
    webcrypto::object(cx, k, Which::Subtle)
}

/// The function `getRandomValues` of the module, on an object of its own.
fn random_values_member(t: &mut HostTable) {
    t.file("node:crypto");
    t.method("getRandomValues", 1, webcrypto::exported_random_values)
        .constructs();
}

fn get_random_values<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let f = data.item(cx, Item::RandomValues);
    if !f.is_undefined() {
        return Ok(f);
    }
    let holder = cx.new_object();
    cx.define_host_members(holder, random_values_member, data.value())?;
    let f = calls::read(cx, holder.into(), "getRandomValues")?;
    data.put(cx, Item::RandomValues, f)?;
    Ok(f)
}

/// Defines `o[name]` as an accessor that a read or a write changes into a property of `this`: with the value
/// `v`, or with the value written. `is_shown`: the accessor and the property of a read are enumerable.
fn alias<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    name: &str,
    v: Local<'s>,
    is_shown: bool,
) -> JsResult<()> {
    let key = cx.key(name);
    let data = cx.new_record(&[key.value(), v, Local::boolean(is_shown)]);
    let own = PropertyDescriptor {
        get: Some(calls::closure(cx, get_alias, "get", 0, data.into())),
        set: Some(calls::closure(cx, set_alias, "set", 1, data.into())),
        enumerable: Some(is_shown),
        configurable: Some(true),
        ..PropertyDescriptor::default()
    };
    calls::define(cx, o, key, own)
}

fn get_alias<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (v, is_shown) = (data.item(cx, 1u64), data.item(cx, 2u64));
    write_alias(cx, this, data, v, is_shown.as_bool() == Some(true))?;
    Ok(v)
}

fn set_alias<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    write_alias(cx, this, data, args.get(0), true)?;
    Ok(Local::undefined())
}

/// Gives `this` the property of the alias of `data`.
fn write_alias<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    data: Data<'s>,
    v: Local<'s>,
    is_shown: bool,
) -> JsResult<()> {
    let key = data.key(cx, 0u64)?;
    let Some(o) = this.as_object() else {
        let text = "Object.defineProperty called on non-object";
        return Err(calls::type_error(cx, text));
    };
    calls::define(
        cx,
        o,
        key,
        PropertyDescriptor::data(v, true, is_shown, true),
    )
}

// ---- the global ----------------------------------------------------------------------------------

/// Defines `globalThis.crypto`: node's accessor (enumerable, configurable, with no setter). The object
/// is made at the first read, without node:crypto. Not here: the globals `Crypto`, `CryptoKey` and
/// `SubtleCrypto`, which cost each start of a program 3 times as much as this one.
pub(super) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let get_fn = calls::closure(cx, global_crypto, "get crypto", 0, k.into());
    let g = cx.global();
    calls::define(
        cx,
        g,
        "crypto",
        PropertyDescriptor {
            value: None,
            get: Some(get_fn),
            set: Some(Local::undefined()),
            writable: None,
            enumerable: Some(true),
            configurable: Some(true),
        },
    )
}

fn global_crypto<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    webcrypto::object(cx, k, Which::Crypto)
}

// ---- the bytes of a buffer -------------------------------------------------------------------------

/// A buffer, the first byte in it, and the count of bytes.
type BytesAt<'s> = (Local<'s, JsObject>, u64, u64);

/// The bytes that one read of a shared buffer or one write of random bytes takes.
const PIECE: u64 = 1 << 16;

/// Gives `f` the `len` bytes of `buffer` from `start` on, in their place. Those of a SharedArrayBuffer,
/// which another thread may write, come as copies of at most [`PIECE`] bytes.
fn each_piece<'s>(
    cx: &mut Cx<'s>,
    (buffer, start, len): BytesAt<'s>,
    f: &mut dyn FnMut(&[u8]),
) -> JsResult<()> {
    if !cx.is_shared_array_buffer(buffer) {
        return cx.fill_buffer_bytes(buffer, start, len, |bytes| f(bytes));
    }
    let mut bytes: Vec<u8> = Vec::new();
    let mut at = 0;
    while at < len {
        let count = (len - at).min(PIECE);
        bytes.clear();
        cx.read_buffer_bytes(buffer, start + at, count, &mut bytes)?;
        f(&bytes);
        at += count;
    }
    Ok(())
}

/// Copies the bytes of a place to `to`, which has its length.
fn copy_bytes<'s>(cx: &mut Cx<'s>, place: BytesAt<'s>, mut to: &mut [u8]) -> JsResult<()> {
    each_piece(cx, place, &mut |bytes| {
        let (now, rest) = std::mem::take(&mut to).split_at_mut(bytes.len());
        now.copy_from_slice(bytes);
        to = rest;
    })
}

/// `timingSafeEqual(a, b)` (`src/crypto/crypto_timing.cc`): whether 2 buffers of the same length have the
/// same bytes, in a time that does not depend on the bytes.
fn timing_safe_equal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut places = [None, None];
    for (i, place) in places.iter_mut().enumerate() {
        *place = buffer_source(cx, args.get(i))?;
        if place.is_none() {
            let text = format!(
                "The \"buf{}\" argument must be an instance of ArrayBuffer, Buffer, TypedArray, or DataView.",
                i + 1
            );
            return Err(throw_code(
                cx,
                ErrorKind::TypeError,
                &text,
                "ERR_INVALID_ARG_TYPE",
            ));
        }
    }
    let [Some(a), Some(b)] = places else {
        return Ok(Local::undefined());
    };
    if a.2 != b.2 {
        let text = "Input buffers must have the same byte length";
        let code = "ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH";
        return Err(throw_code(cx, ErrorKind::RangeError, text, code));
    }
    // The bytes of the first one are copied: only one buffer can be read in its place at a time.
    let mut few = [0u8; 64];
    let mut many: Vec<u8> = Vec::new();
    let first = match few.get_mut(..a.2 as usize) {
        Some(first) => first,
        None => {
            many.resize(a.2 as usize, 0);
            &mut many
        }
    };
    copy_bytes(cx, a, first)?;
    let mut rest = &*first;
    let mut differs = 0u64;
    each_piece(cx, b, &mut |bytes| {
        let (now, later) = rest.split_at(bytes.len());
        differs |= random::difference(now, bytes);
        rest = later;
    })?;
    old_kind(cx, nt, Local::boolean(differs == 0))
}

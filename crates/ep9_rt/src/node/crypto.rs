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

//! `node:crypto` and the global `crypto`: a port of node's files (v24.22.1, MIT) on the functions of `ep9_crypto`,
//! which has aws-lc below it. No JS file runs. What node has only with OpenSSL 3 (`createMac`, engines, a FIPS mode, a
//! heap of its own, the curves and ciphers that aws-lc leaves out) gives the answers of a node that is built on
//! BoringSSL: `process.features.openssl_is_boringssl` is true.
//!
//! | File | What |
//! |---|---|
//! | `argon2.rs`, `kdf.rs` | `argon2`; `pbkdf2`, `scrypt`, `hkdf` |
//! | `hash.rs`, `hmac.rs` | `createHash`, `hash`, `getHashes`, the class `Hash`; `createHmac`, the class `Hmac` |
//! | `cipher.rs`, `rsa.rs` | `createCipheriv`, `createDecipheriv`; `publicEncrypt` and the other 3 |
//! | `stream.rs` | a `Hash` or a cipher as a stream: node:stream is loaded at the first use as one |
//! | `keys.rs`, `keygen.rs` | the key objects and their formats; `generateKeyPair`, `generateKey` |
//! | `sig.rs`, `kem.rs`, `dh.rs` | `sign`, `verify`; `encapsulate`, `decapsulate`; Diffie-Hellman on groups and curves |
//! | `x509.rs`, `certificate.rs` | `X509Certificate`, `parsePKCS12`; `Certificate` (SPKAC) |
//! | `prime.rs`, `random_values.rs`, `random.rs` | prime numbers; the random functions; the store of random bytes |
//! | `webcrypto.rs`, `webcrypto/` | the object `crypto`, `crypto.subtle`, `CryptoKey` |
//! | `info.rs`, `constants.rs` | the lists of names and what the module says of itself; `crypto.constants` |
//! | `native.rs`, `jobs.rs` | the parts of objects in Rust; the work on threads |
//! | `seam.rs` | what `node:tls` takes from here |
//! | `args.rs`, `checks.rs`, `data.rs` | arguments and errors; the record of the functions |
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

mod argon2;
mod args;
pub(super) mod calls;
mod certificate;
pub(super) mod checks;
mod cipher;
pub(super) mod constants;
pub(super) mod data;
mod dh;
mod hash;
mod hmac;
mod info;
mod jobs;
mod kdf;
mod kem;
mod keygen;
mod keys;
pub(super) mod lists;
pub(crate) mod native;
mod prime;
mod random;
mod random_values;
mod rsa;
#[allow(unused_imports, reason = "node:tls uses it")]
pub(super) mod seam;
mod sig;
mod stream;
pub(super) mod webcrypto;
mod x509;

use ep9_crypto::wiped::{is_equal, wipe, wipe_vec};
use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostForm, HostTable, IntrinsicId, JsObject, JsResult, Local,
    PropAttrs, PropertyDescriptor,
};

use self::data::Data;
use self::lists::words;
use self::native::Class;
use super::event_target::{LazyGlobal, lazy_names};
use super::{k_of, throw_code};
use crate::keep;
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
    /// The completion host functions of `crypto.argon2` and of `jobs.rs`, made at the first call.
    Argon2Done,
    JobDone,
    /// The class `Writable`, when a `Sign` or a `Verify` needed it.
    Writable,
    /// The private names of `native.rs`: of the number of the part in Rust, and of 2 values of a class.
    KeyNative,
    KeyFirst,
    KeySecond,
    /// The objects `crypto` and `crypto.subtle`, made at the first read.
    Crypto,
    Subtle,
    CryptoClass,
    SubtleClass,
    /// The list of `getCiphers`, from its first call on.
    Ciphers,
    /// The private names of the fields of a handle.
    Fields,
    /// 3 items for each class of `native.rs` (the last ones here).
    Classes = Item::Fields as isize + hash::FIELDS.len() as isize,
}

const ITEMS: usize = Item::Classes as usize + 3 * native::CLASSES;

impl From<Item> for u64 {
    fn from(item: Item) -> u64 {
        item as u64
    }
}

// ---- the module -----------------------------------------------------------------------------------

/// The names of node's module, in its order: those before the random functions, those after them up to
/// `hash`, and the rest.
const FIRST: &str = "checkPrime checkPrimeSync createCipheriv createDecipheriv \
     createDiffieHellman createDiffieHellmanGroup createECDH createHash createHmac createMac \
     createPrivateKey createPublicKey createSecretKey createSign createVerify diffieHellman generatePrime \
     generatePrimeSync getCiphers getCipherInfo getCurves getDiffieHellman getHashes getMacs hkdf hkdfSync \
     parsePKCS12 pbkdf2 pbkdf2Sync generateKeyPair generateKeyPairSync generateKey generateKeySync \
     privateDecrypt privateEncrypt publicDecrypt publicEncrypt";
const SECOND: &str = "scrypt scryptSync sign setEngine timingSafeEqual getFips setFips verify";
const LAST: &str = "encapsulate decapsulate Certificate Cipheriv Decipheriv DiffieHellman \
     DiffieHellmanGroup ECDH Hash Hmac KeyObject Sign Verify X509Certificate secureHeapUsed";

/// The functions of the files of this folder.
fn function(name: &str) -> Option<(u32, HostFn)> {
    let all = hash::FUNCTIONS
        .iter()
        .chain(&info::FUNCTIONS)
        .chain(&kdf::FUNCTIONS)
        .chain(&prime::FUNCTIONS)
        .chain(&keys::FUNCTIONS)
        .chain(&keygen::FUNCTIONS)
        .chain(&cipher::FUNCTIONS)
        .chain(&rsa::FUNCTIONS)
        .chain(&sig::FUNCTIONS)
        .chain(&dh::FUNCTIONS)
        .chain(&kem::FUNCTIONS)
        .chain(&x509::FUNCTIONS)
        .chain(&hmac::FUNCTIONS);
    let mut all = all.filter(|(one, ..)| *one == name);
    all.next().map(|(_, length, f)| (*length, *f))
}

/// The classes of the module.
const CLASSES: [(&str, Class); 12] = [
    ("Certificate", Class::Certificate),
    ("Cipheriv", Class::Cipheriv),
    ("Decipheriv", Class::Decipheriv),
    ("DiffieHellman", Class::DiffieHellman),
    ("DiffieHellmanGroup", Class::DiffieHellmanGroup),
    ("ECDH", Class::Ecdh),
    ("Hmac", Class::Hmac),
    ("KeyObject", Class::KeyObject),
    ("Sign", Class::Sign),
    ("Verify", Class::Verify),
    ("X509Certificate", Class::X509Certificate),
    ("CryptoKey", Class::CryptoKey),
];

fn list(t: &mut HostTable, names: &'static str) {
    t.file("node:crypto");
    for name in words(names) {
        if name == "timingSafeEqual" {
            t.method(name, 0, timing_safe_equal)
                .short::<TimingSafeEqual>(2)
                .enumerable();
            continue;
        }
        let class = CLASSES.iter().find(|(one, _)| *one == name);
        match (name, function(name), class) {
            ("Hash", ..) => t.item(name, Item::Hash as u32),
            (_, Some((length, f)), _) => t.method(name, length, f),
            (_, _, Some((_, class))) => t.item(name, class.item(0) as u32),
            // (no name of node comes here)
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
    let data = data_of(cx, k)?;
    hash_record(cx, data)?;
    for (_, class) in CLASSES {
        if class != Class::CryptoKey {
            class.ctor(cx, data)?;
        }
    }
    let exports = cx.new_object();
    for table in [
        argon2::members as fn(&mut HostTable),
        first,
        random_values::members,
        second,
        one_shot,
        last,
    ] {
        cx.define_host_members(exports, table, data.value())?;
    }
    let none = Local::undefined();
    // crypto.fips is deprecated. DEP0093. Use crypto.getFips()/crypto.setFips()
    let fips = PropertyDescriptor {
        get: Some(calls::closure(cx, info::fips::<false>, "getFips", 0, none)),
        set: Some(calls::closure(cx, info::fips::<true>, "setFips", 1, none)),
        ..PropertyDescriptor::default()
    };
    calls::define(cx, exports, "fips", fips)?;
    cx.define_host_members(exports, defined, data.value())?;
    // `util.promisify(generateKeyPair)` gives an object with both keys (node: `customPromisifyArgs`).
    let pair = calls::read(cx, exports.into(), "generateKeyPair")?;
    if let Some(pair) = pair.as_object() {
        let name = cx.new_string("nodejs.util.promisify.args")?;
        let symbol = cx.symbol_for(name)?;
        let key = cx.to_property_key(symbol)?;
        let names = calls::texts(cx, &mut ["publicKey", "privateKey"].into_iter())?;
        let own = PropertyDescriptor::data(names.into(), false, false, false);
        calls::define(cx, pair, key, own)?;
    }
    // Aliases for randomBytes are deprecated.
    // The ecosystem needs those to exist for backwards compatibility.
    let random_bytes = calls::read(cx, exports.into(), "randomBytes")?;
    for name in ["prng", "pseudoRandomBytes", "rng"] {
        alias(cx, exports, name, random_bytes, false)?;
    }
    Ok(exports.into())
}

/// The name of the record in the table of the modules.
const RECORD: &str = "ep9:crypto";

/// The record of the realm of `k`, made at its first use: by `node:crypto`, or by the global `crypto`.
fn data_of<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Data<'s>> {
    if let Some(data) = keep::mods_get(cx, k, RECORD)?.and_then(Data::from) {
        return Ok(data);
    }
    let data = Data::new::<ITEMS>(cx);
    data.put(cx, Item::Keep, k)?;
    for (item, name) in [
        (Item::KeyNative, "#native"),
        (Item::KeyFirst, "#first"),
        (Item::KeySecond, "#second"),
    ] {
        let name = cx.new_private_name(name);
        data.put(cx, item, name.value())?;
    }
    keep::mods_set(cx, k, RECORD, data.value())?;
    Ok(data)
}

/// [`data_of`] for the realm that runs.
fn data_of_realm<'s>(cx: &mut Cx<'s>) -> JsResult<Data<'s>> {
    let k = keep::of_global(cx)?;
    data_of(cx, k)
}

/// The record, if the realm has one: with none there is no key and no certificate.
fn data_if_there<'s>(cx: &mut Cx<'s>) -> JsResult<Option<Data<'s>>> {
    let k = keep::of_global(cx)?;
    Ok(keep::mods_get(cx, k, RECORD)?.and_then(Data::from))
}

/// The items for the class `Hash` and for the constants.
fn hash_record<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<()> {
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
    data.put(cx, Item::LikeHash, like)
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

fn get_webcrypto<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    webcrypto::object(cx, data, Item::Crypto)
}

fn get_subtle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    webcrypto::object(cx, data, Item::Subtle)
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

/// The global classes.
pub(super) const GLOBALS: [LazyGlobal; 3] = [
    (lazy_names!("Crypto"), global_class::<0>),
    (lazy_names!("CryptoKey"), global_class::<1>),
    (lazy_names!("SubtleCrypto"), global_class::<2>),
];

fn global_class<'s, const WHICH: usize>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = GLOBALS.get(WHICH).map_or("", |([name, ..], _)| *name);
    let k = k_of(cx, &args)?;
    let data = data_of(cx, k)?;
    let v = webcrypto::global_class(cx, data, name)?;
    super::settle(cx, name, PropertyDescriptor::data(v, true, false, true))?;
    Ok(v)
}

/// Defines `globalThis.crypto`: node's accessor (enumerable, configurable, with no setter). The object
/// is made at the first read, without node:crypto.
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
    let data = data_of(cx, k)?;
    webcrypto::object(cx, data, Item::Crypto)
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

/// Element byte sizes for Table 71 TypedArray kinds (0..12).
const ELEMENT_SIZE: [u64; 12] = [1, 1, 1, 2, 2, 4, 4, 8, 8, 2, 4, 8];

/// Non-shared `(buffer, byte_offset, byte_length)` for `v` without throwing. Returns `None` for
/// non-buffers, SharedArrayBuffers, or detached/out-of-bounds views so the full host function runs.
#[inline(always)]
fn fast_non_shared_source<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> Option<BytesAt<'s>> {
    if let Some(e) = cx.typed_array_element(v) {
        let size = *ELEMENT_SIZE.get(usize::from(e))?;
        let n = cx.typed_array_length(v).ok()??;
        let buf = cx.typed_array_buffer(v).ok()?;
        if cx.is_shared_array_buffer(buf) {
            return None;
        }
        let off = cx.typed_array_byte_offset(v).ok()?;
        let len = n.checked_mul(size)?;
        return Some((buf, off, len));
    }
    if cx.is_array_buffer(v) {
        let o = v.as_object()?;
        let len = cx.array_buffer_byte_length(o).ok()?;
        return Some((o, 0, len));
    }
    if cx.is_data_view(v) {
        let buf = cx.data_view_buffer(v).ok()?;
        if cx.is_shared_array_buffer(buf) {
            return None;
        }
        let len = cx.data_view_byte_length(v).ok()??;
        let off = cx.data_view_byte_offset(v).ok()??;
        return Some((buf, off, len));
    }
    None
}

/// Constant-time comparison of two equal-length ranges (> 64 B) in non-shared ArrayBuffers.
#[inline(never)]
fn compare_non_shared_large<'s>(cx: &mut Cx<'s>, a: BytesAt<'s>, b: BytesAt<'s>) -> JsResult<bool> {
    let (buf_a, off_a, len) = a;
    let (buf_b, off_b, _) = b;
    let mut chunk = [0u8; 1024];
    let mut at = 0u64;
    let mut differs = 0u8;
    let mut err = None;
    while at < len {
        let count = (len - at).min(chunk.len() as u64);
        let part = chunk.get_mut(..count as usize).unwrap_or_default();
        if let Err(t) = cx.fill_buffer_bytes(buf_a, off_a + at, count, |bytes| {
            part.copy_from_slice(bytes);
        }) {
            err = Some(t);
            break;
        }
        match cx.fill_buffer_bytes(buf_b, off_b + at, count, |bytes| {
            u8::from(!is_equal(part, bytes))
        }) {
            Ok(d) => differs |= d,
            Err(t) => {
                err = Some(t);
                break;
            }
        }
        at += count;
    }
    wipe(&mut chunk);
    if let Some(t) = err {
        return Err(t);
    }
    Ok(std::hint::black_box(differs) == 0)
}

/// Constant-time comparison of two equal-length ranges in non-shared ArrayBuffers with zero heap
/// allocation.
#[inline(always)]
fn compare_non_shared<'s>(cx: &mut Cx<'s>, a: BytesAt<'s>, b: BytesAt<'s>) -> JsResult<bool> {
    let (buf_a, off_a, len) = a;
    let (buf_b, off_b, _) = b;
    if len == 0 {
        return Ok(true);
    }
    if let Ok(n) = usize::try_from(len)
        && n <= 64
    {
        let mut first = [0u8; 64];
        let res = (|| {
            let slice = first.get_mut(..n).unwrap_or_default();
            cx.fill_buffer_bytes(buf_a, off_a, len, |bytes| slice.copy_from_slice(bytes))?;
            cx.fill_buffer_bytes(buf_b, off_b, len, |bytes| is_equal(slice, bytes))
        })();
        wipe(&mut first);
        return res;
    }
    compare_non_shared_large(cx, a, b)
}

/// Leaf form for `timingSafeEqual(a, b)` on two equal-length non-shared buffers.
struct TimingSafeEqual;

impl HostForm for TimingSafeEqual {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        a: Local<'s>,
        b: Local<'s>,
    ) -> Option<Local<'s>> {
        let a = fast_non_shared_source(cx, a)?;
        let b = fast_non_shared_source(cx, b)?;
        if a.2 != b.2 {
            return None;
        }
        let eq = compare_non_shared(cx, a, b).ok()?;
        Some(Local::boolean(eq))
    }
}

/// `timingSafeEqual(a, b)` (`src/crypto/crypto_timing.cc`): whether 2 buffers of the same length have the
/// same bytes, in a time that does not depend on the bytes.
fn timing_safe_equal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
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
    let eq = if !cx.is_shared_array_buffer(a.0) && !cx.is_shared_array_buffer(b.0) {
        compare_non_shared(cx, a, b)?
    } else {
        let mut ca: Vec<u8> = Vec::new();
        let mut cb: Vec<u8> = Vec::new();
        let mut at = 0u64;
        let mut differs = 0u8;
        let mut err = None;
        while at < a.2 {
            let count = (a.2 - at).min(PIECE);
            ca.clear();
            cb.clear();
            if let Err(t) = cx
                .read_buffer_bytes(a.0, a.1 + at, count, &mut ca)
                .and_then(|()| cx.read_buffer_bytes(b.0, b.1 + at, count, &mut cb))
            {
                err = Some(t);
                break;
            }
            differs |= u8::from(!is_equal(&ca, &cb));
            at += count;
        }
        wipe_vec(&mut ca);
        wipe_vec(&mut cb);
        if let Some(t) = err {
            return Err(t);
        }
        std::hint::black_box(differs) == 0
    };
    Ok(Local::boolean(eq))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
    use crate::runtime::Runtime;

    /// `TimingSafeEqual` and `randomBytes`/`randomFillSync`/`getRandomValues` give identical
    /// behavior with `Cx::set_human_fast_paths` on and off.
    #[test]
    fn crypto_matches_with_human_fast_paths_off() {
        let code = r#"
globalThis.process; globalThis.Buffer;
const c = require('node:crypto');
__setFast();
const out = [];
for (const len of [0, 1, 7, 8, 31, 32, 33, 63, 64, 65, 256, 4096]) {
  const a = Buffer.alloc(len, 0x42);
  const b = Buffer.alloc(len, 0x42);
  out.push(c.timingSafeEqual(a, b));
  if (len > 0) {
    const d0 = Buffer.from(a);
    d0[0] ^= 1;
    const dLast = Buffer.from(a);
    dLast[len - 1] ^= 0x80;
    out.push(c.timingSafeEqual(a, d0), c.timingSafeEqual(a, dLast));
  }
}
const backing = new ArrayBuffer(64);
new Uint8Array(backing).fill(0x33);
out.push(c.timingSafeEqual(new Uint8Array(backing, 0, 32), new Uint8Array(backing, 32, 32)));
out.push(c.timingSafeEqual(new DataView(backing, 0, 32), new Uint8Array(backing, 32, 32)));
out.push(c.timingSafeEqual(backing, backing.slice(0)));
const sab1 = new SharedArrayBuffer(32);
const sab2 = new SharedArrayBuffer(32);
new Uint8Array(sab1).fill(0x77);
new Uint8Array(sab2).fill(0x77);
out.push(c.timingSafeEqual(sab1, sab2));
new Uint8Array(sab2)[31] ^= 1;
out.push(c.timingSafeEqual(sab1, sab2));
try { c.timingSafeEqual(Buffer.alloc(4), Buffer.alloc(5)); } catch (e) { out.push(e.code); }
try { c.timingSafeEqual('abcd', Buffer.alloc(4)); } catch (e) { out.push(e.code); }
try { new c.timingSafeEqual(Buffer.alloc(4), Buffer.alloc(4)); out.push('ok'); } catch (e) { out.push(e.name); }
const det = new ArrayBuffer(16);
const detView = new Uint8Array(det);
structuredClone(det, { transfer: [det] });
out.push(c.timingSafeEqual(det, Buffer.alloc(0)), c.timingSafeEqual(detView, Buffer.alloc(0)));
const rb = c.randomBytes(4096);
out.push(rb instanceof Buffer, rb.length, rb.buffer.byteLength);
const rf = Buffer.alloc(64);
out.push(c.randomFillSync(rf, 8, 48) === rf, rf.subarray(0, 8).every((x) => x === 0), rf.subarray(56).every((x) => x === 0));
const gv = new Uint8Array(32);
out.push(c.getRandomValues(gv) === gv);
print(JSON.stringify(out));
"#;
        let run = |on: bool| -> (u8, String) {
            let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
            let opts = RuntimeOptions {
                entry: Entry::Eval {
                    code: code.to_string(),
                    kind: EntryKind::Auto,
                },
                stdio: Stdio::Capture(Arc::clone(&buf)),
                clock: ClockKind::Test,
                ..RuntimeOptions::default()
            };
            let status = std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn(move || {
                    let mut rt = Runtime::new(opts).ok()?;
                    let toggle: ep9_vm::HostFn = if on {
                        |cx, _, _, _| {
                            cx.set_human_fast_paths(true);
                            Ok(ep9_vm::Local::undefined())
                        }
                    } else {
                        |cx, _, _, _| {
                            cx.set_human_fast_paths(false);
                            Ok(ep9_vm::Local::undefined())
                        }
                    };
                    rt.isolate().register_host_function("__setFast", 0, toggle);
                    Some(rt.run_main())
                })
                .ok()
                .and_then(|t| t.join().ok())
                .flatten()
                .unwrap_or(u8::MAX);
            let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
                .into_owned();
            (status, out)
        };
        let (s_on, out_on) = run(true);
        let (s_off, out_off) = run(false);
        assert_eq!(s_on, 0, "fast=true failed: {out_on}");
        assert_eq!(s_off, 0, "fast=false failed: {out_off}");
        assert_eq!(out_on, out_off);
        assert!(out_on.contains("ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH"));
        assert!(out_on.contains("ERR_INVALID_ARG_TYPE"));
    }
}

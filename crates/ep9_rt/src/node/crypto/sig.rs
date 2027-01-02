// Ported for ep9 from Node.js lib/internal/crypto/sig.js and src/crypto/crypto_sig.cc (v24.22.1).

//! `createSign`, `createVerify` with their classes, and `sign`, `verify`.

use std::sync::Arc;

use ep9_crypto::digest::{Alg, MAX_DIGEST, Sum};
use ep9_crypto::key::{Curve, KeyData, KeyType};
use ep9_crypto::sign::{self, How, SignProblem};
use ep9_vm::{Args, Cx, ErrorKind, HostTable, JsArray, JsResult, Local, Throw};

use super::args::{self, Fail, Form, bytes, bytes_of, coded, no_digest};
use super::calls::{self, read};
use super::checks::{self, old_kind};
use super::data::Data;
use super::hmac::{check_chunk, each_chunk};
use super::jobs::{self, Cost, JobEnd, JobValue, JobWork};
use super::keys::{self, Use};
use super::native::{self, Class, Native};
use super::{Item, hash};
use crate::node::errors;
use crate::node::process::is_view;
use crate::node::{buffer, coded_error, get, shared};

const FILE: &str = "node:internal/crypto/sig";

/// A signature of more bytes than these goes to a thread, also with a fast key.
const LONG: usize = 64 << 10;

pub(super) fn class<const SIGNS: bool>(t: &mut HostTable) {
    t.file(FILE);
    let name = if SIGNS { "Sign" } else { "Verify" };
    t.function_class(name, 2, new_object::<SIGNS>);
    t.method("_write", 3, write).enumerable().constructs();
    t.method("update", 2, update).enumerable().constructs();
    match SIGNS {
        true => t.method("sign", 2, sign_last),
        false => t.method("verify", 3, verify_last),
    }
    .enumerable()
    .constructs();
}

// ---- new Sign -------------------------------------------------------------------------------------

/// The class `Writable`, and `Sign` and `Verify` below it. They come there at the first use of one: node:stream costs
/// more than all of this module.
fn writable<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s>> {
    let made = data.item(cx, Item::Writable);
    if !made.is_undefined() {
        return Ok(made);
    }
    let k = data.object(cx, Item::Keep)?;
    let stream = get(cx, k, "node:stream")?;
    let writable = read(cx, stream, "Writable")?;
    let proto = read(cx, writable, "prototype")?;
    for class in [Class::Sign, Class::Verify] {
        let own = class.proto(cx, data)?;
        cx.set_prototype_of(own, proto)?;
        let own = class.ctor(cx, data)?;
        cx.set_prototype_of(own, writable)?;
    }
    data.put(cx, Item::Writable, writable)?;
    Ok(writable)
}

fn new_object<'s, const SIGNS: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let name = checks::string(cx, args.get(0), "algorithm")?;
    let Some(alg) = hash::lookup(cx, name)? else {
        return Err(coded(cx, "ERR_CRYPTO_INVALID_DIGEST", "Invalid digest"));
    };
    let writable = writable(cx, data)?;
    let class = if SIGNS { Class::Sign } else { Class::Verify };
    let native = Native::Sum(Box::new(Sum::new(alg)));
    let o = class.object(cx, data, nt, Some(native), &[])?;
    calls::call(cx, writable, o.into(), &[args.get(1)])?;
    Ok(o.into())
}

/// `createSign`, `createVerify`.
fn create<'s, const SIGNS: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = new_object::<SIGNS>(cx, Local::undefined(), args, Local::undefined())?;
    old_kind(cx, nt, o)
}

#[cold]
fn done_already(cx: &mut Cx<'_>) -> Throw {
    coded(cx, "ERR_CRYPTO_INVALID_STATE", "Not initialised")
}

fn update<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (chunk, encoding) = (args.get(0), args.get(1));
    check_chunk(cx, chunk, encoding)?;
    let Some(id) = native::id_of(cx, data, this)? else {
        return Err(errors::invalid_this(cx, "Sign"));
    };
    let rt = shared(cx)?;
    let mut live = rt.crypto.live.borrow_mut();
    let Some(Native::Sum(sum)) = live.get(id) else {
        return Err(done_already(cx));
    };
    each_chunk(cx, chunk, encoding, &mut |bytes| sum.update(bytes))?;
    old_kind(cx, nt, this)
}

fn write<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let f = read(cx, this, "update")?;
    calls::call_as(cx, f, this, "this.update", &[args.get(0), args.get(1)])?;
    calls::call_as(cx, args.get(2), none, "callback", &[])?;
    old_kind(cx, nt, none)
}

// ---- the options ----------------------------------------------------------------------------------

/// The options of a signature in the key argument.
#[derive(Clone, Copy, Default)]
struct SignOptions {
    padding: Option<i32>,
    salt: Option<i32>,
    is_p1363: bool,
}

/// `getIntOption(name, options)`.
fn int_option<'s>(cx: &mut Cx<'s>, options: Local<'s>, name: &str) -> JsResult<Option<i32>> {
    let v = read(cx, options, name)?;
    if v.is_undefined() {
        return Ok(None);
    }
    match v.as_number() {
        Some(n) if f64::from(n as i32) == n => Ok(Some(n as i32)),
        _ => {
            let name = format!("options.{name}");
            Err(checks::invalid_arg_value(cx, &name, v, None))
        }
    }
}

impl SignOptions {
    fn of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<SignOptions> {
        /// `RSA_PSS_SALTLEN_MAX_SIGN`.
        const LONGEST: i32 = -2;
        let padding = int_option(cx, v, "padding")?;
        let mut salt = int_option(cx, v, "saltLength")?;
        if padding == Some(sign::PSS) && salt.is_none() {
            salt = Some(LONGEST);
        }
        let mut is_p1363 = false;
        if v.is_object() && !v.is_callable() {
            let encoding = read(cx, v, "dsaEncoding")?;
            is_p1363 = match encoding.as_string() {
                Some(text) => match cx.to_rust_string(text)?.as_str() {
                    "der" => Some(false),
                    "ieee-p1363" => Some(true),
                    _ => None,
                },
                None if encoding.is_undefined() => Some(false),
                None => None,
            }
            .ok_or_else(|| checks::invalid_arg_value(cx, "options.dsaEncoding", encoding, None))?;
        }
        Ok(SignOptions {
            padding,
            salt,
            is_p1363,
        })
    }

    fn how(self, alg: Option<Alg>, context: &[u8]) -> How<'_> {
        How {
            alg,
            padding: self.padding,
            salt: self.salt,
            context,
        }
    }
}

/// `getContext(options)`.
fn context_of<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<Option<Vec<u8>>> {
    if options.is_undefined_or_null() {
        return Ok(None);
    }
    let v = read(cx, options, "context")?;
    if v.is_undefined() {
        return Ok(None);
    }
    if !is_view(cx, v) {
        let want = ["Buffer", "TypedArray", "DataView"];
        return Err(checks::invalid_arg_type(cx, "options.context", &want, v));
    }
    bytes_of(cx, v)
}

/// Takes the digest of a `Sign` or a `Verify`, which has none after it.
fn digest_of<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
) -> JsResult<(Alg, [u8; MAX_DIGEST], usize)> {
    match native::take(cx, data, this)? {
        Some(Native::Sum(sum)) => {
            let alg = sum.alg();
            let (bytes, len) = sum.finish();
            Ok((alg, bytes, len))
        }
        _ => Err(done_already(cx)),
    }
}

#[cold]
fn no_digest_step(cx: &mut Cx<'_>) -> Throw {
    let text = "Unsupported crypto operation";
    coded(cx, "ERR_CRYPTO_UNSUPPORTED_OPERATION", text)
}

/// `sign.sign(privateKey, encoding)`.
fn sign_last<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (key, encoding) = (args.get(0), args.get(1));
    if !cx.to_boolean(key) {
        let text = "No key provided to sign";
        return Err(coded_error(
            cx,
            ErrorKind::Error,
            text,
            "ERR_CRYPTO_SIGN_KEY_REQUIRED",
        ));
    }
    let input = keys::input(cx, data, key, Use::ConsumePrivate, "privateKey")?;
    let options = SignOptions::of(cx, key)?;
    let key = input.load(cx, true)?;
    if key.is_one_shot() {
        return Err(no_digest_step(cx));
    }
    let (alg, digest, len) = digest_of(cx, data, this)?;
    let digest = digest.get(..len).unwrap_or_default();
    let how = options.how(Some(alg), &[]);
    let mut out = sign::sign_digest(&key, &how, digest)
        .map_err(|e| Fail::ossl("Signing failed")(e).throw(cx))?;
    if options.is_p1363
        && let Some(other) = sign::to_p1363(&out, &key)
    {
        out = other;
    }
    let k = data.object(cx, Item::Keep)?;
    let form = Form::of(cx, encoding)?;
    let v = form.give(cx, k, &out)?;
    old_kind(cx, nt, v)
}

/// `verify.verify(key, signature, encoding)`.
fn verify_last<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let key = args.get(0);
    let input = keys::input(cx, data, key, Use::ConsumePublic, "key")?;
    let options = SignOptions::of(cx, key)?;
    let mut signature = bytes(cx, args.get(1), "signature", args.get(2))?;
    let key = input.load(cx, false)?;
    if key.is_one_shot() {
        return Err(no_digest_step(cx));
    }
    if options.is_p1363 && key.signature_part().is_some() {
        signature = match sign::from_p1363(&signature, &key) {
            Some(der) => der,
            None => {
                return Err(coded(
                    cx,
                    "ERR_CRYPTO_OPERATION_FAILED",
                    "Malformed signature",
                ));
            }
        };
    }
    let (alg, digest, len) = digest_of(cx, data, this)?;
    let digest = digest.get(..len).unwrap_or_default();
    let how = options.how(Some(alg), &[]);
    let is_good = sign::verify_digest(&key, &how, digest, &signature)
        .map_err(|e| Fail::ossl("Verification failed")(e).throw(cx))?;
    old_kind(cx, nt, Local::boolean(is_good))
}

// ---- sign and verify in one call ------------------------------------------------------------------

/// Whether one operation with this key of a curve takes at most about 50 us: P-256, Ed25519 and X25519. The others
/// need 90 to 380 us.
pub(super) fn has_fast_curve(key: &KeyData) -> bool {
    matches!(key.details().curve, None | Some(Curve::P256))
}

/// The cost of a signature with this key.
pub(super) fn cost(key: &KeyData, signs: bool, len: usize) -> Cost {
    let is_fast = match key.key_type() {
        Some(KeyType::Rsa | KeyType::RsaPss) => !signs,
        Some(KeyType::Ec | KeyType::Ed25519) => has_fast_curve(key),
        _ => false,
    };
    Cost::short_if(is_fast && len <= LONG)
}

fn problem(e: SignProblem, verifies: bool) -> Fail {
    match e {
        SignProblem::Ossl(e) => {
            let text = if verifies {
                "Verification failed"
            } else {
                "Signing failed"
            };
            Fail::ossl(text)(e)
        }
        SignProblem::Context => Fail::failed("Context parameter is unsupported"),
    }
}

/// The work of a signature: its bytes, or whether `signature` is right.
pub(super) fn work(
    key: Arc<KeyData>,
    alg: Option<Alg>,
    (padding, salt, is_p1363): (Option<i32>, Option<i32>, bool),
    context: Vec<u8>,
    message: Vec<u8>,
    signature: Option<Vec<u8>>,
) -> JobWork {
    let options = SignOptions {
        padding,
        salt,
        is_p1363,
    };
    Box::new(move || {
        let how = options.how(alg, &context);
        let Some(mut signature) = signature else {
            let mut out = sign::sign(&key, &how, &message).map_err(|e| problem(e, false))?;
            if options.is_p1363
                && let Some(other) = sign::to_p1363(&out, &key)
            {
                out = other;
            }
            return Ok(JobValue::Bytes(out));
        };
        if options.is_p1363 && key.signature_part().is_some() {
            signature = sign::from_p1363(&signature, &key).unwrap_or_default();
        }
        sign::verify(&key, &how, &message, &signature)
            .map(JobValue::Flag)
            .map_err(|e| problem(e, true))
    })
}

fn give<'s>(cx: &mut Cx<'s>, data: Data<'s>, out: JobValue) -> JsResult<Local<'s>> {
    match out {
        JobValue::Bytes(bytes) => {
            let k = data.object(cx, Item::Keep)?;
            buffer::new_buffer(cx, k, &bytes)
        }
        JobValue::Flag(flag) => Ok(Local::boolean(flag)),
        _ => Ok(Local::undefined()),
    }
}

fn finish<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    kept: Local<'s, JsArray>,
    done: JobEnd,
) -> JsResult<()> {
    jobs::to_callback(cx, kept, done, |cx, out| give(cx, data, out))
}

/// `sign(algorithm, data, key, callback)` and `verify(algorithm, data, key, signature, callback)`.
fn one_shot<'s, const SIGNS: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let none = Local::undefined();
    let (name, key) = (args.get(0), args.get(2));
    let callback = args.get(if SIGNS { 3 } else { 4 });
    if !name.is_undefined_or_null() {
        checks::string(cx, name, "algorithm")?;
    }
    if !callback.is_undefined() {
        checks::function(cx, callback, "callback")?;
    }
    let message = bytes(cx, args.get(1), "data", none)?;
    if SIGNS && !cx.to_boolean(key) {
        let text = "No key provided to sign";
        return Err(coded_error(
            cx,
            ErrorKind::Error,
            text,
            "ERR_CRYPTO_SIGN_KEY_REQUIRED",
        ));
    }
    let options = SignOptions::of(cx, key)?;
    let context = context_of(cx, key)?;
    let signature = match SIGNS {
        true => None,
        false => Some(bytes(cx, args.get(3), "signature", none)?),
    };
    let usage = match SIGNS {
        true => Use::ConsumePrivate,
        false => Use::ConsumePublic,
    };
    let key = keys::input(cx, data, key, usage, "key")?.load(cx, SIGNS)?;
    let alg = match name.as_string() {
        Some(text) => match hash::lookup(cx, text)? {
            Some(alg) => Some(alg),
            None => return Err(no_digest(cx, name)),
        },
        None => None,
    };
    let context = context.unwrap_or_default();
    if context.len() > 255 {
        let text = "context string must be at most 255 bytes";
        return Err(args::coded(cx, "ERR_OUT_OF_RANGE", text));
    }
    let cost = cost(&key, SIGNS, message.len());
    let more = (options.padding, options.salt, options.is_p1363);
    let work = work(key, alg, more, context, message, signature);
    let v = if callback.is_undefined() {
        let out = jobs::now(cx, work())?;
        give(cx, data, out)?
    } else {
        jobs::begin(cx, data, "SIGNREQUEST", cost, work, finish, &[callback])?;
        none
    };
    old_kind(cx, nt, v)
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 4] = [
    ("createSign", 2, create::<true>),
    ("createVerify", 2, create::<false>),
    ("sign", 4, one_shot::<true>),
    ("verify", 5, one_shot::<false>),
];

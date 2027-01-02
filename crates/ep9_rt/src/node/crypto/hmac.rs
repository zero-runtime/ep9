// Ported for ep9 from Node.js lib/internal/crypto/hash.js and src/crypto/crypto_hmac.cc (v24.22.1).

//! `createHmac` and the class `Hmac`.

use ep9_crypto::mac::Hmac;
use ep9_vm::{Args, Cx, HostTable, JsResult, JsStr, Local, Throw};

use super::args::{self, no_digest, string_option};
use super::calls;
use super::checks::{self, old_kind};
use super::data::Data;
use super::hash::{self, Out};
use super::native::{self, Class, Native};
use super::{Item, each_piece, keys};
use crate::node::errors::{self, Code};
use crate::node::process::is_view;
use crate::node::{buffer, buffer::Enc, shared};
use crate::web::buffer_source;

pub(super) fn class(t: &mut HostTable) {
    t.file(hash::FILE);
    t.function_class("Hmac", 3, new_hmac);
    t.method("update", 2, update).enumerable().constructs();
    t.method("digest", 1, digest).enumerable().constructs();
    t.method("_flush", 1, flush).enumerable().constructs();
    t.method("_transform", 3, transform)
        .enumerable()
        .constructs();
}

/// `new Hmac(hmac, key, options)`; a call with no `new` makes one too.
fn new_hmac<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    args::warn_once(cx, "DEP0181", "crypto.Hmac constructor is deprecated.")?;
    make(cx, &args, nt)
}

/// `nt`: the `new.target`, or undefined.
fn make<'s>(cx: &mut Cx<'s>, args: &Args<'s>, nt: Local<'s>) -> JsResult<Local<'s>> {
    let data = Data::of(cx, args)?;
    let (name, options) = (args.get(0), args.get(2));
    let text = checks::string(cx, name, "hmac")?;
    let encoding = string_option(cx, options, "encoding")?;
    let key = keys::secret(cx, data, args.get(1), encoding)?;
    let alg = hash::lookup(cx, text)?;
    let made = alg.and_then(|alg| Hmac::new(alg, key.bytes()));
    let Some(made) = made else {
        return Err(no_digest(cx, name));
    };
    let native = Some(Native::Hmac(Box::new(made)));
    let o = Class::Hmac.object(cx, data, nt, native, &[options])?;
    Ok(o.into())
}

/// `createHmac(hmac, key, options)`.
fn create<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = make(cx, &args, Local::undefined())?;
    old_kind(cx, nt, o)
}

#[cold]
fn no_hmac(cx: &mut Cx<'_>) -> Throw {
    errors::invalid_this(cx, "Hmac")
}

/// Calls `f` with the bytes of `chunk`, a view or a string in `encoding`. Code of a program does not run here.
pub(super) fn each_chunk<'s>(
    cx: &mut Cx<'s>,
    chunk: Local<'s>,
    encoding: Local<'s>,
    f: &mut dyn FnMut(&[u8]),
) -> JsResult<()> {
    let Some(text) = chunk.as_string() else {
        return match buffer_source(cx, chunk)? {
            Some(place) => each_piece(cx, place, f),
            None => Ok(()),
        };
    };
    let enc = buffer::name_enc(cx, encoding)?.unwrap_or(Enc::Utf8);
    if enc == Enc::Utf8 {
        let flat = cx.flatten(text)?;
        if let JsStr::Latin1(b) = cx.json_units(flat)
            && b.is_ascii()
        {
            f(b);
            return Ok(());
        }
    }
    f(&buffer::text_bytes(cx, text, enc)?);
    Ok(())
}

/// The checks of `update(data, encoding)` of `Hash`, `Hmac`, `Sign` and `Verify`: `data` is a string or a view.
pub(super) fn check_chunk<'s>(
    cx: &mut Cx<'s>,
    chunk: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<()> {
    match chunk.as_string() {
        Some(text) if !encoding.is_undefined() => hash::check_encoding(cx, text, encoding),
        Some(_) => Ok(()),
        None if is_view(cx, chunk) => Ok(()),
        None => Err(hash::no_chunk(cx, chunk)),
    }
}

/// The part of `this`; 0 after its digest.
fn open<'s>(cx: &mut Cx<'s>, data: Data<'s>, this: Local<'s>) -> JsResult<usize> {
    match native::id_of(cx, data, this)? {
        Some(id) => Ok(id),
        None => Err(no_hmac(cx)),
    }
}

/// Adds `chunk`: false if the digest was read.
fn feed<'s>(cx: &mut Cx<'s>, id: usize, chunk: Local<'s>, encoding: Local<'s>) -> JsResult<bool> {
    let rt = shared(cx)?;
    let mut live = rt.crypto.live.borrow_mut();
    let Some(Native::Hmac(hmac)) = live.get(id) else {
        return Ok(false);
    };
    each_chunk(cx, chunk, encoding, &mut |bytes| hmac.update(bytes))?;
    Ok(true)
}

fn update<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let id = open(cx, data, this)?;
    if id == 0 {
        return Err(errors::throw_with(cx, Code::CryptoHashFinalized, &[]));
    }
    let (chunk, encoding) = (args.get(0), args.get(1));
    check_chunk(cx, chunk, encoding)?;
    if !feed(cx, id, chunk, encoding)? {
        return Err(no_hmac(cx));
    }
    old_kind(cx, nt, this)
}

/// The digest in the form `out`; the empty one after the first.
fn finish<'s>(cx: &mut Cx<'s>, data: Data<'s>, this: Local<'s>, out: Out) -> JsResult<Local<'s>> {
    let k = data.object(cx, Item::Keep)?;
    match native::take(cx, data, this)? {
        Some(Native::Hmac(hmac)) => {
            let (mut bytes, size) = hmac.finish();
            let res = hash::give(cx, k, bytes.get(..size).unwrap_or_default(), out);
            ep9_crypto::wiped::wipe(&mut bytes);
            res
        }
        _ => hash::give(cx, k, &[], out),
    }
}

fn digest<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    open(cx, data, this)?;
    let mut encoding = args.get(0);
    if !encoding.is_string() && cx.to_boolean(encoding) {
        // (node: an explicit conversion of truthy values for backward compatibility)
        encoding = cx.to_string(encoding)?.into();
    }
    let out = Out::of(cx, encoding)?;
    let v = finish(cx, data, this, out)?;
    old_kind(cx, nt, v)
}

fn transform<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let id = open(cx, data, this)?;
    let none = Local::undefined();
    if feed(cx, id, args.get(0), args.get(1))? {
        calls::call_as(cx, args.get(2), none, "callback", &[])?;
    } else {
        let e = checks::error_of(cx, Code::CryptoHashUpdateFailed)?;
        calls::call_as(cx, args.get(2), none, "callback", &[e])?;
    }
    old_kind(cx, nt, none)
}

fn flush<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    open(cx, data, this)?;
    let none = Local::undefined();
    let sum = finish(cx, data, this, Out::Buffer)?;
    let push = calls::read(cx, this, "push")?;
    calls::call_as(cx, push, this, "this.push", &[sum])?;
    calls::call_as(cx, args.get(0), none, "callback", &[])?;
    old_kind(cx, nt, none)
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 1] = [("createHmac", 3, create)];

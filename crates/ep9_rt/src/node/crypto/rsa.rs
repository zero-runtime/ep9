// Ported for ep9 from Node.js lib/internal/crypto/cipher.js and src/crypto/crypto_cipher.cc (v24.22.1).

//! `publicEncrypt`, `publicDecrypt`, `privateEncrypt`, `privateDecrypt`.

use ep9_crypto::digest::Alg;
use ep9_crypto::rsa::{self, Op, Padding};
use ep9_vm::{Args, Cx, JsResult, Local};

use super::args::{bytes, coded, ossl};
use super::calls::read;
use super::checks::{self, old_kind};
use super::data::Data;
use super::keys::{self, Use};
use super::{Item, hash};
use crate::node::buffer;

const PKCS1: i32 = 1;
const OAEP: i32 = 4;

/// The hash function of an option, or an error of its own code.
fn hash_of<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<Option<Alg>> {
    if v.is_undefined() {
        return Ok(None);
    }
    let text = checks::string(cx, v, name)?;
    match hash::lookup(cx, text)? {
        Some(alg) => Ok(Some(alg)),
        None => Err(coded(
            cx,
            "ERR_OSSL_EVP_INVALID_DIGEST",
            "Invalid digest used",
        )),
    }
}

fn run<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    nt: Local<'s>,
    op: Op,
    usual: i32,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, args)?;
    let key = args.get(0);
    let (usage, name) = match op {
        Op::PrivateEncrypt | Op::PrivateDecrypt => (Use::ConsumePrivate, "privateKey"),
        _ => (Use::ConsumePublic, "key"),
    };
    let input = keys::input(cx, data, key, usage, name)?;
    let padding = read(cx, key, "padding")?;
    let (hash_v, mgf1_v) = (read(cx, key, "oaepHash")?, read(cx, key, "mgf1Hash")?);
    let (encoding, label) = (read(cx, key, "encoding")?, read(cx, key, "oaepLabel")?);
    if !hash_v.is_undefined() {
        checks::string(cx, hash_v, "key.oaepHash")?;
    }
    if !mgf1_v.is_undefined() {
        checks::string(cx, mgf1_v, "key.mgf1Hash")?;
    }
    let label = match label.is_undefined() {
        true => <Vec<u8>>::new(),
        false => bytes(cx, label, "key.oaepLabel", encoding)?,
    };
    let message = ep9_crypto::wiped::Wiped::from(bytes(cx, args.get(1), "buffer", encoding)?);
    // (node reads either kind of key for all 4; an operation that needs the private one says so)
    let key = input.load(cx, false)?;
    let id = match cx.to_boolean(padding) {
        true => cx.to_uint32(padding)?.cast_signed(),
        false => usual,
    };
    let padding = Padding {
        id,
        hash: hash_of(cx, hash_v, "key.oaepHash")?,
        mgf1: hash_of(cx, mgf1_v, "key.mgf1Hash")?,
        label: &label,
    };
    let out =
        rsa::run(&key, op, &padding, &message).map_err(|e| ossl(cx, &e, "Operation failed"))?;
    let k = data.object(cx, Item::Keep)?;
    let v = buffer::new_buffer(cx, k, &out)?;
    old_kind(cx, nt, v)
}

fn public_encrypt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    run(cx, &args, nt, Op::PublicEncrypt, OAEP)
}

fn public_decrypt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    run(cx, &args, nt, Op::PublicDecrypt, PKCS1)
}

fn private_encrypt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    run(cx, &args, nt, Op::PrivateEncrypt, PKCS1)
}

fn private_decrypt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    run(cx, &args, nt, Op::PrivateDecrypt, OAEP)
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 4] = [
    ("publicEncrypt", 2, public_encrypt),
    ("publicDecrypt", 2, public_decrypt),
    ("privateEncrypt", 2, private_encrypt),
    ("privateDecrypt", 2, private_decrypt),
];

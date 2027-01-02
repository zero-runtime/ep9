// Ported for ep9 from Node.js lib/internal/crypto/certificate.js and src/crypto/crypto_spkac.cc (v24.22.1).

//! The class `Certificate`: the signed public key of the old HTML element `keygen` (SPKAC).

use ep9_crypto::x509;
use ep9_vm::{Args, Cx, HostTable, JsResult, Local};

use super::Item;
use super::args::{bytes, coded};
use super::calls;
use super::checks::old_kind;
use super::data::Data;
use super::native::Class;
use crate::node::buffer;

pub(super) fn class(t: &mut HostTable) {
    t.file("node:internal/crypto/certificate");
    t.function_class("Certificate", 0, new_certificate);
    members(t);
    t.on_class();
    members(t);
}

fn members(t: &mut HostTable) {
    t.method("verifySpkac", 2, verify).enumerable().constructs();
    t.method("exportPublicKey", 2, export::<true>)
        .enumerable()
        .constructs();
    t.method("exportChallenge", 2, export::<false>)
        .enumerable()
        .constructs();
}

fn new_certificate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let o = Class::Certificate.object(cx, data, nt, None, &[])?;
    Ok(o.into())
}

/// The bytes of the first argument; the second one is the encoding of a string.
fn spkac<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Vec<u8>> {
    let text = bytes(cx, args.get(0), "spkac", args.get(1))?;
    match i32::try_from(text.len()) {
        Ok(_) => Ok(text),
        Err(_) => Err(coded(cx, "ERR_OUT_OF_RANGE", "spkac is too large")),
    }
}

fn verify<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = spkac(cx, &args)?;
    let v = match text.is_empty() {
        // (node's answer for no bytes)
        true => calls::text(cx, "")?,
        false => Local::boolean(x509::verify_spkac(&text)),
    };
    old_kind(cx, nt, v)
}

fn export<'s, const IS_KEY: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let text = spkac(cx, &args)?;
    let out = match IS_KEY {
        true => x509::spkac_public_key(&text),
        false => x509::spkac_challenge(&text),
    };
    let v = match out {
        Some(bytes) => {
            let k = data.object(cx, Item::Keep)?;
            buffer::new_buffer(cx, k, &bytes)?
        }
        None => calls::text(cx, "")?,
    };
    old_kind(cx, nt, v)
}

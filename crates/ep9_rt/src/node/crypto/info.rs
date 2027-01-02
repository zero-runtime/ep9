// Ported for ep9 from Node.js lib/internal/crypto/{util,cipher}.js and src/crypto/crypto_cipher.cc (v24.22.1).

//! The lists of `node:crypto` and what it says of itself: `getCiphers`, `getCurves`, `getMacs`, `getCipherInfo`,
//! `secureHeapUsed`, `setEngine`, `getFips`, `setFips`.

use ep9_crypto::cipher::{self, Cipher, Mode};
use ep9_vm::{Args, Cx, JsResult, Local};

use super::Item;
use super::args::{self, coded, int32};
use super::calls::{self, read};
use super::checks::{self, old_kind};
use super::data::Data;

fn get_ciphers<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    // (node keeps the list too, and gives a copy of it)
    let kept = match data.item(cx, Item::Ciphers).as_object() {
        Some(kept) => kept,
        None => {
            let list = calls::texts(cx, &mut cipher::names())?;
            data.put(cx, Item::Ciphers, list)?;
            list.into()
        }
    };
    let (list, count) = (cx.new_array(), cx.dense_count(kept));
    cx.dense_copy(list, 0, kept, 0, count, 0)?;
    old_kind(cx, nt, list.into())
}

/// The curves of the library, as OpenSSL names them.
fn get_curves<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut names = [
        "prime256v1",
        "secp224r1",
        "secp256k1",
        "secp384r1",
        "secp521r1",
    ]
    .into_iter();
    let list = calls::texts(cx, &mut names)?;
    old_kind(cx, nt, list.into())
}

/// There is no `EVP_MAC` below this module: node built on BoringSSL gives the same answers.
fn get_macs<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = cx.new_array();
    old_kind(cx, nt, list.into())
}

fn create_mac<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(coded(
        cx,
        "ERR_CRYPTO_MAC_NOT_SUPPORTED",
        "MAC is not supported",
    ))
}

/// `getCipherInfo(nameOrNid, options)`.
fn get_cipher_info<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (which, options) = (args.get(0), args.get(1));
    let none = Local::undefined();
    let found = match (which.as_string(), which.as_number()) {
        (Some(name), _) => Cipher::of_name(&cx.to_rust_string(name)?),
        (_, Some(_)) => Cipher::of_nid(int32(cx, which, "nameOrNid", f64::from(i32::MIN))?),
        _ => {
            let want = ["string", "number"];
            return Err(checks::invalid_arg_type(cx, "nameOrNid", &want, which));
        }
    };
    let (mut key, mut iv) = (None, None);
    if !options.is_undefined() {
        let options = checks::object(cx, options, "options")?.into();
        let lens = [
            read(cx, options, "keyLength")?,
            read(cx, options, "ivLength")?,
        ];
        for ((to, v), name) in [&mut key, &mut iv]
            .into_iter()
            .zip(lens)
            .zip(["options.keyLength", "options.ivLength"])
        {
            if !v.is_undefined() {
                *to = Some(int32(cx, v, name, f64::from(i32::MIN))?);
            }
        }
    }
    let Some(cipher) = found else {
        return old_kind(cx, nt, none);
    };
    let is_len = |want: usize, n: i32| usize::try_from(n) == Ok(want);
    if key.is_some_and(|n| usize::try_from(n).map_or(true, |n| !cipher.takes_key(n))) {
        return old_kind(cx, nt, none);
    }
    if let Some(n) = iv {
        let is_good = match cipher.mode() {
            Mode::Ccm => (7..=13).contains(&n),
            Mode::Gcm => true,
            _ => is_len(cipher.iv_len(), n),
        };
        if !is_good {
            return old_kind(cx, nt, none);
        }
    }
    let info = cx.new_object();
    if !cipher.mode_name().is_empty() {
        let mode = calls::text(cx, cipher.mode_name())?;
        calls::add(cx, info, "mode", mode)?;
    }
    let name = calls::text(cx, &cipher.name().to_ascii_lowercase())?;
    calls::add(cx, info, "name", name)?;
    calls::add(cx, info, "nid", Local::int32(cipher.nid()))?;
    if cipher.mode_name() != "stream" {
        let n = Local::int32(cipher.block() as i32);
        calls::add(cx, info, "blockSize", n)?;
    }
    let iv = iv.unwrap_or(cipher.iv_len() as i32);
    if iv != 0 {
        calls::add(cx, info, "ivLength", Local::int32(iv))?;
    }
    let key = key.unwrap_or(cipher.key_len() as i32);
    calls::add(cx, info, "keyLength", Local::int32(key))?;
    old_kind(cx, nt, info.into())
}

/// `secureHeapUsed()`: the library has no heap of its own.
fn secure_heap_used<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    for name in ["total", "used", "utilization", "min"] {
        calls::add(cx, o, name, Local::int32(0))?;
    }
    old_kind(cx, nt, o.into())
}

/// `setEngine(id, flags)`: the library has no engines.
fn set_engine<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    checks::string(cx, args.get(0), "id")?;
    if cx.to_boolean(args.get(1)) {
        checks::number(cx, args.get(1), "flags")?;
    }
    let text = "Custom engines not supported by this OpenSSL";
    Err(coded(cx, "ERR_CRYPTO_CUSTOM_ENGINE_NOT_SUPPORTED", text))
}

fn get_fips<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    old_kind(cx, nt, Local::int32(0))
}

/// `setFips(v)`: there is no FIPS mode to turn on.
fn set_fips<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if crate::node::shared(cx)?.workers.is_worker() {
        let text = "Calling crypto.setFips() is not supported in workers";
        let code = "ERR_WORKER_UNSUPPORTED_OPERATION";
        return Err(crate::node::throw_code(
            cx,
            ep9_vm::ErrorKind::TypeError,
            text,
            code,
        ));
    }
    if cx.to_boolean(args.get(0)) {
        let text = "Cannot set FIPS mode in a non-FIPS build.";
        return Err(coded(cx, "ERR_CRYPTO_FIPS_UNAVAILABLE", text));
    }
    old_kind(cx, nt, Local::undefined())
}

/// The getter (or the setter) of `crypto.fips`.
pub(super) fn fips<'s, const SETS: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = if SETS { "setFips" } else { "getFips" };
    let text = format!("The crypto.fips is deprecated. Please use crypto.{name}()");
    args::warn_once(cx, "DEP0093", &text)?;
    match SETS {
        true => set_fips(cx, this, args, nt),
        false => get_fips(cx, this, args, nt),
    }
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 9] = [
    ("getCiphers", 0, get_ciphers),
    ("getCurves", 0, get_curves),
    ("getMacs", 0, get_macs),
    ("createMac", 3, create_mac),
    ("getCipherInfo", 2, get_cipher_info),
    ("secureHeapUsed", 0, secure_heap_used),
    ("setEngine", 2, set_engine),
    ("getFips", 0, get_fips),
    ("setFips", 1, set_fips),
];

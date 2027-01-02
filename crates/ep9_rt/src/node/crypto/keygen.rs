// Ported for ep9 from Node.js lib/internal/crypto/keygen.js (v24.22.1).

//! `generateKeyPair`, `generateKey` and their forms that give the result at once.

use std::sync::Arc;

use ep9_crypto::digest::Alg;
use ep9_crypto::key::{Curve, KeyData, KeyType, Pss};
use ep9_crypto::new_key::{self, NewKey};
use ep9_crypto::wiped::Wiped;
use ep9_vm::{Args, Cx, ErrorKind, JsArray, JsResult, Local, Throw};

use super::args::{self, Fail, bytes_of, coded, int32};
use super::calls::{self, read};
use super::checks::{self, old_kind};
use super::data::Data;
use super::hash;
use super::jobs::{self, Cost, JobEnd, JobValue, JobWork, item};
use super::keys::{self, KeyOutput};
use crate::node::errors::validate;
use crate::node::throw_code;

/// The forms of a pair: `None` is a key object.
pub(super) type Forms = [Option<KeyOutput>; 2];

/// Random bytes for a new key.
pub(super) fn random(len: usize) -> Option<Wiped> {
    let mut bytes = Wiped::new(len);
    new_key::random(&mut bytes).then_some(bytes)
}

// ---- the options ----------------------------------------------------------------------------------

fn incompatible(cx: &mut Cx<'_>, a: &str, b: &str) -> Throw {
    let text = format!("Option \"{a}\" cannot be used in combination with option \"{b}\"");
    throw_code(
        cx,
        ErrorKind::TypeError,
        &text,
        "ERR_INCOMPATIBLE_OPTION_PAIR",
    )
}

/// A number of 0 and more that fits in 32 bits with a sign.
fn size<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<u32> {
    Ok(int32(cx, v, name, 0.0)?.unsigned_abs())
}

/// The hash function of an option with a new and an old name.
fn pss_hash<'s>(
    cx: &mut Cx<'s>,
    new: (Local<'s>, &str),
    old: (Local<'s>, &str),
    text: &str,
) -> JsResult<Option<Alg>> {
    let v = match cx.to_boolean(new.0) {
        true => new.0,
        false => old.0,
    };
    let Some(name) = v.as_string() else {
        return Ok(None);
    };
    match hash::lookup(cx, name)? {
        Some(alg) => Ok(Some(alg)),
        None => {
            let name = cx.to_rust_string(name)?;
            let text = format!("{text}: {name}");
            Err(coded(cx, "ERR_CRYPTO_INVALID_DIGEST", &text))
        }
    }
}

/// An old name of a PSS option: node warns.
fn old_option<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    new: Local<'s>,
    [name, other]: [&str; 2],
) -> JsResult<()> {
    if v.is_undefined() {
        return Ok(());
    }
    let text = format!("\"options.{name}\" is deprecated, use \"options.{other}\" instead.");
    args::warn(cx, "DEP0154", &text)?;
    let name = format!("options.{name}");
    checks::string(cx, v, &name)?;
    if cx.to_boolean(new) && !cx.is_strictly_equal(v, new) {
        return Err(checks::invalid_arg_value(cx, &name, v, None));
    }
    Ok(())
}

fn pss_limits<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<Option<Pss>> {
    let mut values = [Local::undefined(); 5];
    for (to, name) in values.iter_mut().zip([
        "hash",
        "mgf1Hash",
        "hashAlgorithm",
        "mgf1HashAlgorithm",
        "saltLength",
    ]) {
        *to = read(cx, options, name)?;
    }
    let [hash, mgf1, hash_algorithm, mgf1_algorithm, salt] = values;
    let salt = match salt.is_undefined() {
        true => None,
        false => Some(size(cx, salt, "options.saltLength")?),
    };
    for (v, name) in [
        (hash_algorithm, "options.hashAlgorithm"),
        (mgf1_algorithm, "options.mgf1HashAlgorithm"),
    ] {
        if !v.is_undefined() {
            checks::string(cx, v, name)?;
        }
    }
    old_option(cx, hash, hash_algorithm, ["hash", "hashAlgorithm"])?;
    old_option(cx, mgf1, mgf1_algorithm, ["mgf1Hash", "mgf1HashAlgorithm"])?;
    let alg = pss_hash(
        cx,
        (hash_algorithm, "hashAlgorithm"),
        (hash, "hash"),
        "Invalid digest",
    )?;
    let mgf1 = pss_hash(
        cx,
        (mgf1_algorithm, "mgf1HashAlgorithm"),
        (mgf1, "mgf1Hash"),
        "Invalid MGF1 digest",
    )?;
    if alg.is_none() && mgf1.is_none() && salt.is_none() {
        return Ok(None);
    }
    // (the values of the library for what the program left out: SHA-1, and the salt of the length of the digest)
    let hash = alg.unwrap_or(Alg::Sha1);
    Ok(Some(Pss {
        hash,
        mgf1: mgf1.unwrap_or(hash),
        salt: salt.unwrap_or(match alg {
            Some(alg) => alg.size() as u32,
            None => 20,
        }),
    }))
}

/// What a call of `generateKeyPair(type, options)` makes.
fn new_pair<'s>(cx: &mut Cx<'s>, name: Local<'s>, options: Local<'s>) -> JsResult<(NewKey, Forms)> {
    let text = checks::string(cx, name, "type")?;
    let text = cx.to_rust_string(text)?;
    let has_options = !options.is_undefined();
    if has_options {
        checks::object(cx, options, "options")?;
    }
    let kind = KeyType::of_name(&text);
    let mut forms = [None, None];
    for ((to, key), is_public) in forms
        .iter_mut()
        .zip(["publicKeyEncoding", "privateKeyEncoding"])
        .zip([true, false])
    {
        if !has_options {
            break;
        }
        let v = read(cx, options, key)?;
        if v.is_undefined_or_null() {
            continue;
        }
        let name = format!("options.{key}");
        if !v.is_object() || v.is_callable() {
            return Err(checks::invalid_arg_value(cx, &name, v, None));
        }
        // (a type that is none: its error comes below)
        let kind = kind.unwrap_or(KeyType::Dh);
        *to = Some(keys::output(cx, v, kind, is_public, Some(&name))?);
    }
    let needs = |cx: &mut Cx<'s>| checks::object(cx, options, "options").map(Into::into);
    let what = match kind {
        Some(kind @ (KeyType::Rsa | KeyType::RsaPss)) => {
            let options: Local<'s> = needs(cx)?;
            let v = read(cx, options, "modulusLength")?;
            let bits = checks::uint32(cx, v, "options.modulusLength")?;
            let v = read(cx, options, "publicExponent")?;
            let exponent = match v.is_undefined_or_null() {
                true => 0x10001,
                false => checks::uint32(cx, v, "options.publicExponent")?,
            };
            match kind {
                KeyType::Rsa => NewKey::Rsa { bits, exponent },
                _ => NewKey::RsaPss {
                    bits,
                    exponent,
                    limits: pss_limits(cx, options)?,
                },
            }
        }
        Some(KeyType::Dsa) => {
            let options: Local<'s> = needs(cx)?;
            let v = read(cx, options, "modulusLength")?;
            let bits = checks::uint32(cx, v, "options.modulusLength")?;
            let v = read(cx, options, "divisorLength")?;
            let divisor_bits = match v.is_undefined_or_null() {
                true => None,
                false => Some(size(cx, v, "options.divisorLength")?),
            };
            NewKey::Dsa { bits, divisor_bits }
        }
        Some(KeyType::Ec) => {
            let options: Local<'s> = needs(cx)?;
            let v = read(cx, options, "namedCurve")?;
            let curve = checks::string(cx, v, "options.namedCurve")?;
            let v = read(cx, options, "paramEncoding")?;
            if !v.is_undefined_or_null() {
                let text = match v.as_string() {
                    Some(text) => cx.to_rust_string(text)?,
                    None => String::new(),
                };
                match text.as_str() {
                    "named" => {}
                    // (a curve has no other form than its name here)
                    "explicit" => return Err(Fail::failed("Key generation failed").throw(cx)),
                    _ => {
                        let name = "options.paramEncoding";
                        return Err(checks::invalid_arg_value(cx, name, v, None));
                    }
                }
            }
            let curve = cx.to_rust_string(curve)?;
            match Curve::of_name(&curve) {
                Some(curve) => NewKey::Ec(curve),
                None => {
                    let text = "Invalid EC curve name";
                    return Err(coded(cx, "ERR_CRYPTO_INVALID_CURVE", text));
                }
            }
        }
        Some(KeyType::Dh) => {
            let options: Local<'s> = needs(cx)?;
            new_dh(cx, options)?
        }
        Some(kind) => NewKey::Plain(kind),
        None => {
            let reason = Some("must be a supported key type");
            return Err(checks::invalid_arg_value(cx, "type", name, reason));
        }
    };
    Ok((what, forms))
}

fn new_dh<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<NewKey> {
    let mut values = [Local::undefined(); 4];
    for (to, name) in values
        .iter_mut()
        .zip(["group", "prime", "primeLength", "generator"])
    {
        *to = read(cx, options, name)?;
    }
    let [group, prime, prime_len, generator] = values;
    if !group.is_undefined_or_null() {
        for (v, name) in [
            (prime, "prime"),
            (prime_len, "primeLength"),
            (generator, "generator"),
        ] {
            if !v.is_undefined_or_null() {
                return Err(incompatible(cx, "group", name));
            }
        }
        let name = checks::string(cx, group, "options.group")?;
        let name = cx.to_rust_string(name)?;
        if !ep9_crypto::dh::NAMES.contains(&name.to_ascii_lowercase().as_str()) {
            return Err(coded(cx, "ERR_CRYPTO_UNKNOWN_DH_GROUP", "Unknown DH group"));
        }
        return Ok(NewKey::DhGroup(name));
    }
    let mut bytes = None;
    let mut len = 0;
    if !prime.is_undefined_or_null() {
        if !prime_len.is_undefined_or_null() {
            return Err(incompatible(cx, "prime", "primeLength"));
        }
        validate::buffer(cx, prime, "options.prime".into())?;
        bytes = bytes_of(cx, prime)?;
    } else if !prime_len.is_undefined_or_null() {
        len = size(cx, prime_len, "options.primeLength")?;
    } else {
        let text = "At least one of the group, prime, or primeLength options is required";
        return Err(throw_code(
            cx,
            ErrorKind::TypeError,
            text,
            "ERR_MISSING_OPTION",
        ));
    }
    let g = match generator.is_undefined_or_null() {
        true => 2,
        false => size(cx, generator, "options.generator")?,
    };
    Ok(match bytes {
        Some(bytes) => NewKey::DhPrime(bytes, g),
        None => NewKey::DhSize(len, g),
    })
}

// ---- the functions --------------------------------------------------------------------------------

pub(super) fn pair_work(what: NewKey, forms: Forms) -> JobWork {
    Box::new(move || {
        let key = new_key::generate(&what).map_err(Fail::or_failed("Key generation job failed"))?;
        let public = key
            .public()
            .ok_or_else(|| Fail::failed("Key generation job failed"))?;
        Ok(JobValue::Pair(public, key, Box::new(forms)))
    })
}

/// The 2 keys of a pair in their forms.
fn give_pair<'s>(cx: &mut Cx<'s>, data: Data<'s>, out: JobValue) -> JsResult<[Local<'s>; 2]> {
    let mut values = [Local::undefined(); 2];
    let JobValue::Pair(public, private, forms) = out else {
        return Ok(values);
    };
    let pair = [(public, true), (private, false)];
    for ((to, (key, is_public)), form) in values.iter_mut().zip(pair).zip(*forms) {
        *to = match form {
            Some(form) => keys::write(cx, data, &key, &form, is_public)?,
            None => keys::key_object(cx, data, key)?,
        };
    }
    Ok(values)
}

fn finish_pair<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    kept: Local<'s, JsArray>,
    done: JobEnd,
) -> JsResult<()> {
    let callback = item(cx, kept, 0);
    let none = Local::undefined();
    let made = match done {
        Ok(out) => give_pair(cx, data, out),
        Err(fail) => Err(fail.throw(cx)),
    };
    match made {
        Ok([public, private]) => cx.call(callback, none, &[Local::null(), public, private])?,
        Err(t) => {
            let e = cx.catch_exception(t)?;
            cx.call(callback, none, &[e])?
        }
    };
    Ok(())
}

fn cost(what: &NewKey) -> Cost {
    Cost::short_if(matches!(what, NewKey::Ec(_) | NewKey::Plain(_)))
}

/// `type, options, callback` with the options left out.
fn shifted<'s>(args: &Args<'s>) -> [Local<'s>; 2] {
    match args.get(1).is_callable() {
        true => [Local::undefined(), args.get(1)],
        false => [args.get(1), args.get(2)],
    }
}

fn generate_pair<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let [options, callback] = shifted(&args);
    checks::function(cx, callback, "callback")?;
    let (what, forms) = new_pair(cx, args.get(0), options)?;
    let cost = cost(&what);
    let work = pair_work(what, forms);
    let name = "KEYPAIRGENREQUEST";
    jobs::begin(cx, data, name, cost, work, finish_pair, &[callback])?;
    old_kind(cx, nt, Local::undefined())
}

fn generate_pair_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (what, forms) = new_pair(cx, args.get(0), args.get(1))?;
    let out = jobs::now(cx, pair_work(what, forms)())?;
    let [public, private] = give_pair(cx, data, out)?;
    let o = cx.new_object();
    calls::add(cx, o, "publicKey", public)?;
    calls::add(cx, o, "privateKey", private)?;
    old_kind(cx, nt, o.into())
}

/// The secret key of `generateKey(type, options)`.
fn new_secret<'s>(cx: &mut Cx<'s>, name: Local<'s>, options: Local<'s>) -> JsResult<Arc<KeyData>> {
    let text = checks::string(cx, name, "type")?;
    let options = checks::object(cx, options, "options")?;
    let v = read(cx, options.into(), "length")?;
    let bits = match cx.to_rust_string(text)?.as_str() {
        "hmac" => {
            let range = (8.0, 2_147_483_647.0);
            validate::integer(cx, v, "options.length".into(), range)?
        }
        "aes" => match v.as_number() {
            Some(n) if [128.0, 192.0, 256.0].contains(&n) => n,
            _ => {
                let reason = Some("must be one of: 128, 192, 256");
                return Err(checks::invalid_arg_value(cx, "options.length", v, reason));
            }
        },
        _ => {
            let reason = Some("must be a supported key type");
            return Err(checks::invalid_arg_value(cx, "type", name, reason));
        }
    };
    let Some(bytes) = random(bits as usize / 8) else {
        return Err(coded(
            cx,
            "ERR_CRYPTO_OPERATION_FAILED",
            "Key generation failed",
        ));
    };
    Ok(KeyData::secret_of(bytes))
}

fn finish_secret<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    kept: Local<'s, JsArray>,
    done: JobEnd,
) -> JsResult<()> {
    jobs::to_callback(cx, kept, done, |cx, out| match out {
        JobValue::Secret(key) => keys::key_object(cx, data, key),
        _ => Ok(Local::undefined()),
    })
}

fn generate_key<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let [options, callback] = shifted(&args);
    checks::function(cx, callback, "callback")?;
    let key = new_secret(cx, args.get(0), options)?;
    let work: JobWork = Box::new(move || Ok(JobValue::Secret(key)));
    let name = "KEYGENREQUEST";
    jobs::begin(cx, data, name, Cost::Tiny, work, finish_secret, &[callback])?;
    old_kind(cx, nt, Local::undefined())
}

fn generate_key_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let key = new_secret(cx, args.get(0), args.get(1))?;
    let v = keys::key_object(cx, data, key)?;
    old_kind(cx, nt, v)
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 4] = [
    ("generateKeyPair", 3, generate_pair),
    ("generateKeyPairSync", 2, generate_pair_sync),
    ("generateKey", 3, generate_key),
    ("generateKeySync", 2, generate_key_sync),
];

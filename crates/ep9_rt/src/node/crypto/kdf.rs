// Ported for ep9 from Node.js lib/internal/crypto/{pbkdf2,scrypt,hkdf}.js (v24.22.1).

//! `pbkdf2`, `scrypt` and `hkdf`, each with a callback and at once.

use ep9_crypto::digest::Alg;
use ep9_crypto::kdf::{self, ScryptProblem};
use ep9_crypto::wiped::Wiped;
use ep9_vm::{Args, Cx, JsArray, JsResult, Local};

use super::args::{Fail, array_buffer, bytes, bytes_or, coded, int32, no_digest};
use super::calls::read;
use super::checks::{self, old_kind};
use super::data::Data;
use super::jobs::{self, Cost, JobEnd, JobValue, JobWork};
use super::{Item, hash, keys};
use crate::node::buffer;
use crate::node::errors::validate;

/// Runs `work` and gives its bytes as a Buffer: now, or to `callback`.
fn run<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    work: JobWork,
    callback: Option<Local<'s>>,
    name: &str,
    cost: Cost,
) -> JsResult<Local<'s>> {
    if let Some(callback) = callback {
        jobs::begin(cx, data, name, cost, work, finish, &[callback])?;
        return Ok(Local::undefined());
    }
    let out = jobs::now(cx, work())?;
    give(cx, data, out)
}

fn give<'s>(cx: &mut Cx<'s>, data: Data<'s>, out: JobValue) -> JsResult<Local<'s>> {
    let JobValue::Hidden(bytes) = out else {
        return Ok(Local::undefined());
    };
    let k = data.object(cx, Item::Keep)?;
    buffer::new_buffer(cx, k, &bytes)
}

fn finish<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    kept: Local<'s, JsArray>,
    done: JobEnd,
) -> JsResult<()> {
    jobs::to_callback(cx, kept, done, |cx, out| give(cx, data, out))
}

// ---- pbkdf2 ---------------------------------------------------------------------------------------

/// What node says when a derivation gives nothing: also for no bytes at all, and for a function with a length to choose.
const NOTHING: &str = "Deriving bits failed";

/// The work of a PBKDF2.
pub(super) fn pbkdf2_work(
    alg: Alg,
    password: Wiped,
    salt: Vec<u8>,
    rounds: u32,
    len: usize,
) -> JobWork {
    Box::new(move || {
        let mut out = Wiped::new(len);
        match len != 0 && kdf::pbkdf2(alg, &password, &salt, rounds, &mut out) {
            true => Ok(JobValue::Hidden(out)),
            false => Err(Fail::Plain(NOTHING)),
        }
    })
}

/// So much work is done in less time than a thread needs to start it: the rounds of a hash function.
const FEW_ROUNDS: u64 = 64;

fn pbkdf2<'s, const SYNC: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (mut digest, mut callback) = (args.get(4), args.get(5));
    if !SYNC && digest.is_callable() {
        callback = digest;
        digest = Local::undefined();
    }
    let name = checks::string(cx, digest, "digest")?;
    let none = Local::undefined();
    let password = Wiped::from(bytes(cx, args.get(0), "password", none)?);
    let salt = bytes(cx, args.get(1), "salt", none)?;
    let rounds = int32(cx, args.get(2), "iterations", 1.0)?;
    let len = int32(cx, args.get(3), "keylen", 0.0)?;
    if !SYNC {
        checks::function(cx, callback, "callback")?;
    }
    let Some(alg) = hash::lookup(cx, name)? else {
        return Err(no_digest(cx, digest));
    };
    let (rounds, len) = (rounds.unsigned_abs(), len.unsigned_abs() as usize);
    let parts = (len as u64).div_ceil(alg.size().max(1) as u64);
    let is_short = parts.saturating_mul(u64::from(rounds)) <= FEW_ROUNDS;
    let cost = if is_short { Cost::Tiny } else { Cost::Long };
    let work = pbkdf2_work(alg, password, salt, rounds, len);
    let callback = (!SYNC).then_some(callback);
    let v = run(cx, data, work, callback, "PBKDF2REQUEST", cost)?;
    old_kind(cx, nt, v)
}

// ---- scrypt ---------------------------------------------------------------------------------------

/// A count of the options `first` and `second`, which mean the same.
fn cost<'s>(
    cx: &mut Cx<'s>,
    options: Local<'s>,
    [first, second]: [&str; 2],
    usual: u32,
) -> JsResult<u32> {
    let mut n = usual;
    let v = read(cx, options, first)?;
    let has_first = !v.is_undefined();
    if has_first {
        n = checks::uint32(cx, v, first)?;
    }
    let v = read(cx, options, second)?;
    if !v.is_undefined() {
        if has_first {
            let text = format!(
                "Option \"{first}\" cannot be used in combination with option \"{second}\""
            );
            return Err(crate::node::throw_code(
                cx,
                ep9_vm::ErrorKind::TypeError,
                &text,
                "ERR_INCOMPATIBLE_OPTION_PAIR",
            ));
        }
        n = checks::uint32(cx, v, second)?;
    }
    Ok(if n == 0 { usual } else { n })
}

fn scrypt<'s, const SYNC: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    const MEMORY: f64 = 33_554_432.0;
    let data = Data::of(cx, &args)?;
    let (mut options, mut callback) = (args.get(3), args.get(4));
    if !SYNC && callback.is_undefined() {
        callback = options;
        options = Local::undefined();
    }
    let none = Local::undefined();
    let password = Wiped::from(bytes(cx, args.get(0), "password", none)?);
    let salt = bytes(cx, args.get(1), "salt", none)?;
    let len = int32(cx, args.get(2), "keylen", 0.0)?.unsigned_abs() as usize;
    let (mut n, mut r, mut p, mut memory) = (16384, 8, 1, MEMORY);
    if cx.to_boolean(options) {
        n = cost(cx, options, ["N", "cost"], n)?;
        r = cost(cx, options, ["r", "blockSize"], r)?;
        p = cost(cx, options, ["p", "parallelization"], p)?;
        let v = read(cx, options, "maxmem")?;
        if !v.is_undefined() {
            let most = validate::integer(cx, v, "maxmem".into(), (0.0, validate::SAFE.1))?;
            if most != 0.0 {
                memory = most;
            }
        }
    }
    if !SYNC {
        checks::function(cx, callback, "callback")?;
    }
    let memory = memory as u64;
    if let Err(ScryptProblem::Params(text)) = kdf::scrypt_check(n.into(), r, p, memory) {
        return Err(coded(cx, "ERR_CRYPTO_INVALID_SCRYPT_PARAMS", &text));
    }
    let input = (password, salt);
    let work: JobWork = Box::new(move || {
        let (password, salt) = input;
        let mut out = Wiped::new(len);
        let costs = (n.into(), r, p);
        match kdf::scrypt(&password, &salt, costs, memory, &mut out) {
            Ok(()) => Ok(JobValue::Hidden(out)),
            Err(e) => Err(Fail::ossl("Scrypt failed")(e)),
        }
    });
    let callback = (!SYNC).then_some(callback);
    let v = run(cx, data, work, callback, "SCRYPTREQUEST", Cost::Long)?;
    old_kind(cx, nt, v)
}

// ---- hkdf -----------------------------------------------------------------------------------------

pub(super) fn hkdf_work(
    alg: Alg,
    key: keys::Secret,
    salt: Vec<u8>,
    info: Vec<u8>,
    len: usize,
) -> JobWork {
    Box::new(move || {
        let mut out = Wiped::new(len);
        match len != 0 && kdf::hkdf(alg, key.bytes(), &salt, &info, &mut out) {
            true => Ok(JobValue::Hidden(out)),
            false => Err(Fail::Plain(NOTHING)),
        }
    })
}

fn give_hkdf<'s>(cx: &mut Cx<'s>, out: JobValue) -> JsResult<Local<'s>> {
    match out {
        JobValue::Hidden(bytes) => array_buffer(cx, &bytes),
        _ => Ok(Local::undefined()),
    }
}

fn finish_hkdf<'s>(
    cx: &mut Cx<'s>,
    _data: Data<'s>,
    kept: Local<'s, JsArray>,
    done: JobEnd,
) -> JsResult<()> {
    jobs::to_callback(cx, kept, done, give_hkdf)
}

fn hkdf<'s, const SYNC: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    const WANT: [&str; 5] = ["string", "ArrayBuffer", "TypedArray", "DataView", "Buffer"];
    const IKM: [&str; 6] = [
        "string",
        "SecretKeyObject",
        "ArrayBuffer",
        "TypedArray",
        "DataView",
        "Buffer",
    ];
    let data = Data::of(cx, &args)?;
    let (digest, callback, none) = (args.get(0), args.get(5), Local::undefined());
    let name = checks::string(cx, digest, "digest")?;
    let key = match keys::is_key_object(cx, data, args.get(1))? {
        true => keys::secret(cx, data, args.get(1), none)?,
        false => keys::Secret::of(bytes_or(cx, args.get(1), "ikm", none, &IKM)?),
    };
    let salt = bytes_or(cx, args.get(2), "salt", none, &WANT)?;
    let info = bytes_or(cx, args.get(3), "info", none, &WANT)?;
    let len = validate::integer(cx, args.get(4), "length".into(), (0.0, validate::SAFE.1))?;
    if info.len() > 1024 {
        let range = "must not contain more than 1024 bytes";
        let v = Local::number(info.len() as f64);
        return Err(checks::out_of_range(cx, "info", range, v));
    }
    if !SYNC {
        checks::function(cx, callback, "callback")?;
    }
    let Some(alg) = hash::lookup(cx, name)? else {
        return Err(no_digest(cx, digest));
    };
    if len > 255.0 * alg.size() as f64 {
        let text = "Invalid key length";
        return Err(coded(cx, "ERR_CRYPTO_INVALID_KEYLEN", text));
    }
    let work = hkdf_work(alg, key, salt, info, len as usize);
    let v = if SYNC {
        let out = jobs::now(cx, work())?;
        give_hkdf(cx, out)?
    } else {
        jobs::begin(
            cx,
            data,
            "HKDFREQUEST",
            Cost::Tiny,
            work,
            finish_hkdf,
            &[callback],
        )?;
        none
    };
    old_kind(cx, nt, v)
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 6] = [
    ("pbkdf2", 6, pbkdf2::<false>),
    ("pbkdf2Sync", 5, pbkdf2::<true>),
    ("scrypt", 4, scrypt::<false>),
    ("scryptSync", 3, scrypt::<true>),
    ("hkdf", 6, hkdf::<false>),
    ("hkdfSync", 5, hkdf::<true>),
];

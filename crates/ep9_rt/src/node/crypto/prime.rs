// Ported for ep9 from Node.js lib/internal/crypto/random.js and src/crypto/crypto_random.cc (v24.22.1).

//! `generatePrime`, `checkPrime` and their forms that give the result at once.

use ep9_crypto::prime::{self, PrimeProblem};
use ep9_vm::{Args, Cx, JsArray, JsResult, Local};

use super::args::{Fail, array_buffer, bigint_bytes, bytes_bigint, bytes_of, coded, int32, ossl};
use super::calls::read;
use super::checks::{self, old_kind};
use super::data::Data;
use super::jobs::{self, Cost, JobEnd, JobValue, JobWork, item};

/// The bytes of a number: of a BigInt, a buffer or a view.
fn number<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<Vec<u8>> {
    const WANT: [&str; 5] = ["ArrayBuffer", "TypedArray", "Buffer", "DataView", "bigint"];
    if cx.is_bigint(v) {
        return bigint_bytes(cx, v, name);
    }
    match bytes_of(cx, v)? {
        Some(bytes) => Ok(bytes),
        None => Err(checks::invalid_arg_type(cx, name, &WANT, v)),
    }
}

/// A boolean option: false if it is not there.
fn flag<'s>(cx: &mut Cx<'s>, options: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    let v = read(cx, options, name)?;
    Ok(if v.is_undefined() {
        Local::boolean(false)
    } else {
        v
    })
}

/// The result: an ArrayBuffer or a BigInt.
fn give<'s>(cx: &mut Cx<'s>, out: JobValue, is_bigint: bool) -> JsResult<Local<'s>> {
    match out {
        JobValue::Hidden(bytes) if is_bigint => bytes_bigint(cx, &bytes),
        JobValue::Hidden(bytes) => array_buffer(cx, &bytes),
        JobValue::Flag(flag) => Ok(Local::boolean(flag)),
        _ => Ok(Local::undefined()),
    }
}

/// `callback(undefined, result)`: the one place where node has no null.
fn finish<'s>(
    cx: &mut Cx<'s>,
    _data: Data<'s>,
    kept: Local<'s, JsArray>,
    done: JobEnd,
) -> JsResult<()> {
    let none = Local::undefined();
    let (callback, is_bigint) = (item(cx, kept, 0), item(cx, kept, 1));
    match done {
        Ok(out) => {
            let v = give(cx, out, is_bigint.as_bool() == Some(true))?;
            cx.call(callback, none, &[none, v])?;
        }
        Err(fail) => {
            let e = fail.value(cx)?;
            cx.call(callback, none, &[e])?;
        }
    }
    Ok(())
}

fn generate<'s, const SYNC: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let size = int32(cx, args.get(0), "size", 1.0)?;
    let (mut options, mut callback) = (args.get(1), args.get(2));
    if !SYNC {
        if options.is_callable() {
            callback = options;
            options = cx.new_object().into();
        }
        checks::function(cx, callback, "callback")?;
    } else if options.is_undefined() {
        options = cx.new_object().into();
    }
    let options = checks::object(cx, options, "options")?.into();
    let is_safe = flag(cx, options, "safe")?;
    let is_bigint = flag(cx, options, "bigint")?;
    let (add, rem) = (read(cx, options, "add")?, read(cx, options, "rem")?);
    checks::boolean(cx, is_safe, "options.safe")?;
    checks::boolean(cx, is_bigint, "options.bigint")?;
    let mut parts = [None, None];
    for ((to, v), name) in parts
        .iter_mut()
        .zip([add, rem])
        .zip(["options.add", "options.rem"])
    {
        if !v.is_undefined() {
            *to = Some(number(cx, v, name)?);
        }
    }
    let [add, rem] = parts;
    let size = size.unsigned_abs();
    let problem = prime::check_prime_options(size, add.as_deref(), rem.as_deref());
    if let Err(problem) = problem {
        let text = match problem {
            PrimeProblem::AddTooLarge => "invalid options.add",
            PrimeProblem::RemTooLarge => "invalid options.rem",
        };
        return Err(coded(cx, "ERR_OUT_OF_RANGE", text));
    }
    let is_safe = is_safe.as_bool() == Some(true);
    let work: JobWork = Box::new(move || {
        match prime::generate_prime(size, is_safe, add.as_deref(), rem.as_deref()) {
            Some(bytes) => Ok(JobValue::Hidden(bytes)),
            None => Err(Fail::failed("could not generate prime")),
        }
    });
    let v = if SYNC {
        let out = jobs::now(cx, work())?;
        give(cx, out, is_bigint.as_bool() == Some(true))?
    } else {
        let kept = [callback, is_bigint];
        jobs::begin(
            cx,
            data,
            "RANDOMPRIMEREQUEST",
            Cost::Long,
            work,
            finish,
            &kept,
        )?;
        Local::undefined()
    };
    old_kind(cx, nt, v)
}

fn check<'s, const SYNC: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let candidate = number(cx, args.get(0), "candidate")?;
    let (mut options, mut callback) = (args.get(1), args.get(2));
    if !SYNC {
        if options.is_callable() {
            callback = options;
            options = Local::undefined();
        }
        checks::function(cx, callback, "callback")?;
    }
    if options.is_undefined() {
        options = cx.new_object().into();
    }
    let options = checks::object(cx, options, "options")?;
    let v = read(cx, options.into(), "checks")?;
    let count = match v.is_undefined() {
        true => 0,
        false => int32(cx, v, "options.checks", 0.0)?.unsigned_abs(),
    };
    prime::check_length(&candidate).map_err(|e| ossl(cx, &e, "BignumPointer"))?;
    let work: JobWork = Box::new(move || {
        prime::is_prime(&candidate, count)
            .map(JobValue::Flag)
            .ok_or_else(|| Fail::failed("could not check the prime"))
    });
    let v = if SYNC {
        let out = jobs::now(cx, work())?;
        give(cx, out, false)?
    } else {
        let kept = [callback, Local::undefined()];
        jobs::begin(
            cx,
            data,
            "CHECKPRIMEREQUEST",
            Cost::Long,
            work,
            finish,
            &kept,
        )?;
        Local::undefined()
    };
    old_kind(cx, nt, v)
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 4] = [
    ("generatePrime", 3, generate::<false>),
    ("generatePrimeSync", 1, generate::<true>),
    ("checkPrime", 1, check::<false>),
    ("checkPrimeSync", 1, check::<true>),
];

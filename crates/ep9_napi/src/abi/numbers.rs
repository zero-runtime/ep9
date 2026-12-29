//! Numbers, booleans, BigInts, dates, `undefined`, `null`.

use ep9_vm::{IntrinsicId, Local, ObjectClass};

use crate::call::{basic_st, js, plain, plain_st};
use crate::env;
use crate::fail::ensure;
use crate::types::{EnvPtr, In, Out, Status, Value};

/// The handles that every handle stack has at its start (`Cx::handle_top`).
const UNDEFINED: u32 = 0;
const NULL: u32 = 1;
const TRUE: u32 = 2;
const FALSE: u32 = 3;

#[inline(always)]
fn fixed(env: EnvPtr, result: Out<Value>, i: u32) -> Status {
    if let Some((st, e)) = env::current_env_fast::<'static>(env)
        && let Some(place) = result.get()
    {
        e.last_error.set(Status::OK);
        place.set(st.address(i));
        return Status::OK;
    }
    fixed_slow(env, result, i)
}

#[cold]
#[inline(never)]
fn fixed_slow(env: EnvPtr, result: Out<Value>, i: u32) -> Status {
    basic_st(env, |st, _| {
        result.need()?.set(st.address(i));
        Ok(())
    })
}

#[inline(always)]
fn number(env: EnvPtr, v: f64, result: Out<Value>) -> Status {
    if let Some((st, e, cx)) = env::current_fast::<'static>(env)
        && let Some(place) = result.get()
        && let Some(h) = st.handle_fast(cx, Local::number(v))
    {
        e.last_error.set(Status::OK);
        place.set(h);
        return Status::OK;
    }
    create_number_slow(env, v, result)
}

#[cold]
#[inline(never)]
fn create_number_slow(env: EnvPtr, v: f64, result: Out<Value>) -> Status {
    plain_st(env, |cx, st, _| {
        let place = result.need()?;
        place.set(st.handle(cx, Local::number(v))?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_undefined(env: EnvPtr, result: Out<Value>) -> Status {
    fixed(env, result, UNDEFINED)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_null(env: EnvPtr, result: Out<Value>) -> Status {
    fixed(env, result, NULL)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_boolean(env: EnvPtr, value: bool, result: Out<Value>) -> Status {
    fixed(env, result, if value { TRUE } else { FALSE })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_double(env: EnvPtr, value: f64, result: Out<Value>) -> Status {
    number(env, value, result)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_int32(env: EnvPtr, value: i32, result: Out<Value>) -> Status {
    if let Some((st, e, cx)) = env::current_fast::<'static>(env)
        && let Some(place) = result.get()
        && let Some(h) = st.handle_fast(cx, Local::int32(value))
    {
        e.last_error.set(Status::OK);
        place.set(h);
        return Status::OK;
    }
    create_int32_slow(env, value, result)
}

#[cold]
#[inline(never)]
fn create_int32_slow(env: EnvPtr, value: i32, result: Out<Value>) -> Status {
    plain_st(env, |cx, st, _| {
        let place = result.need()?;
        place.set(st.handle(cx, Local::int32(value))?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_uint32(env: EnvPtr, value: u32, result: Out<Value>) -> Status {
    number(env, f64::from(value), result)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_int64(env: EnvPtr, value: i64, result: Out<Value>) -> Status {
    // As node: above 2^53 the nearest double.
    number(env, value as f64, result)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_double(
    env: EnvPtr,
    value: Value,
    result: Out<f64>,
) -> Status {
    if let Some((st, e, cx)) = env::current_fast::<'static>(env)
        && let Some(v) = st.value_fast(cx, value)
        && let Some(place) = result.get()
        && let Some(n) = v.as_number()
    {
        e.last_error.set(Status::OK);
        place.set(n);
        return Status::OK;
    }
    get_value_double_slow(env, value, result)
}

#[cold]
#[inline(never)]
fn get_value_double_slow(env: EnvPtr, value: Value, result: Out<f64>) -> Status {
    plain_st(env, |cx, st, _| {
        let v = st.value(cx, value)?;
        let place = result.need()?;
        let n = v.as_number().ok_or(Status::NUMBER_EXPECTED)?;
        place.set(n);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_int32(
    env: EnvPtr,
    value: Value,
    result: Out<i32>,
) -> Status {
    if let Some((st, e, cx)) = env::current_fast::<'static>(env)
        && let Some(v) = st.value_fast(cx, value)
        && let Some(place) = result.get()
        && let Some(i) = v.as_int32()
    {
        e.last_error.set(Status::OK);
        place.set(i);
        return Status::OK;
    }
    get_value_int32_slow(env, value, result)
}

#[cold]
#[inline(never)]
fn get_value_int32_slow(env: EnvPtr, value: Value, result: Out<i32>) -> Status {
    plain_st(env, |cx, st, _| {
        let v = st.value(cx, value)?;
        let place = result.need()?;
        ensure(v.is_number(), Status::NUMBER_EXPECTED)?;
        // ToInt32 of a number runs no JS.
        place.set(cx.to_int32(v)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_uint32(
    env: EnvPtr,
    value: Value,
    result: Out<u32>,
) -> Status {
    if let Some((st, e, cx)) = env::current_fast::<'static>(env)
        && let Some(v) = st.value_fast(cx, value)
        && let Some(place) = result.get()
        && let Some(i) = v.as_int32()
    {
        e.last_error.set(Status::OK);
        place.set(i.cast_unsigned());
        return Status::OK;
    }
    get_value_uint32_slow(env, value, result)
}

#[cold]
#[inline(never)]
fn get_value_uint32_slow(env: EnvPtr, value: Value, result: Out<u32>) -> Status {
    plain_st(env, |cx, st, _| {
        let v = st.value(cx, value)?;
        let place = result.need()?;
        ensure(v.is_number(), Status::NUMBER_EXPECTED)?;
        place.set(cx.to_uint32(v)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_int64(
    env: EnvPtr,
    value: Value,
    result: Out<i64>,
) -> Status {
    // IntegerValue of V8: the cut part, at most the range of an int64; NaN and the infinities give 0.
    if let Some((st, e, cx)) = env::current_fast::<'static>(env)
        && let Some(v) = st.value_fast(cx, value)
        && let Some(place) = result.get()
        && let Some(n) = v.as_number()
    {
        e.last_error.set(Status::OK);
        place.set(if n.is_finite() { n as i64 } else { 0 });
        return Status::OK;
    }
    get_value_int64_slow(env, value, result)
}

#[cold]
#[inline(never)]
fn get_value_int64_slow(env: EnvPtr, value: Value, result: Out<i64>) -> Status {
    plain_st(env, |cx, st, _| {
        let v = st.value(cx, value)?;
        let place = result.need()?;
        let n = v.as_number().ok_or(Status::NUMBER_EXPECTED)?;
        place.set(if n.is_finite() { n as i64 } else { 0 });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_bool(
    env: EnvPtr,
    value: Value,
    result: Out<bool>,
) -> Status {
    if let Some((st, e, cx)) = env::current_fast::<'static>(env)
        && let Some(v) = st.value_fast(cx, value)
        && let Some(place) = result.get()
        && let Some(b) = v.as_bool()
    {
        e.last_error.set(Status::OK);
        place.set(b);
        return Status::OK;
    }
    get_value_bool_slow(env, value, result)
}

#[cold]
#[inline(never)]
fn get_value_bool_slow(env: EnvPtr, value: Value, result: Out<bool>) -> Status {
    plain_st(env, |cx, st, _| {
        let v = st.value(cx, value)?;
        let place = result.need()?;
        place.set(v.as_bool().ok_or(Status::BOOLEAN_EXPECTED)?);
        Ok(())
    })
}

// ---- BigInt -------------------------------------------------------------------------------------

/// The words of the largest BigInt.
const MAX_WORDS: usize = 1 << 24;

fn bigint(env: EnvPtr, v: i128, result: Out<Value>) -> Status {
    plain(env, |cx, env| {
        result.need()?;
        let v = cx.bigint_from_i128(v)?;
        env.give(cx, result, v)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_bigint_int64(
    env: EnvPtr,
    value: i64,
    result: Out<Value>,
) -> Status {
    bigint(env, value.into(), result)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_bigint_uint64(
    env: EnvPtr,
    value: u64,
    result: Out<Value>,
) -> Status {
    bigint(env, value.into(), result)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_bigint_words(
    env: EnvPtr,
    sign_bit: i32,
    word_count: usize,
    words: In<u64>,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        ensure(!words.is_null(), Status::INVALID_ARG)?;
        result.need()?;
        ensure(word_count <= i32::MAX as usize, Status::INVALID_ARG)?;
        if word_count > MAX_WORDS {
            // (before a word is read)
            return Err(cx.throw_range_error("Maximum BigInt size exceeded").into());
        }
        let v = cx.bigint_from_words(sign_bit != 0, words.slice(word_count)?)?;
        env.give(cx, result, v)
    })
}

/// The lowest 64 bits of the BigInt `value`, and whether they are all of it.
fn read_bigint<T>(
    env: EnvPtr,
    value: Value,
    result: Out<T>,
    lossless: Out<bool>,
    of: impl FnOnce(u64, bool, bool) -> (T, bool),
) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, value)?;
        let (place, whole) = (result.need()?, lossless.need()?);
        ensure(cx.is_bigint(v), Status::BIGINT_EXPECTED)?;
        let mut low = [0];
        let (negative, count) = cx.bigint_words(v, &mut low);
        let bits = match negative {
            true => low[0].wrapping_neg(),
            false => low[0],
        };
        let (n, fits) = of(bits, negative, count <= 1);
        place.set(n);
        whole.set(fits);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_bigint_int64(
    env: EnvPtr,
    value: Value,
    result: Out<i64>,
    lossless: Out<bool>,
) -> Status {
    read_bigint(env, value, result, lossless, |bits, negative, one| {
        let n = bits.cast_signed();
        (n, one && (n == 0 || (n < 0) == negative))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_bigint_uint64(
    env: EnvPtr,
    value: Value,
    result: Out<u64>,
    lossless: Out<bool>,
) -> Status {
    read_bigint(env, value, result, lossless, |bits, negative, one| {
        (bits, one && !negative)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_bigint_words(
    env: EnvPtr,
    value: Value,
    sign_bit: Out<i32>,
    word_count: Out<usize>,
    words: Out<u64>,
) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, value)?;
        let count = word_count.need()?;
        ensure(cx.is_bigint(v), Status::BIGINT_EXPECTED)?;
        if sign_bit.is_null() && words.is_null() {
            count.set(cx.bigint_words(v, &mut []).1);
            return Ok(());
        }
        let (sign, words) = (sign_bit.need()?, words.need()?);
        // SAFETY: the contract of the C API: `words` has room for `*word_count` words (no BigInt has more than
        // MAX_WORDS).
        let out = unsafe { words.slice(count.read().min(MAX_WORDS)) };
        let (negative, all) = cx.bigint_words(v, out);
        sign.set(negative.into());
        count.set(all);
        Ok(())
    })
}

// ---- Date ---------------------------------------------------------------------------------------

/// The largest time of a Date, in milliseconds.
const MAX_TIME: f64 = 8.64e15;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_date(env: EnvPtr, time: f64, result: Out<Value>) -> Status {
    js(env, |cx, env| {
        result.need()?;
        // TimeClip
        let time = match time.abs() <= MAX_TIME {
            true => time.trunc() + 0.0,
            false => f64::NAN,
        };
        let proto = cx.intrinsic(IntrinsicId::DatePrototype);
        let d = cx.new_object_with_slots(proto, ObjectClass::Date, 1);
        cx.set_slot(d, ObjectClass::Date, 0, Local::number(time))?;
        env.give(cx, result, d)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_date(env: EnvPtr, value: Value, is_date: Out<bool>) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, value)?;
        let place = is_date.need()?;
        place.set(cx.object_class(v) == Some(ObjectClass::Date));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_date_value(
    env: EnvPtr,
    value: Value,
    result: Out<f64>,
) -> Status {
    js(env, |cx, env| {
        let v = env.value(cx, value)?;
        let place = result.need()?;
        let slots = cx.slots(v, ObjectClass::Date);
        let slots = slots.ok_or(Status::DATE_EXPECTED)?;
        place.set(slots.get(0).as_number().unwrap_or(f64::NAN));
        Ok(())
    })
}

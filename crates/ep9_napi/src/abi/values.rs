//! What a value is, and the conversions of JS.

use ep9_vm::{Local, ObjectClass};

use crate::call::{js, plain};
use crate::types::{EnvPtr, Out, Status, Value};

/// `napi_valuetype`.
mod kind {
    pub const UNDEFINED: i32 = 0;
    pub const NULL: i32 = 1;
    pub const BOOLEAN: i32 = 2;
    pub const NUMBER: i32 = 3;
    pub const STRING: i32 = 4;
    pub const SYMBOL: i32 = 5;
    pub const OBJECT: i32 = 6;
    pub const FUNCTION: i32 = 7;
    pub const EXTERNAL: i32 = 8;
    pub const BIGINT: i32 = 9;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_typeof(env: EnvPtr, value: Value, result: Out<i32>) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, value)?;
        let place = result.need()?;
        place.set(if v.is_number() {
            kind::NUMBER
        } else if v.is_string() {
            kind::STRING
        } else if v.is_callable() {
            kind::FUNCTION
        } else if v.is_object() {
            match cx.object_class(v) {
                Some(ObjectClass::External) => kind::EXTERNAL,
                _ => kind::OBJECT,
            }
        } else if v.is_bool() {
            kind::BOOLEAN
        } else if v.is_undefined() {
            kind::UNDEFINED
        } else if v.is_symbol() {
            kind::SYMBOL
        } else if v.is_null() {
            kind::NULL
        } else if cx.is_bigint(v) {
            kind::BIGINT
        } else {
            return Err(Status::INVALID_ARG.into());
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_coerce_to_bool(
    env: EnvPtr,
    value: Value,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        let v = env.value(cx, value)?;
        let b = cx.to_boolean(v);
        env.give(cx, result, Local::boolean(b))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_coerce_to_number(
    env: EnvPtr,
    value: Value,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        let v = env.value(cx, value)?;
        result.need()?;
        let n = cx
            .to_number(v)
            .map_err(crate::fail::Fail::threw(Status::NUMBER_EXPECTED))?;
        env.give(cx, result, Local::number(n))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_coerce_to_object(
    env: EnvPtr,
    value: Value,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        env.value(cx, value)?;
        result.need()?;
        let o = env.object(cx, value)?;
        env.give(cx, result, o)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_coerce_to_string(
    env: EnvPtr,
    value: Value,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        let v = env.value(cx, value)?;
        result.need()?;
        let s = cx
            .to_string(v)
            .map_err(crate::fail::Fail::threw(Status::STRING_EXPECTED))?;
        env.give(cx, result, s)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_strict_equals(
    env: EnvPtr,
    lhs: Value,
    rhs: Value,
    result: Out<bool>,
) -> Status {
    js(env, |cx, env| {
        let (a, b) = (env.value(cx, lhs)?, env.value(cx, rhs)?);
        result.need()?.set(cx.is_strictly_equal(a, b));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_instanceof(
    env: EnvPtr,
    object: Value,
    constructor: Value,
    result: Out<bool>,
) -> Status {
    js(env, |cx, env| {
        let v = env.value(cx, object)?;
        let place = result.need()?;
        place.set(false);
        let target = env.object(cx, constructor)?;
        if !cx.is_callable(target) {
            let e = super::errors::coded_type_error(
                cx,
                "ERR_NAPI_CONS_FUNCTION",
                "Constructor must be a function",
            )?;
            env.set_pending(cx, e);
            return Err(Status::FUNCTION_EXPECTED.into());
        }
        let is = cx
            .instance_of(v, target)
            .map_err(crate::fail::Fail::threw(Status::GENERIC_FAILURE))?;
        place.set(is);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_array(env: EnvPtr, value: Value, result: Out<bool>) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, value)?;
        result.need()?.set(cx.is_array(v));
        Ok(())
    })
}

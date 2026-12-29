//! Errors and exceptions.

use core::ffi::c_char;

use ep9_vm::{Cx, IntrinsicId, JsObject, JsString, Local};

use crate::call::{basic, js, plain};
use crate::env::Env;
use crate::fail::{Fail, Res, ensure};
use crate::types::{AUTO_LENGTH, EnvPtr, ErrorInfo, In, Out, Status, Value};

/// The 4 kinds of errors that the C API makes.
#[derive(Clone, Copy)]
enum Kind {
    Error,
    Type,
    Range,
    Syntax,
}

/// `v8::Exception::Error(message)` and the like.
fn new_error<'s>(cx: &mut Cx<'s>, kind: Kind, message: Local<'s, JsString>) -> Local<'s, JsObject> {
    let proto = cx.intrinsic(match kind {
        Kind::Error => IntrinsicId::ErrorPrototype,
        Kind::Type => IntrinsicId::TypeErrorPrototype,
        Kind::Range => IntrinsicId::RangeErrorPrototype,
        Kind::Syntax => IntrinsicId::SyntaxErrorPrototype,
    });
    cx.new_error_object(proto, Some(message))
}

/// `set_error_code` of node: the own property `code`.
fn set_code<'s>(cx: &mut Cx<'s>, error: Local<'s, JsObject>, code: Local<'s>) -> Res {
    cx.set(error, "code", code, false)
        .map_err(Fail::threw(Status::GENERIC_FAILURE))?;
    Ok(())
}

/// A new TypeError or RangeError with a `code`, for the checks of ep9 itself.
pub(super) fn coded_error<'s>(cx: &mut Cx<'s>, code: &str, text: &str) -> Res<Local<'s>> {
    coded(cx, Kind::Error, code, text)
}

pub(super) fn coded_type_error<'s>(cx: &mut Cx<'s>, code: &str, text: &str) -> Res<Local<'s>> {
    coded(cx, Kind::Type, code, text)
}

pub(super) fn coded_range_error<'s>(cx: &mut Cx<'s>, code: &str, text: &str) -> Res<Local<'s>> {
    coded(cx, Kind::Range, code, text)
}

fn coded<'s>(cx: &mut Cx<'s>, kind: Kind, code: &str, text: &str) -> Res<Local<'s>> {
    let (code, text) = (cx.new_string(code)?, cx.new_string(text)?);
    let e = new_error(cx, kind, text);
    set_code(cx, e, code.into())?;
    Ok(e.into())
}

fn create(env: EnvPtr, kind: Kind, code: Value, msg: Value, result: Out<Value>) -> Status {
    plain(env, |cx, env| {
        let msg = env.value(cx, msg)?;
        result.need()?;
        let msg = msg.as_string().ok_or(Status::STRING_EXPECTED)?;
        let error = new_error(cx, kind, msg);
        if !code.is_null() {
            let code = env.value(cx, code)?;
            ensure(code.is_string(), Status::STRING_EXPECTED)?;
            set_code(cx, error, code)?;
        }
        env.give(cx, result, error)
    })
}

/// A new string of the C text `text`, which must not be NULL.
fn c_text<'s>(cx: &mut Cx<'s>, text: &In<u8>) -> Res<Local<'s, JsString>> {
    let bytes = text.text(AUTO_LENGTH)?;
    super::strings::from_utf8(cx, bytes)
}

fn throw(env: EnvPtr, kind: Kind, code: In<u8>, msg: In<u8>) -> Status {
    js(env, |cx, env| {
        let text = c_text(cx, &msg)?;
        let error = new_error(cx, kind, text);
        if !code.is_null() {
            let code = c_text(cx, &code)?;
            set_code(cx, error, code.into())?;
        }
        env.set_pending(cx, error.into());
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_last_error_info(
    env: EnvPtr,
    result: Out<*const ErrorInfo>,
) -> Status {
    let Some((_, e)) = crate::env::current_env(env) else {
        return Status::INVALID_ARG;
    };
    // The one function that keeps the last error, also when it fails itself.
    match result.need() {
        Ok(place) => {
            place.set(Env::error_info(e));
            Status::OK
        }
        Err(_) => basic(env, |_| Err(Fail::ARG)),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_throw(env: EnvPtr, error: Value) -> Status {
    js(env, |cx, env| {
        let error = env.value(cx, error)?;
        env.set_pending(cx, error);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_throw_error(env: EnvPtr, code: In<u8>, msg: In<u8>) -> Status {
    throw(env, Kind::Error, code, msg)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_throw_type_error(env: EnvPtr, code: In<u8>, msg: In<u8>) -> Status {
    throw(env, Kind::Type, code, msg)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_throw_range_error(env: EnvPtr, code: In<u8>, msg: In<u8>) -> Status {
    throw(env, Kind::Range, code, msg)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_throw_syntax_error(
    env: EnvPtr,
    code: In<u8>,
    msg: In<u8>,
) -> Status {
    throw(env, Kind::Syntax, code, msg)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_error(
    env: EnvPtr,
    code: Value,
    msg: Value,
    result: Out<Value>,
) -> Status {
    create(env, Kind::Error, code, msg, result)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_type_error(
    env: EnvPtr,
    code: Value,
    msg: Value,
    result: Out<Value>,
) -> Status {
    create(env, Kind::Type, code, msg, result)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_range_error(
    env: EnvPtr,
    code: Value,
    msg: Value,
    result: Out<Value>,
) -> Status {
    create(env, Kind::Range, code, msg, result)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_syntax_error(
    env: EnvPtr,
    code: Value,
    msg: Value,
    result: Out<Value>,
) -> Status {
    create(env, Kind::Syntax, code, msg, result)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_error(env: EnvPtr, value: Value, result: Out<bool>) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, value)?;
        result.need()?.set(cx.is_error(v));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_exception_pending(env: EnvPtr, result: Out<bool>) -> Status {
    basic(env, |env| {
        result.need()?.set(env.pending.get().is_some());
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_and_clear_last_exception(
    env: EnvPtr,
    result: Out<Value>,
) -> Status {
    plain(env, |cx, env| {
        result.need()?;
        let e = env.take_pending(cx).unwrap_or(Local::undefined());
        env.give(cx, result, e)
    })
}

/// Ends the process with the text of the addon, as node: exit by abort.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_fatal_error(
    location: In<c_char>,
    location_len: usize,
    message: In<c_char>,
    message_len: usize,
) -> ! {
    let text = |p: In<c_char>, len: usize| {
        // The same bytes with another sign.
        let p: In<u8> = p.cast();
        String::from_utf8_lossy(p.text(len).unwrap_or(&[])).into_owned()
    };
    let (location, message) = (text(location, location_len), text(message, message_len));
    // node: `FATAL ERROR: <location> <message>`, or without a location.
    match location.is_empty() {
        true => eprintln!("FATAL ERROR: {message}"),
        false => eprintln!("FATAL ERROR: {location} {message}"),
    }
    crate::call::abort()
}

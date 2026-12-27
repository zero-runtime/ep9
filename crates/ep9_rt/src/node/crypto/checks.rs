//! The errors and the argument checks of node for `node:crypto` and the modules of `net_names.rs`, on the
//! table of codes and messages of `node/errors/`.

use ep9_vm::{Cx, ErrorKind, IntrinsicId, JsObject, JsResult, Local, Throw};

use crate::node::errors::{self, Code, Word};
use crate::node::throw_code;

/// `ERR_INVALID_ARG_TYPE`: the argument (or the property, with a dot) `name` must be one of `want`.
pub(in crate::node) fn invalid_arg_type<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    want: &[&str],
    v: Local<'s>,
) -> Throw {
    let want: Vec<Word<'_>> = want.iter().map(|&w| w.into()).collect::<Vec<Word<'_>>>();
    errors::invalid_arg_type(cx, &name.into(), &want, v)
}

/// `ERR_INVALID_ARG_VALUE`, with the reason "is invalid" for `None`.
pub(super) fn invalid_arg_value<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    v: Local<'s>,
    reason: Option<&str>,
) -> Throw {
    let reason = reason.unwrap_or("is invalid");
    errors::invalid_arg_value(cx, &name.into(), v, &reason.into())
}

/// `ERR_OUT_OF_RANGE`: the value `name` must be `range`.
pub(super) fn out_of_range<'s>(cx: &mut Cx<'s>, name: &str, range: &str, v: Local<'s>) -> Throw {
    errors::out_of_range(cx, &name.into(), range, v)
}

/// The error of `code`, whose text has no argument.
pub(super) fn error_of<'s>(cx: &mut Cx<'s>, code: Code) -> JsResult<Local<'s>> {
    let message = cx.new_string(code.text())?;
    Ok(errors::new_error(cx, code, message)?.into())
}

/// The error of a function of `node:crypto` that ep9 has no body for.
pub(super) fn not_built(cx: &mut Cx<'_>, what: &str) -> Throw {
    let text = format!("ep9_rt has no body for {what} yet");
    throw_code(cx, ErrorKind::Error, &text, "ERR_METHOD_NOT_IMPLEMENTED")
}

// ---- lib/internal/validators.js ------------------------------------------------------------------

/// `validateString`, with the string.
pub(super) fn string<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: &str,
) -> JsResult<Local<'s, ep9_vm::JsString>> {
    match v.as_string() {
        Some(s) => Ok(s),
        None => Err(invalid_arg_type(cx, name, &["string"], v)),
    }
}

/// `validateNumber`, with the number.
pub(super) fn number<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<f64> {
    match v.as_number() {
        Some(n) => Ok(n),
        None => Err(invalid_arg_type(cx, name, &["number"], v)),
    }
}

/// `validateUint32`, with the number.
pub(super) fn uint32<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<u32> {
    let n = number(cx, v, name)?;
    if n.trunc() != n || n.is_infinite() {
        return Err(out_of_range(cx, name, "an integer", v));
    }
    if !(0.0..=4_294_967_295.0).contains(&n) {
        return Err(out_of_range(cx, name, ">= 0 && <= 4294967295", v));
    }
    Ok(n as u32)
}

/// `validateFunction`.
pub(super) fn function<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    match v.is_callable() {
        true => Ok(()),
        false => Err(invalid_arg_type(cx, name, &["Function"], v)),
    }
}

/// `validateObject` with no option: no null, no Array, no function.
pub(super) fn object<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: &str,
) -> JsResult<Local<'s, JsObject>> {
    if let Some(o) = v.as_object()
        && !v.is_callable()
        && !cx.is_array_or_throw(v)?
    {
        return Ok(o);
    }
    Err(invalid_arg_type(cx, name, &["Object"], v))
}

/// `validateBoolean`.
pub(super) fn boolean<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    match v.is_bool() {
        true => Ok(()),
        false => Err(invalid_arg_type(cx, name, &["boolean"], v)),
    }
}

// ---- functions of the old kind -------------------------------------------------------------------

/// The result `v` of a function of the old kind: called with `new`, one that gives no object makes an
/// empty one of its `prototype` (sec-ecmascript-function-objects-construct-argumentslist-newtarget).
#[inline]
pub(in crate::node) fn old_kind<'s>(
    cx: &mut Cx<'s>,
    new_target: Local<'s>,
    v: Local<'s>,
) -> JsResult<Local<'s>> {
    match new_target.as_object() {
        Some(target) if !v.is_object() => {
            let o = cx.ordinary_create_from_constructor(target, IntrinsicId::ObjectPrototype)?;
            Ok(o.into())
        }
        _ => Ok(v),
    }
}

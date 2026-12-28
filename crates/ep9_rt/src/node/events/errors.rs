//! The errors, the checks and the warning of `node:events`, on the table of codes of [`crate::node::errors`]. The
//! number, integer, object and signal checks, `AbortError` and `ERR_UNHANDLED_ERROR` are those of its record
//! ([`super::super::event_target::ERRORS`]). The checks that pass touch no JS.

use ep9_vm::{Cx, ErrorKind, IntrinsicId, JsObject, JsResult, Local, Throw};

use super::data::{Data, Item};
use super::emitter::{invoke, read};
use crate::node::errors::{Word, invalid_arg_type};
use crate::node::{event_target, get};

/// The exports of the module `name`.
pub(super) fn module<'s>(cx: &mut Cx<'s>, d: Data<'s>, name: &str) -> JsResult<Local<'s>> {
    let k = d.object(cx, Item::Keep)?;
    get(cx, k, name)
}

/// The record of the codes and validators.
fn record<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
    module(cx, d, event_target::ERRORS)
}

fn new_coded<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    code: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    let record = record(cx, d)?;
    let codes = read(cx, record, "codes")?;
    let class = cx.get_v(codes, code)?;
    cx.construct(class, args, class)
}

fn thrown<'s>(cx: &mut Cx<'s>, e: JsResult<impl Into<Local<'s>>>) -> Throw {
    match e {
        Ok(e) => cx.throw(e.into()),
        Err(t) => t,
    }
}

/// `ERR_INVALID_ARG_TYPE(name, expected, actual)`.
#[cold]
#[inline(never)]
pub(super) fn arg_type<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    expected: &[&str],
    actual: Local<'s>,
) -> Throw {
    let expected: Vec<Word<'_>> = expected.iter().map(|&one| one.into()).collect();
    invalid_arg_type(cx, &name.into(), &expected, actual)
}

/// The validator `check` of the record with `args`: for a value that the short test here does not take.
#[cold]
#[inline(never)]
fn validate<'s>(cx: &mut Cx<'s>, d: Data<'s>, check: &str, args: &[Local<'s>]) -> JsResult<()> {
    let record = record(cx, d)?;
    let key = cx.key(check);
    invoke(cx, record, key, check, args).map(|_| ())
}

/// node's `validateNumber(n, name, 0)`.
#[inline(always)]
pub(super) fn check_count<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    n: Local<'s>,
    name: &str,
) -> JsResult<()> {
    if n.as_number().is_some_and(|n| n >= 0.0) {
        return Ok(());
    }
    let name = cx.new_string(name)?.into();
    validate(cx, d, "validateNumber", &[n, name, Local::int32(0)])
}

/// node's `validateInteger(n, name, 1)`.
pub(super) fn check_mark<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    n: Local<'s>,
    name: &str,
) -> JsResult<()> {
    let whole = |n: f64| n.trunc() == n && (1.0..=9_007_199_254_740_991.0).contains(&n);
    if n.as_number().is_some_and(whole) {
        return Ok(());
    }
    let name = cx.new_string(name)?.into();
    validate(cx, d, "validateInteger", &[n, name, Local::int32(1)])
}

/// node's `validateObject(v, name)`.
pub(super) fn check_object<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    v: Local<'s>,
    name: &str,
) -> JsResult<()> {
    let name = cx.new_string(name)?.into();
    validate(cx, d, "validateObject", &[v, name])
}

/// node's `validateAbortSignal(v, name)`: undefined is no error.
pub(super) fn check_signal<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    v: Local<'s>,
    name: &str,
) -> JsResult<()> {
    if v.is_undefined() {
        return Ok(());
    }
    let name = cx.new_string(name)?.into();
    validate(cx, d, "validateAbortSignal", &[v, name])
}

/// `new AbortError(undefined, { cause })`.
pub(super) fn abort_error<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    cause: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = record(cx, d)?;
    let class = read(cx, record, "AbortError")?;
    let options = cx.new_object();
    cx.create_data_property_or_throw(options, "cause", cause)?;
    let args = [Local::undefined(), options.into()];
    Ok(cx.construct(class, &args, class)?.into())
}

/// node's `validateBoolean`.
pub(super) fn check_boolean<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    if v.is_bool() {
        return Ok(());
    }
    Err(arg_type(cx, name, &["boolean"], v))
}

/// The option `captureRejections` of `init`: `None` when it is not a true value.
#[inline(never)]
pub(super) fn capture_option<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    opts: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let key = d.key(cx, Item::KeyCapture)?;
    let on = cx.get_v(opts, key)?;
    if !cx.to_boolean(on) {
        return Ok(None);
    }
    // (node reads the option at each use)
    let on = cx.get_v(opts, key)?;
    check_boolean(cx, on, "options.captureRejections")?;
    let on = cx.get_v(opts, key)?;
    let on = cx.to_boolean(on);
    Ok(Some(Local::boolean(on)))
}

/// `v instanceof Error`.
pub(super) fn is_error<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    let error = cx.intrinsic(IntrinsicId::Error);
    cx.instance_of(v, error)
}

/// node's `getUnhandledErrorException` for the first argument of `emit('error')`.
pub(super) fn unhandled<'s>(cx: &mut Cx<'s>, d: Data<'s>, er: Local<'s>) -> Throw {
    let e = (|| {
        if is_error(cx, er)? {
            return Ok(er);
        }
        let e = new_coded(cx, d, "ERR_UNHANDLED_ERROR", &[er])?;
        cx.put(e, "context", er)?;
        Ok(e.into())
    })();
    thrown(cx, e)
}

/// The TypeError of `Reflect.apply` for a listener that is no function (a program wrote the list).
#[cold]
pub(super) fn not_applicable<'s>(cx: &mut Cx<'s>, f: Local<'s>) -> Throw {
    let what = match cx.type_of(f) {
        _ if f.is_null() => "null".to_owned(),
        "object" => "an object".to_owned(),
        ty => format!("a {ty}"),
    };
    let shown = cx.shown(f);
    cx.throw_error(
        ErrorKind::TypeError,
        &format!(
            "Function.prototype.apply was called on {shown}, which is {what} and not a function"
        ),
    )
}

/// node's `warnMaxListenersExceeded`: a `MaxListenersExceededWarning` through `process.emitWarning`.
#[cold]
#[inline(never)]
pub(super) fn warn_leak<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    target: Local<'s>,
    ty: Local<'s>,
    handlers: Local<'s>,
    max: Local<'s>,
) -> JsResult<()> {
    let count = read(cx, handlers, "length")?;
    let shown_count = cx.to_rust_string(count)?;
    // (`String(type)`: a symbol has a text too)
    let shown_type = match ty.as_symbol() {
        Some(symbol) => cx.descriptive_string(symbol)?,
        None => cx.to_string(ty)?,
    };
    let record = record(cx, d)?;
    let key = cx.key("inspectShallow");
    let shown_target = invoke(cx, record, key, "inspectShallow", &[target])?;
    let shown_target = cx.to_string(shown_target)?;
    let shown_max = cx.to_string(max)?;
    let start = format!("Possible EventEmitter memory leak detected. {shown_count} ");
    let parts = [
        cx.new_string(&start)?,
        shown_type,
        cx.new_string(" listeners added to ")?,
        shown_target,
        cx.new_string(". MaxListeners is ")?,
        shown_max,
        cx.new_string(". Use emitter.setMaxListeners() to increase limit")?,
    ];
    let message = cx.concat_all(&parts)?;
    let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    let w = cx.new_error_object(proto, Some(message));
    let name = cx.new_string("MaxListenersExceededWarning")?;
    cx.put(w, "name", name)?;
    cx.put(w, "emitter", target)?;
    cx.put(w, "type", ty)?;
    let count = read(cx, handlers, "length")?;
    cx.put(w, "count", count)?;
    let process = module(cx, d, "node:process")?;
    let key = cx.key("emitWarning");
    invoke(cx, process, key, "process.emitWarning", &[w.into()])?;
    Ok(())
}

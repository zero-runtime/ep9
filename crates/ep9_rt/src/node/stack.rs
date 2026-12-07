//! The V8 stack API shim of ep9rt (map M4 W16, piece S1 SHIM; owner call OC-W10): the
//! properties `Error.captureStackTrace`, `Error.prepareStackTrace` and `Error.stackTraceLimit`,
//! made from the stack text of the VM (form H). Piece R1 (NODE-STACK, on the frame walk of HH-12)
//! replaces this file and `lib/stack.js`.
//!
//! ```text
//!  bootstrap (main realm; a node:vm context: no prepareStackTrace, as node)
//!    %Error%.captureStackTrace   host fn, data = a null-prototype record R of the realm
//!    %Error%.prepareStackTrace   host fn ErrorPrepareStackTrace (node's default), data = R
//!    %Error%.stackTraceLimit     10 (V8's data property: writable, enumerable, configurable)
//!  Error.captureStackTrace(obj, fn)
//!    obj not an object, or a Proxy ─► TypeError "invalid_argument" (V8's text)
//!    obj not extensible            ─► TypeError (V8's text)
//!    a new error made here         ─► its stack text starts at the JS caller (host frames have
//!                                     no line), up to the VM's 10 frames; its head is `Error`
//!                                     (its prototype: a new empty object with no prototype)
//!    own accessor obj.stack        ─► the realm's pair R.get, R.set (host functions; not
//!                                     enumerable, configurable)
//!    R.shim, or lib/stack.js run now in this realm ─► shim.capture(obj, fn, text)
//!  first read of obj.stack ─► R.get ─► shim.get: head + frames, or
//!                             Error.prepareStackTrace(obj, CallSite[]); kept
//! ```
//!
//! Realms: a host function runs in its own realm (H20 R5), so the record, the shim, its
//! functions, the CallSite objects and the error made here all belong to the realm of the
//! `Error` that holds the function. A node:vm context gets its own set (`vm.rs` calls
//! [`install`] in the new realm); no function of the main realm is reachable from it, unless
//! main code calls the main `Error.captureStackTrace` on a context object (that object gets the
//! main pair; node gives it the pair of the object's realm).
//!
//! What stays out (the VM frame walk is not public before HH-12): `new Error().stack` keeps
//! form H, so `Error.prepareStackTrace` and `Error.stackTraceLimit` act only inside
//! `captureStackTrace` (node calls the prepare function at the first read of any error's
//! `stack`, with up to `stackTraceLimit` frames); the frames above `fn` are cut by its name
//! (its `name` property, else the name in its source text), not by identity, so a function
//! with no name in its frame line (make-error's renamed wrapper) is not found; at most the VM's
//! 10 frames, so a limit above 10 gives no more; the frame text is form H (`at Foo`, not
//! `at new Foo` or `at Object.<anonymous>`).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, ErrorKind, IntrinsicId, JsObject, JsResult, Local, PropertyDescriptor};

use super::run_lib;

/// V8's first value of `Error.stackTraceLimit`.
const LIMIT: i32 = 10;

/// The keys of the record of a realm: the loaded shim, and the accessor pair of `stack`.
const SHIM: &str = "shim";
const GET: &str = "get";
const SET: &str = "set";

/// Defines `captureStackTrace` and `stackTraceLimit` (and, with `prepare`, node's default
/// `prepareStackTrace`) on the current realm's `%Error%`, and makes the realm's accessor pair of
/// `stack` (V8's: one pair per realm, no name, lengths 0 and 1). No JS runs.
pub(crate) fn install<'s>(cx: &mut Cx<'s>, prepare: bool) -> JsResult<()> {
    let error = cx.intrinsic(IntrinsicId::Error);
    let record = cx.new_object_with_proto(Local::null());
    let get = cx.new_builtin_closure(stack_get, "", 0, record);
    cx.create_data_property_or_throw(record, GET, get)?;
    let set = cx.new_builtin_closure(stack_set, "", 1, record);
    cx.create_data_property_or_throw(record, SET, set)?;
    let capture = cx.new_builtin_closure(capture_stack_trace, "captureStackTrace", 2, record);
    cx.define_property_or_throw(
        error,
        "captureStackTrace",
        PropertyDescriptor::data(capture.into(), true, false, true),
    )?;
    if prepare {
        let f = cx.new_builtin_closure(prepare_stack_trace, "ErrorPrepareStackTrace", 2, record);
        cx.define_property_or_throw(
            error,
            "prepareStackTrace",
            PropertyDescriptor::data(f.into(), true, false, true),
        )?;
    }
    cx.define_property_or_throw(
        error,
        "stackTraceLimit",
        PropertyDescriptor::data(Local::int32(LIMIT), true, true, true),
    )
}

/// The record of the callee's realm (its closure data).
fn record<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsObject>> {
    match cx.closure_data(args.callee()).as_object() {
        Some(r) => Ok(r),
        None => Err(cx.throw_error(ErrorKind::Error, "ep9_rt: the stack shim has no record")),
    }
}

/// The shim of the realm of `record` (`lib/stack.js`): kept in the record, or run now. A host
/// function runs in its own realm, so the shim is made in the record's realm.
fn shim<'s>(cx: &mut Cx<'s>, record: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    if let Some(s) = cx.get(record, SHIM)?.as_object() {
        return Ok(s);
    }
    let f = run_lib(cx, "ep9:stack", include_str!("lib/stack.js"))?;
    let error = cx.intrinsic(IntrinsicId::Error);
    let global = cx.global();
    let check = cx.new_builtin_closure(proxy_check, "", 1, Local::undefined());
    let s = cx.call(
        f,
        Local::undefined(),
        &[error.into(), global.into(), check.into()],
    )?;
    let Some(s) = s.as_object() else {
        return Err(cx.throw_error(ErrorKind::Error, "ep9_rt: lib/stack.js gives no object"));
    };
    cx.create_data_property_or_throw(record, SHIM, s)?;
    Ok(s)
}

/// Calls the function `key` of the callee's shim with `this` and `rest`.
fn call_shim<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    key: &str,
    this: Local<'s>,
    rest: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let r = record(cx, args)?;
    let s = shim(cx, r)?;
    let f = cx.get(s, key)?;
    cx.call(f, this, rest)
}

/// `Error.captureStackTrace(obj, fn)` (V8's checks and texts; the rest in `lib/stack.js`).
fn capture_stack_trace<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let target = args.get(0);
    let Some(obj) = target.as_object().filter(|_| !cx.is_proxy(target)) else {
        return Err(cx.throw_type_error("invalid_argument"));
    };
    if !cx.is_extensible(obj)? {
        return Err(cx.throw_type_error("Cannot define property stack, object is not extensible"));
    }
    // The frames: an error made by a host function has the JS frames from its caller down. Its
    // prototype has a null prototype and no keys, so the head line of the text is `Error` (no
    // user `name` on the chain can add a frame line to the text).
    let proto = cx.new_object_with_proto(Local::null());
    let e = cx.new_error_object(proto, None);
    let text = cx.get(e, "stack")?;
    let r = record(cx, &args)?;
    let get = cx.get(r, GET)?;
    let set = cx.get(r, SET)?;
    cx.define_property_or_throw(
        obj,
        "stack",
        PropertyDescriptor {
            value: None,
            get: Some(get),
            set: Some(set),
            writable: None,
            enumerable: Some(false),
            configurable: Some(true),
        },
    )?;
    // V8 skips until `fn` only for a plain function (not a Proxy; lib/stack.js: not a bound one).
    let f = args.get(1);
    let until = if f.is_callable() && !cx.is_proxy(f) {
        f
    } else {
        Local::undefined()
    };
    call_shim(
        cx,
        &args,
        "capture",
        Local::undefined(),
        &[obj.into(), until, text],
    )?;
    Ok(Local::undefined())
}

/// The getter of `stack` (an own accessor that `captureStackTrace` defines).
fn stack_get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    call_shim(cx, &args, GET, this, &[])
}

/// The setter of `stack`.
fn stack_set<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    call_shim(cx, &args, SET, this, &[v])
}

/// `isProxy(v)` of `lib/stack.js` (only the shim holds it): whether `v` is a Proxy. It asks `v`
/// nothing, so the walk to the holder of the stack data runs no trap (V8's lookup stops there).
fn proxy_check<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(cx.is_proxy(args.get(0))))
}

/// `Error.prepareStackTrace(error, trace)` of node (`ErrorPrepareStackTrace`): the default text.
fn prepare_stack_trace<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (error, trace) = (args.get(0), args.get(1));
    call_shim(cx, &args, "prepare", Local::undefined(), &[error, trace])
}

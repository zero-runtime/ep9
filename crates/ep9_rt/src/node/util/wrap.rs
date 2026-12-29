// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/util.js (callbackify, deprecate), lib/internal/util.js
// (deprecate, promisify), lib/internal/util/debuglog.js (initializeDebugEnv, debuglogImpl,
// debuglog) and lib/timers.js (setTimeout/setImmediate custom promisify getters), v24.22.1. MIT
// (THIRD-PARTY-LICENSE, "Node.js").

//! Function wrappers of `node:util`: `deprecate`, `promisify`, `callbackify` and `debuglog`.

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsArray, JsKey, JsObject, JsResult, Local, ObjectClass,
    PropertyDescriptor,
};

use super::colors::should_colorize;
use super::{set_slot, slot, str_eq, util_record_of, validate_function, validate_string};
use crate::node::buffer::check::old_kind;
use crate::node::{console, errors, get, inspect};

old_kind! {
    deprecate_fn => deprecate;
    promisify_fn => promisify;
    callbackify_fn => callbackify;
    debuglog_fn => debuglog;
}

// ---- deprecate ----------------------------------------------------------------------------------

/// Slots of a `deprecated` wrapper's closure data record.
const DEP_UTIL: u64 = 0;
const DEP_FN: u64 = 1;
const DEP_MSG: u64 = 2;
const DEP_CODE: u64 = 3;
const DEP_WARNED: u64 = 4;

fn deprecated_table(t: &mut HostTable) {
    t.file("node:internal/util");
    t.function_class("deprecated", 0, deprecated_call);
}

/// `util.deprecate(fn, msg, code, { modifyPrototype } = {})` (`lib/util.js`).
fn deprecate<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let util_rec = util_record_of(cx, &args)?;
    let fn_arg = args.get(0);
    let msg = args.get(1);
    let code = args.get(2);
    let opts = args.get(3);
    // Exact parameter destructuring `{ modifyPrototype } = {}` before `validateString(code, 'code')`.
    let modify_proto = if opts.is_undefined() {
        let key = key_at(cx, util_rec, slot::KEY_MODIFY_PROTOTYPE, "modifyPrototype");
        let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
        if cx.has_own_property(obj_proto, key)? {
            let empty = cx.new_object();
            let v = cx.get(empty, key)?;
            if v.is_undefined() {
                true
            } else {
                cx.to_boolean(v)
            }
        } else {
            true
        }
    } else if opts.is_null() {
        return Err(cx.throw_type_error(
            "Cannot destructure property 'modifyPrototype' of 'options' as it is null.",
        ));
    } else {
        let key = key_at(cx, util_rec, slot::KEY_MODIFY_PROTOTYPE, "modifyPrototype");
        let v = cx.get_v(opts, key)?;
        if v.is_undefined() {
            true
        } else {
            cx.to_boolean(v)
        }
    };
    internal_deprecate(cx, util_rec, fn_arg, msg, code, modify_proto)
}

/// `internalDeprecate(fn, msg, code, useEmitSync, modifyPrototype = true)` (`lib/internal/util.js`).
pub(super) fn internal_deprecate<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
    fn_arg: Local<'s>,
    msg: Local<'s>,
    code: Local<'s>,
    modify_proto: bool,
) -> JsResult<Local<'s>> {
    if !code.is_undefined() {
        validate_string(cx, code, "code")?;
    }
    let state = cx.new_record(&[util_rec.into(), fn_arg, msg, code, Local::boolean(false)]);
    let deprecated = cx.new_host_class(deprecated_table, state, None)?;
    if modify_proto {
        // ObjectSetPrototypeOf(deprecated, fn): rejects non-object/non-null fn as in node.
        if !fn_arg.is_object() && !fn_arg.is_null() {
            let shown = cx.display(fn_arg);
            return Err(cx.throw_type_error(&format!(
                "Object prototype may only be an Object or null: {shown}"
            )));
        }
        cx.set_prototype_of(deprecated, fn_arg)?;
        let proto_key = key_at(cx, util_rec, slot::KEY_PROTOTYPE, "prototype");
        let fn_proto = cx.get_v(fn_arg, proto_key)?;
        if cx.to_boolean(fn_proto) {
            // Node's `if (fn.prototype) { deprecated.prototype = fn.prototype; }` reads twice.
            let fn_proto2 = cx.get_v(fn_arg, proto_key)?;
            cx.put(deprecated, proto_key, fn_proto2)?;
        }
        let len_key = key_at(cx, util_rec, slot::KEY_LENGTH, "length");
        if let Some(fn_obj) = fn_arg.as_object()
            && let Some(desc) = cx.get_own_property(fn_obj, len_key)?
        {
            // Skip redundant redefine when descriptor matches `deprecated`'s fresh `{0, false, false, true}`.
            let already_default = desc.get.is_none()
                && desc.set.is_none()
                && desc.value.and_then(|v| v.as_number()) == Some(0.0)
                && desc.writable == Some(false)
                && desc.enumerable == Some(false)
                && desc.configurable == Some(true);
            if !already_default {
                cx.define_property_or_throw(deprecated, len_key, desc)?;
            }
        }
    }
    Ok(deprecated.into())
}

/// Calls a deprecated wrapper (`lib/internal/util.js:189-197`).
fn deprecated_call<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(state) = cx.closure_data(args.callee()).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: deprecated state missing"));
    };
    let util_rec = cx
        .dense_element(state, DEP_UTIL)
        .and_then(|v| v.as_array())
        .ok_or_else(|| cx.throw_type_error("ep9_rt: util record missing"))?;
    if let Some(nt_obj) = new_target.as_object() {
        // Match ordinary JS constructor entry (`OrdinaryCreateFromConstructor(newTarget,
        // "%Object.prototype%")`): reads `newTarget.prototype` and resolves `GetFunctionRealm`
        // if non-object (throwing on self-revoking proxies) before warning or delegating.
        let _ = cx.get_prototype_from_constructor(nt_obj, IntrinsicId::ObjectPrototype)?;
    }
    let process = cx
        .dense_element(util_rec, slot::PROCESS)
        .unwrap_or(Local::undefined());
    let no_dep_key = key_at(cx, util_rec, slot::KEY_NO_DEPRECATION, "noDeprecation");
    let no_dep = cx.get_v(process, no_dep_key)?;
    if !cx.to_boolean(no_dep)
        && cx
            .dense_element(state, DEP_WARNED)
            .and_then(|v| v.as_bool())
            != Some(true)
    {
        emit_deprecation_warning(cx, state, util_rec, process, args.callee())?;
    }
    let fn_arg = cx
        .dense_element(state, DEP_FN)
        .unwrap_or(Local::undefined());
    if !new_target.is_undefined() {
        Ok(cx.construct_args(fn_arg, args.rest(0), new_target)?.into())
    } else {
        cx.call_args(fn_arg, this, args.rest(0))
    }
}

#[cold]
#[inline(never)]
fn emit_deprecation_warning<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    util_rec: Local<'s, JsArray>,
    process: Local<'s>,
    deprecated: Local<'s, ep9_vm::JsFunction>,
) -> JsResult<()> {
    set_slot(cx, state, DEP_WARNED, Local::boolean(true))?;
    let msg = cx
        .dense_element(state, DEP_MSG)
        .unwrap_or(Local::undefined());
    let code = cx
        .dense_element(state, DEP_CODE)
        .unwrap_or(Local::undefined());
    if str_eq(cx, code, "ExperimentalWarning")? {
        let emit = cx.get_v(process, "emitWarning")?;
        cx.call(emit, process, &[msg, code, deprecated.into()])?;
    } else if !code.is_undefined() {
        let codes_warned = cx
            .dense_element(util_rec, slot::CODES_WARNED)
            .unwrap_or(Local::undefined());
        if !cx.collection_has(codes_warned, ObjectClass::Set, code)? {
            let kind = cx.new_string("DeprecationWarning")?;
            let emit = cx.get_v(process, "emitWarning")?;
            cx.call(emit, process, &[msg, kind.into(), code, deprecated.into()])?;
            cx.collection_set(codes_warned, ObjectClass::Set, code, code)?;
        }
    } else {
        let kind = cx.new_string("DeprecationWarning")?;
        let emit = cx.get_v(process, "emitWarning")?;
        cx.call(emit, process, &[msg, kind.into(), deprecated.into()])?;
    }
    Ok(())
}

// ---- promisify ----------------------------------------------------------------------------------

/// Slots of a promisified wrapper's closure data record.
const PROM_UTIL: u64 = 0;
const PROM_ORIG: u64 = 1;
const PROM_ARGS: u64 = 2;

/// Slots of one invocation's callback state record.
const CB_PROMISE: u64 = 0;
const CB_SETTLED: u64 = 1;
const CB_ARGS: u64 = 2;

fn promisified_table(t: &mut HostTable) {
    t.file("node:internal/util");
    t.function_class("fn", 0, promisified_fn);
}

old_kind! {
    promisified_fn => promisified_call;
}

/// `util.promisify(original)` (`lib/internal/util.js`).
fn promisify<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let util_rec = util_record_of(cx, &args)?;
    let original = args.get(0);
    validate_function(cx, original, "original")?;
    let Some(orig_obj) = original.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: function is not an object"));
    };

    let custom_sym = cx
        .dense_element(util_rec, slot::SYM_PROMISIFY_CUSTOM)
        .unwrap_or(Local::undefined());
    let custom_key = cx.to_property_key(custom_sym)?;
    let has_custom = cx.get(orig_obj, custom_key)?;
    if cx.to_boolean(has_custom) {
        // Node reads `original[kCustomPromisifiedSymbol]` twice when truthy.
        let custom_fn = cx.get(orig_obj, custom_key)?;
        validate_function(cx, custom_fn, "util.promisify.custom")?;
        let Some(fn_obj) = custom_fn.as_object() else {
            return Err(cx.throw_type_error("ep9_rt: custom promisify is not an object"));
        };
        cx.define_property_or_throw(
            fn_obj,
            custom_key,
            PropertyDescriptor::data(custom_fn, false, false, true),
        )?;
        return Ok(custom_fn);
    }

    let args_sym = cx
        .dense_element(util_rec, slot::SYM_PROMISIFY_ARGS)
        .unwrap_or(Local::undefined());
    let args_key = cx.to_property_key(args_sym)?;
    let arg_names = cx.get(orig_obj, args_key)?;

    let state = cx.new_record(&[util_rec.into(), original, arg_names]);
    let wrapped = cx.new_host_class(promisified_table, state, None)?;

    let orig_proto = cx.get_prototype_of(orig_obj)?;
    let fn_proto = cx.intrinsic(IntrinsicId::FunctionPrototype);
    if !cx.is_strictly_equal(orig_proto, fn_proto) {
        cx.set_prototype_of(wrapped, orig_proto)?;
    }
    cx.define_property_or_throw(
        wrapped,
        custom_key,
        PropertyDescriptor::data(wrapped.into(), false, false, true),
    )?;

    copy_own_descriptors(cx, orig_obj, wrapped.into(), util_rec, false)?;
    Ok(wrapped.into())
}

/// Calls a promisified wrapper (`lib/internal/util.js`).
fn promisified_call<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let Some(state) = cx.closure_data(args.callee()).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: promisify state missing"));
    };
    let original = cx
        .dense_element(state, PROM_ORIG)
        .unwrap_or(Local::undefined());
    let arg_names = cx
        .dense_element(state, PROM_ARGS)
        .unwrap_or(Local::undefined());

    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let cb_state = cx.new_record(&[promise.into(), Local::boolean(false), arg_names]);
    let cb = cx.new_builtin_closure(promisify_cb, "", 1, cb_state);

    let call_res = match args.len() {
        0 => cx.call(original, this, &[cb.into()]),
        1 => cx.call(original, this, &[args.get(0), cb.into()]),
        2 => cx.call(original, this, &[args.get(0), args.get(1), cb.into()]),
        3 => cx.call(
            original,
            this,
            &[args.get(0), args.get(1), args.get(2), cb.into()],
        ),
        _ => {
            let mut list = cx.args_builder();
            for v in args.iter() {
                list.push(cx, v)?;
            }
            list.push(cx, cb)?;
            cx.call_built(original, this, list)
        }
    };

    let res = match call_res {
        Ok(ret) if cx.is_promise(ret) => emit_dep0174(cx, state),
        Ok(_) => Ok(()),
        Err(t) => Err(t),
    };
    if let Err(t) = res {
        let err = cx.catch_exception(t)?;
        if cx
            .dense_element(cb_state, CB_SETTLED)
            .and_then(|v| v.as_bool())
            != Some(true)
        {
            set_slot(cx, cb_state, CB_SETTLED, Local::boolean(true))?;
            cx.reject_promise(promise, err);
        }
    }
    Ok(promise.into())
}

#[cold]
#[inline(never)]
fn emit_dep0174<'s>(cx: &mut Cx<'s>, state: Local<'s, JsArray>) -> JsResult<()> {
    let Some(util_rec) = cx
        .dense_element(state, PROM_UTIL)
        .and_then(|v| v.as_array())
    else {
        return Ok(());
    };
    let process = cx
        .dense_element(util_rec, slot::PROCESS)
        .unwrap_or(Local::undefined());
    let msg = cx.new_string(
        "Calling promisify on a function that returns a Promise is likely a mistake.",
    )?;
    let kind = cx.new_string("DeprecationWarning")?;
    let code = cx.new_string("DEP0174")?;
    let emit = cx.get_v(process, "emitWarning")?;
    cx.call(emit, process, &[msg.into(), kind.into(), code.into()])?;
    Ok(())
}

/// The callback passed as the last argument to the wrapped function of `util.promisify`.
fn promisify_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(cb_state) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let err = args.get(0);
    if cx.to_boolean(err) {
        if cx
            .dense_element(cb_state, CB_SETTLED)
            .and_then(|v| v.as_bool())
            != Some(true)
        {
            set_slot(cx, cb_state, CB_SETTLED, Local::boolean(true))?;
            if let Some(promise) = cx
                .dense_element(cb_state, CB_PROMISE)
                .and_then(|v| v.as_object())
            {
                cx.reject_promise(promise, err);
            }
        }
        return Ok(Local::undefined());
    }
    let arg_names = cx
        .dense_element(cb_state, CB_ARGS)
        .unwrap_or(Local::undefined());
    let value = if !arg_names.is_undefined() && args.len() > 2 {
        let obj = cx.new_object();
        let mut i = 0u64;
        loop {
            let len_v = cx.get_v(arg_names, "length")?;
            let len_n = cx.to_number(len_v)?;
            if len_n.is_nan() || (i as f64) >= len_n {
                break;
            }
            cx.poll_interrupt()?;
            let idx_key = cx.to_property_key(Local::number(i as f64))?;
            let name_key_v = cx.get_v(arg_names, idx_key)?;
            let key = cx.to_property_key(name_key_v)?;
            let item = usize::try_from(i + 1)
                .ok()
                .map_or(Local::undefined(), |idx| args.get(idx));
            cx.put(obj, key, item)?;
            i += 1;
        }
        obj.into()
    } else {
        args.get(1)
    };
    if cx
        .dense_element(cb_state, CB_SETTLED)
        .and_then(|v| v.as_bool())
        != Some(true)
    {
        set_slot(cx, cb_state, CB_SETTLED, Local::boolean(true))?;
        if let Some(promise) = cx
            .dense_element(cb_state, CB_PROMISE)
            .and_then(|v| v.as_object())
        {
            cx.resolve_pending(promise, value)?;
        }
    }
    Ok(Local::undefined())
}

/// Installs the enumerable non-configurable `util.promisify.custom` getters on `timers.setTimeout`
/// and `timers.setImmediate`, delegating lazily to `node:timers/promises` (matches node v24.22.1).
pub(super) fn install_timer_promisify<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    timers: Local<'s>,
    custom_key: Local<'s, JsKey>,
) -> JsResult<()> {
    for (name, getter) in [
        ("setTimeout", timer_custom_timeout as ep9_vm::HostFn),
        ("setImmediate", timer_custom_immediate as ep9_vm::HostFn),
    ] {
        let f = cx.get_v(timers, name)?;
        if let Some(f_obj) = f.as_object().filter(|_| f.is_callable())
            && cx.get_own_property(f_obj, custom_key)?.is_none()
        {
            let get = cx.new_builtin_closure(getter, "get", 0, k);
            cx.define_property_or_throw(
                f_obj,
                custom_key,
                PropertyDescriptor {
                    value: None,
                    get: Some(get.into()),
                    set: None,
                    writable: None,
                    enumerable: Some(true),
                    configurable: Some(false),
                },
            )?;
        }
    }
    Ok(())
}

fn timer_custom_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = crate::keep::of_callee(cx, &args)?;
    let tp = get(cx, k, "node:timers/promises")?;
    cx.get_v(tp, "setTimeout")
}

fn timer_custom_immediate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = crate::keep::of_callee(cx, &args)?;
    let tp = get(cx, k, "node:timers/promises")?;
    cx.get_v(tp, "setImmediate")
}

// ---- callbackify --------------------------------------------------------------------------------

const CBIFY_UTIL: u64 = 0;
const CBIFY_ORIG: u64 = 1;

fn callbackified_table(t: &mut HostTable) {
    t.file("node:util");
    t.function_class("callbackified", 0, callbackified_fn);
}

old_kind! {
    callbackified_fn => callbackified_call;
}

/// `util.callbackify(original)` (`lib/util.js`).
fn callbackify<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let util_rec = util_record_of(cx, &args)?;
    let original = args.get(0);
    validate_function(cx, original, "original")?;
    let Some(orig_obj) = original.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: function is not an object"));
    };

    let state = cx.new_record(&[util_rec.into(), original]);
    let wrapped = cx.new_host_class(callbackified_table, state, None)?;
    copy_own_descriptors(cx, orig_obj, wrapped.into(), util_rec, true)?;
    Ok(wrapped.into())
}

fn callbackified_call<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let Some(state) = cx.closure_data(args.callee()).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: callbackify state missing"));
    };
    let util_rec = cx
        .dense_element(state, CBIFY_UTIL)
        .and_then(|v| v.as_array())
        .ok_or_else(|| cx.throw_type_error("ep9_rt: util record missing"))?;
    let original = cx
        .dense_element(state, CBIFY_ORIG)
        .unwrap_or(Local::undefined());

    let n = args.len();
    let maybe_cb = if n == 0 {
        Local::undefined()
    } else {
        args.get(n - 1)
    };
    validate_function(cx, maybe_cb, "last argument")?;
    let Some(cb_fn) = maybe_cb.downcast::<ep9_vm::JsFunction>() else {
        return Err(cx.throw_type_error("ep9_rt: callback is not a function"));
    };
    let bound_cb: Local<'s> = match cx.bind_plain_this(cb_fn, this) {
        Some(b) => b.into(),
        None => {
            // Delegate non-plain targets (proxies, custom length/name getters, odd prototypes) to
            // primordial `Function.prototype.bind` so bind-time getters/traps run before `original`.
            let fn_bind = cx
                .dense_element(util_rec, slot::FN_BIND)
                .unwrap_or(Local::undefined());
            cx.call(fn_bind, maybe_cb, &[this])?
        }
    };

    let call_n = n.saturating_sub(1);
    let ret = match call_n {
        0 => cx.call(original, this, &[])?,
        1 => cx.call(original, this, &[args.get(0)])?,
        2 => cx.call(original, this, &[args.get(0), args.get(1)])?,
        3 => cx.call(original, this, &[args.get(0), args.get(1), args.get(2)])?,
        _ => {
            let mut list = cx.args_builder();
            for i in 0..call_n {
                list.push(cx, args.get(i))?;
            }
            cx.call_built(original, this, list)?
        }
    };

    let process = cx
        .dense_element(util_rec, slot::PROCESS)
        .unwrap_or(Local::undefined());
    let react_data = cx.new_record(&[process, bound_cb]);
    let on_fulfilled = cx.new_builtin_closure(callbackify_fulfilled, "", 1, react_data);
    let on_rejected = cx.new_builtin_closure(callbackify_rejected, "", 1, react_data);
    let then = cx.get_v(ret, "then")?;
    cx.call(then, ret, &[on_fulfilled.into(), on_rejected.into()])?;
    Ok(Local::undefined())
}

fn callbackify_fulfilled<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(data) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let process = cx.dense_element(data, 0).unwrap_or(Local::undefined());
    let cb = cx.dense_element(data, 1).unwrap_or(Local::undefined());
    let next_tick = cx.get_v(process, "nextTick")?;
    cx.call(next_tick, process, &[cb, Local::null(), args.get(0)])
}

fn callbackify_rejected<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(data) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let process = cx.dense_element(data, 0).unwrap_or(Local::undefined());
    let cb = cx.dense_element(data, 1).unwrap_or(Local::undefined());
    let runner = cx.new_builtin_closure(
        callbackify_on_rejected,
        "callbackifyOnRejected",
        2,
        Local::undefined(),
    );
    let next_tick = cx.get_v(process, "nextTick")?;
    cx.call(next_tick, process, &[runner.into(), args.get(0), cb])
}

fn callbackify_on_rejected<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut reason = args.get(0);
    let cb = args.get(1);
    if !cx.to_boolean(reason) {
        let msg = cx.new_string("Promise was rejected with falsy value")?;
        let e = errors::new_error(cx, errors::Code::FalsyValueRejection, msg)?;
        // Node sets `reason` before `message` (own key order: stack, code, reason, message).
        cx.delete(e, "message")?;
        cx.put(e, "reason", reason)?;
        cx.define_property_or_throw(
            e,
            "message",
            PropertyDescriptor::data(msg.into(), true, false, true),
        )?;
        reason = e.into();
    }
    cx.call(cb, Local::undefined(), &[reason])
}

/// Copies all own property descriptors from `orig` to `target` (matching
/// `ObjectDefineProperties(target, ObjectGetOwnPropertyDescriptors(orig))`).
/// When `for_callbackify` is true, also increments numeric `length` and appends `"Callbackified"`
/// to string `name`, throwing TypeError if either descriptor is missing (as in node).
fn copy_own_descriptors<'s>(
    cx: &mut Cx<'s>,
    orig: Local<'s, JsObject>,
    target: Local<'s, JsObject>,
    util_rec: Local<'s, JsArray>,
    for_callbackify: bool,
) -> JsResult<()> {
    let len_key = key_at(cx, util_rec, slot::KEY_LENGTH, "length");
    let name_key = key_at(cx, util_rec, slot::KEY_NAME, "name");
    let keys = cx.own_property_keys(orig)?;
    let n = cx.array_length(keys).unwrap_or(0);

    if cx.is_proxy(orig) {
        // Proxy: read ALL descriptors first (matching `Object.getOwnPropertyDescriptors`), storing
        // them in a GC-traced JS array, then mutate length/name if callbackify, then define all.
        let buffered = cx.new_array();
        let mut count = 0u64;
        let mut len_idx: Option<u64> = None;
        let mut name_idx: Option<u64> = None;
        for i in 0..n {
            let k = cx.get_index(keys, i)?;
            let key = cx.to_property_key(k)?;
            if let Some(desc) = cx.get_own_property(orig, key)? {
                let d_obj = cx.from_property_descriptor(Some(desc))?;
                if let Some(o) = d_obj.as_object() {
                    cx.set_prototype_of(o, Local::null())?;
                }
                if cx.is_strictly_equal(k, len_key.value()) {
                    len_idx = Some(count);
                } else if cx.is_strictly_equal(k, name_key.value()) {
                    name_idx = Some(count);
                }
                cx.create_data_property_index_or_throw(buffered, count * 2, k)?;
                cx.create_data_property_index_or_throw(buffered, count * 2 + 1, d_obj)?;
                count += 1;
            }
        }
        if for_callbackify {
            let Some(li) = len_idx else {
                return Err(
                    cx.throw_type_error("Cannot read properties of undefined (reading 'value')")
                );
            };
            let ld = cx.get_index(buffered, li * 2 + 1)?;
            let lv = cx.get_v(ld, "value")?;
            if let Some(num) = lv.as_number() {
                cx.put(ld, "value", Local::number(num + 1.0))?;
            }
            let Some(ni) = name_idx else {
                return Err(
                    cx.throw_type_error("Cannot read properties of undefined (reading 'value')")
                );
            };
            let nd = cx.get_index(buffered, ni * 2 + 1)?;
            let nv = cx.get_v(nd, "value")?;
            if let Some(s) = nv.as_string() {
                let suffix = cx.new_string("Callbackified")?;
                let joined = cx.string_concat(s, suffix)?;
                cx.put(nd, "value", joined)?;
            }
        }
        for i in 0..count {
            let k = cx.get_index(buffered, i * 2)?;
            let d_obj = cx.get_index(buffered, i * 2 + 1)?;
            let key = cx.to_property_key(k)?;
            let desc = cx.to_property_descriptor(d_obj)?;
            cx.define_property_or_throw(target, key, desc)?;
        }
        return Ok(());
    }

    // Ordinary (non-Proxy) function: `get_own_property` runs no JS, so single pass is exact.
    if for_callbackify
        && (cx.get_own_property(orig, len_key)?.is_none()
            || cx.get_own_property(orig, name_key)?.is_none())
    {
        return Err(cx.throw_type_error("Cannot read properties of undefined (reading 'value')"));
    }
    for i in 0..n {
        let k = cx.get_index(keys, i)?;
        let key = cx.to_property_key(k)?;
        let Some(mut desc) = cx.get_own_property(orig, key)? else {
            continue;
        };
        if cx.is_strictly_equal(k, len_key.value()) {
            if for_callbackify {
                if let Some(num) = desc.value.and_then(|v| v.as_number()) {
                    desc.value = Some(Local::number(num + 1.0));
                }
            } else if desc.get.is_none()
                && desc.set.is_none()
                && desc.value.and_then(|v| v.as_number()) == Some(0.0)
                && desc.writable == Some(false)
                && desc.enumerable == Some(false)
                && desc.configurable == Some(true)
            {
                // Fresh wrapper already has `{ value: 0, writable: false, enumerable: false, configurable: true }`.
                continue;
            }
        } else if for_callbackify
            && cx.is_strictly_equal(k, name_key.value())
            && let Some(s) = desc.value.and_then(|v| v.as_string())
        {
            let suffix = cx.new_string("Callbackified")?;
            desc.value = Some(cx.string_concat(s, suffix)?.into());
        }
        cx.define_property_or_throw(target, key, desc)?;
    }
    Ok(())
}

// ---- debuglog -----------------------------------------------------------------------------------

/// Slots of a `debuglog` logger's state record.
const DL_UTIL: u64 = 0;
const DL_SET: u64 = 1;
const DL_CB: u64 = 2;
const DL_ENABLED: u64 = 3;
const DL_DEBUG: u64 = 4;

/// `util.debuglog(set, cb)` (`lib/internal/util/debuglog.js`).
fn debuglog<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let util_rec = util_record_of(cx, &args)?;
    let state = cx.new_record(&[
        util_rec.into(),
        args.get(0),
        args.get(1),
        Local::undefined(),
        Local::undefined(),
    ]);
    let logger = cx.new_builtin_closure(debuglog_logger, "logger", 0, state);
    let get_enabled = cx.new_builtin_closure(debuglog_get_enabled, "get", 0, state);
    cx.define_property_or_throw(
        logger,
        "enabled",
        PropertyDescriptor {
            value: None,
            get: Some(get_enabled.into()),
            set: None,
            writable: None,
            enumerable: Some(true),
            configurable: Some(true),
        },
    )?;
    Ok(logger.into())
}

/// Initializes `(set, enabled)` for a `debuglog` state record (matches node's `init()`).
fn debuglog_init<'s>(cx: &mut Cx<'s>, state: Local<'s, JsArray>) -> JsResult<(Local<'s>, bool)> {
    let util_rec = cx
        .dense_element(state, DL_UTIL)
        .and_then(|v| v.as_array())
        .ok_or_else(|| cx.throw_type_error("ep9_rt: util record missing"))?;
    let raw_set = cx
        .dense_element(state, DL_SET)
        .unwrap_or(Local::undefined());
    // Primordial `StringPrototypeToUpperCase(set)`: throws TypeError on null/undefined/Symbol
    // and preserves UTF-16 lone surrogates & Unicode uppercase mappings identically to node.
    let str_to_upper = cx
        .dense_element(util_rec, slot::STR_TO_UPPER)
        .unwrap_or(Local::undefined());
    let upper_val = cx.call(str_to_upper, raw_set, &[])?;
    let Some(upper_js) = upper_val.as_string() else {
        return Err(cx.throw_type_error("ep9_rt: toUpperCase did not return a string"));
    };
    set_slot(cx, state, DL_SET, upper_js.into())?;

    let debug_env = cx
        .dense_element(util_rec, slot::NODE_DEBUG)
        .unwrap_or(Local::undefined());
    let enabled = match debug_env.as_string() {
        Some(env_s) if cx.string_len(env_s) > 0 => {
            let env_len = cx.string_len(env_s);
            let set_len = cx.string_len(upper_js);
            let env_flat = cx.flatten(env_s)?;
            let set_flat = cx.flatten(upper_js)?;
            let mut env_units: Vec<u16> = Vec::with_capacity(env_len);
            let mut set_units: Vec<u16> = Vec::with_capacity(set_len);
            cx.push_code_units(env_flat, 0, env_len, &mut env_units);
            cx.push_code_units(set_flat, 0, set_len, &mut set_units);
            match_debug_env_units(Some(cx), &env_units, &set_units)?
        }
        _ => false,
    };
    set_slot(cx, state, DL_ENABLED, Local::boolean(enabled))?;
    Ok((upper_js.into(), enabled))
}

fn debuglog_get_enabled<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(state) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::boolean(false));
    };
    if let Some(b) = cx
        .dense_element(state, DL_ENABLED)
        .and_then(|v| v.as_bool())
    {
        return Ok(Local::boolean(b));
    }
    let (_, enabled) = debuglog_init(cx, state)?;
    Ok(Local::boolean(enabled))
}

fn debuglog_logger<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(state) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    if cx
        .dense_element(state, DL_ENABLED)
        .and_then(|v| v.as_bool())
        == Some(false)
    {
        return Ok(Local::undefined());
    }
    let debug_fn = match cx.dense_element(state, DL_DEBUG) {
        Some(f) if !f.is_undefined() => f,
        _ => {
            let (set_js, enabled) = match cx
                .dense_element(state, DL_ENABLED)
                .and_then(|v| v.as_bool())
            {
                Some(b) => (
                    cx.dense_element(state, DL_SET)
                        .unwrap_or(Local::undefined()),
                    b,
                ),
                None => debuglog_init(cx, state)?,
            };
            let util_rec = cx
                .dense_element(state, DL_UTIL)
                .and_then(|v| v.as_array())
                .ok_or_else(|| cx.throw_type_error("ep9_rt: util record missing"))?;
            let debug_fn = debuglog_impl(cx, util_rec, enabled, set_js)?;
            set_slot(cx, state, DL_DEBUG, debug_fn)?;
            let cb = cx.dense_element(state, DL_CB).unwrap_or(Local::undefined());
            if cb.is_callable() {
                if let Some(df_obj) = debug_fn.as_object() {
                    let get_en = cx.new_builtin_closure(
                        debuglog_fixed_enabled,
                        "get",
                        0,
                        Local::boolean(enabled),
                    );
                    cx.define_property_or_throw(
                        df_obj,
                        "enabled",
                        PropertyDescriptor {
                            value: None,
                            get: Some(get_en.into()),
                            set: None,
                            writable: None,
                            enumerable: Some(true),
                            configurable: Some(true),
                        },
                    )?;
                }
                cx.call(cb, Local::undefined(), &[debug_fn])?;
            }
            if !enabled {
                return Ok(Local::undefined());
            }
            debug_fn
        }
    };
    cx.call_args(debug_fn, Local::undefined(), args.rest(0))
}

fn debuglog_fixed_enabled<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.closure_data(args.callee()))
}

fn debuglog_impl<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
    enabled: bool,
    set_js: Local<'s>,
) -> JsResult<Local<'s>> {
    let impls = cx
        .dense_element(util_rec, slot::DEBUG_IMPLS)
        .and_then(|v| v.as_object())
        .ok_or_else(|| cx.throw_type_error("ep9_rt: debugImpls missing"))?;
    let key = cx.to_property_key(set_js)?;
    let existing = cx.get(impls, key)?;
    if !existing.is_undefined() {
        return Ok(existing);
    }
    let func = if enabled {
        let process = cx
            .dense_element(util_rec, slot::PROCESS)
            .unwrap_or(Local::undefined());
        let pid = cx.get_v(process, "pid")?;
        let set_text = cx.to_rust_string(set_js)?;
        if set_text == "HTTP" || set_text == "HTTP2" {
            let lower = set_text.to_lowercase();
            let msg = cx.new_string(&format!(
                "Setting the NODE_DEBUG environment variable to '{lower}' can expose sensitive \
                 data (such as passwords, tokens and authentication headers) in the resulting log."
            ))?;
            let emit = cx.get_v(process, "emitWarning")?;
            cx.call(emit, process, &[msg.into()])?;
        }
        let d_data = cx.new_record(&[process, set_js, pid]);
        cx.new_host_class(debug_write_table, d_data, None)?.into()
    } else {
        cx.dense_element(util_rec, slot::DEBUG_NOOP)
            .unwrap_or(Local::undefined())
    };
    cx.put(impls, key, func)?;
    Ok(func)
}

fn debug_write_table(t: &mut HostTable) {
    t.file("node:internal/util/debuglog");
    t.function_class("debug", 0, debuglog_write_fn);
}

old_kind! {
    debuglog_write_fn => debuglog_write;
}

/// Active `debug(...args)` writer (`lib/internal/util/debuglog.js`).
fn debuglog_write<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let Some(data) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let process = cx.dense_element(data, 0).unwrap_or(Local::undefined());
    let set_js = cx.dense_element(data, 1).unwrap_or(Local::undefined());
    let pid = cx.dense_element(data, 2).unwrap_or(Local::undefined());

    let stderr = cx.get_v(process, "stderr")?;
    let colors = should_colorize(cx, process, stderr)?;
    let opts = cx.new_object();
    cx.create_data_property_or_throw(opts, "colors", Local::boolean(colors))?;
    let msg = console::format_with(cx, Some(opts), &args, 0)?;

    let pid_opts =
        inspect::Options::from_call(cx, 2, opts.into(), Local::undefined(), Local::undefined())?;
    let colored_pid = inspect::inspect_with(cx, pid, &pid_opts)?;
    let tail = cx.new_string(&format!(" {colored_pid}: {msg}\n"))?;
    let line = match set_js.as_string() {
        Some(s) => cx.string_concat(s, tail)?,
        None => {
            let set_text = cx.to_rust_string(set_js)?;
            cx.new_string(&format!("{set_text} {colored_pid}: {msg}\n"))?
        }
    };

    let stderr2 = cx.get_v(process, "stderr")?;
    let write = cx.get_v(stderr2, "write")?;
    cx.call(write, stderr2, &[line.into()])?;
    Ok(Local::undefined())
}

/// Shared no-op function for disabled `debuglog` instances.
pub(super) fn debug_noop<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

#[inline]
fn poll_budget(cx: &mut Option<&mut Cx<'_>>) -> JsResult<()> {
    if let Some(cx) = cx.as_deref_mut() {
        cx.poll_interrupt()?;
    }
    Ok(())
}

#[inline(never)]
fn poll_now(cx: &mut Option<&mut Cx<'_>>) -> JsResult<()> {
    if let Some(cx) = cx.as_deref_mut() {
        cx.poll_interrupt_now()?;
    }
    Ok(())
}

/// Hand-written linear-time glob matcher matching node's `NODE_DEBUG` pattern (`^...$`, `'i'`,
/// comma-separated patterns, `'*'` matches `.*` excluding JS line terminators, ES262 §22.2.2.9.1
/// legacy non-Unicode `/i` canonicalization over UTF-16 code units). No regular expressions,
/// O(N + M) worst-case time per pattern, polling isolate interrupts across patterns and long scans.
pub(super) fn match_debug_env_units(
    mut cx: Option<&mut Cx<'_>>,
    debug_env: &[u16],
    set: &[u16],
) -> JsResult<bool> {
    if debug_env.is_empty() {
        return Ok(false);
    }
    let mut s_canon: Vec<u16> = Vec::with_capacity(set.len());
    let mut has_lt = false;
    for (i, &u) in set.iter().enumerate() {
        if (i & 0xfff) == 0xfff {
            poll_now(&mut cx)?;
        }
        let c = legacy_ci_canon_u16(u);
        if is_js_line_terminator_u16(c) {
            has_lt = true;
        }
        s_canon.push(c);
    }
    let mut p_canon: Vec<u16> = Vec::new();
    for (pat_idx, pat) in debug_env.split(|&u| u == u16::from(b',')).enumerate() {
        poll_budget(&mut cx)?;
        if (pat_idx & 0xff) == 0xff {
            poll_now(&mut cx)?;
        }
        p_canon.clear();
        for (i, &u) in pat.iter().enumerate() {
            if (i & 0xfff) == 0xfff {
                poll_now(&mut cx)?;
            }
            p_canon.push(legacy_ci_canon_u16(u));
        }
        if match_glob_canon(&mut cx, &p_canon, &s_canon, has_lt)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[inline]
fn is_js_line_terminator_u16(u: u16) -> bool {
    matches!(u, 0x000A | 0x000D | 0x2028 | 0x2029)
}

/// ES262 §22.2.2.9.1 legacy (non-Unicode) RegExp `/i` `Canonicalize(ch)` over UTF-16 code units:
/// surrogates (`0xD800..=0xDFFF`) do not fold (so supplementary letters never fold under legacy
/// `/i` and lone surrogates never collide with U+FFFD), and non-ASCII characters whose uppercase
/// would fold to ASCII (e.g. `ſ` U+017F, `K` U+212A) stay distinct from ASCII letters.
#[inline]
fn legacy_ci_canon_u16(u: u16) -> u16 {
    if u < 0x80 {
        return if (u16::from(b'a')..=u16::from(b'z')).contains(&u) {
            u - 32
        } else {
            u
        };
    }
    let Some(c) = char::from_u32(u32::from(u)) else {
        return u;
    };
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(uc), None) if (uc as u32) >= 0x80 && (uc as u32) <= 0xFFFF => uc as u16,
        _ => u,
    }
}

/// O(N + M) worst-case wildcard matcher over pre-canonicalized UTF-16 code unit slices (`*` does
/// not cross JS line terminators). Anchored prefix and suffix are checked once; middle segments
/// use KMP.
fn match_glob_canon(
    cx: &mut Option<&mut Cx<'_>>,
    pat: &[u16],
    text: &[u16],
    has_lt: bool,
) -> JsResult<bool> {
    let mut parts = pat.split(|&u| u == u16::from(b'*'));
    let Some(first) = parts.next() else {
        return Ok(text.is_empty());
    };
    let Some(last) = parts.next_back() else {
        return Ok(first == text);
    };
    if text.len() < first.len().saturating_add(last.len()) {
        return Ok(false);
    }
    if text.get(..first.len()) != Some(first) {
        return Ok(false);
    }
    let hi = text.len() - last.len();
    if text.get(hi..) != Some(last) {
        return Ok(false);
    }
    let mut lo = first.len();
    // When `text` has no line terminators at all (all normal categories), `next_lt` stays `hi`
    // with zero line-terminator scans across every segment and every comma-separated alternative.
    let mut next_lt = if has_lt {
        let mut p = lo;
        while p < hi && !text.get(p).is_some_and(|&u| is_js_line_terminator_u16(u)) {
            if (p & 0xfff) == 0xfff {
                poll_now(cx)?;
            }
            p += 1;
        }
        p
    } else {
        hi
    };
    for (seg_idx, seg) in parts.enumerate() {
        poll_budget(cx)?;
        if (seg_idx & 0xff) == 0xff {
            poll_now(cx)?;
        }
        if seg.is_empty() {
            continue;
        }
        if hi.saturating_sub(lo) < seg.len() {
            return Ok(false);
        }
        if has_lt && next_lt < lo {
            next_lt = lo;
            while next_lt < hi
                && !text
                    .get(next_lt)
                    .is_some_and(|&u| is_js_line_terminator_u16(u))
            {
                if (next_lt & 0xfff) == 0xfff {
                    poll_now(cx)?;
                }
                next_lt += 1;
            }
        }
        let search_end = next_lt.saturating_add(seg.len()).min(hi);
        let Some(hay) = text.get(lo..search_end) else {
            return Ok(false);
        };
        let Some(pos) = kmp_find_eq(cx, hay, seg)? else {
            return Ok(false);
        };
        lo += pos + seg.len();
    }
    if has_lt && next_lt < lo {
        next_lt = lo;
        while next_lt < hi
            && !text
                .get(next_lt)
                .is_some_and(|&u| is_js_line_terminator_u16(u))
        {
            if (next_lt & 0xfff) == 0xfff {
                poll_now(cx)?;
            }
            next_lt += 1;
        }
    }
    Ok(next_lt >= hi)
}

/// Linear-time O(|hay| + |needle|) exact slice search (KMP) over canonicalized `u16` slices.
fn kmp_find_eq(
    cx: &mut Option<&mut Cx<'_>>,
    hay: &[u16],
    needle: &[u16],
) -> JsResult<Option<usize>> {
    if needle.is_empty() {
        return Ok(Some(0));
    }
    if hay.len() < needle.len() {
        return Ok(None);
    }
    if let Some(&first) = needle.first()
        && needle.len() == 1
    {
        for (idx, &u) in hay.iter().enumerate() {
            if (idx & 0xfff) == 0xfff {
                poll_now(cx)?;
            }
            if u == first {
                return Ok(Some(idx));
            }
        }
        return Ok(None);
    }
    let mut lps: Vec<usize> = vec![0usize; needle.len()];
    let mut k = 0usize;
    let mut i = 1usize;
    while i < needle.len() {
        if (i & 0xfff) == 0xfff {
            poll_now(cx)?;
        }
        let Some(&ni) = needle.get(i) else {
            return Ok(None);
        };
        while k > 0 && needle.get(k) != Some(&ni) {
            k = lps.get(k - 1).copied().unwrap_or(0);
        }
        if needle.get(k) == Some(&ni) {
            k += 1;
            if let Some(slot) = lps.get_mut(i) {
                *slot = k;
            }
        }
        i += 1;
    }
    let mut j = 0usize;
    for (idx, &hc) in hay.iter().enumerate() {
        if (idx & 0xfff) == 0xfff {
            poll_now(cx)?;
        }
        while j > 0 && needle.get(j) != Some(&hc) {
            j = lps.get(j - 1).copied().unwrap_or(0);
        }
        if needle.get(j) == Some(&hc) {
            j += 1;
            if j == needle.len() {
                return Ok(Some(idx + 1 - needle.len()));
            }
        }
    }
    Ok(None)
}

/// Reads a cached `JsKey` from `util_rec` (falls back to interning `fallback` if missing).
fn key_at<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
    index: u64,
    fallback: &str,
) -> Local<'s, JsKey> {
    cx.dense_element(util_rec, index)
        .and_then(|v| cx.as_key(v))
        .unwrap_or_else(|| cx.key(fallback))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn match_str(env: &str, set: &str) -> bool {
        let e: Vec<u16> = env.encode_utf16().collect::<Vec<u16>>();
        let s: Vec<u16> = set.encode_utf16().collect::<Vec<u16>>();
        match_debug_env_units(None, &e, &s).is_ok_and(|b| b)
    }

    #[test]
    fn debug_env_glob_matches_node() {
        for (env, set, want) in [
            ("", "FOO", false),
            ("foo", "FOO", true),
            ("foo", "BAR", false),
            ("foo,bar", "BAR", true),
            ("foo*", "FOOBAR", true),
            ("*bar", "FOOBAR", true),
            ("f*o*r", "FOOBAR", true),
            ("a*b", "A\nB", false),
            ("a*b", "A\rB", false),
            ("a*b", "A\u{2028}B", false),
            ("a*b", "AXB", true),
            ("a\\*b", "A\\XB", true),
            ("a\\*b", "A*B", false),
            ("a.b", "AXB", false),
            ("a.b", "A.B", true),
            ("a,", "", true),
            ("*", "ANYTHING", true),
            ("a*a*a*a*a*a*a*a*a*b", "aaaaaaaaaaaaaaaaaaaaaaaaaac", false),
            ("a*\nb*c", "ax\nbyc", true),
            ("a*b*c", "ax\nbyc", false),
            ("tl\u{017f},f\u{017f}", "TLS", false),
            ("tl\u{017f},f\u{017f}", "FS", false),
            ("\u{212a}elvin", "KELVIN", false),
            ("\u{00e4}bc", "\u{00c4}BC", true),
            // Supplementary Deseret small U+10428 does NOT fold to capital U+10400 under legacy /i.
            ("\u{10428}", "\u{10400}", false),
            ("\u{10400}", "\u{10400}", true),
        ] {
            assert_eq!(match_str(env, set), want, "env={env:?} set={set:?}");
        }
        // Lone surrogate U+D800 must never collide with U+FFFD.
        assert!(!match_debug_env_units(None, &[0xFFFD], &[0xD800]).is_ok_and(|b| b));
        assert!(!match_debug_env_units(None, &[0xD800], &[0xFFFD]).is_ok_and(|b| b));
        assert!(match_debug_env_units(None, &[0xD800], &[0xD800]).is_ok_and(|b| b));
        // Long near-miss suffix and middle segment must finish in linear O(N + M) time.
        let long_pat = format!("*{}b", "a".repeat(5000));
        let long_mid = format!("*{}b*c", "a".repeat(5000));
        let long_txt = "a".repeat(30_000);
        assert!(!match_str(&long_pat, &long_txt));
        assert!(!match_str(&long_mid, &format!("{long_txt}c")));
        assert!(match_str(&long_pat, &format!("{long_txt}b")));
        // Many short matching segments must stay linear O(N + M) without rescanning line breaks.
        let many_pat = format!("{}*", "*a".repeat(8000));
        let many_txt = "a".repeat(8000);
        assert!(match_str(&many_pat, &many_txt));
    }

    #[test]
    fn debug_env_glob_polls_interrupts() {
        let check_terminated = |env_u: &[u16], set_u: &[u16], label: &str| {
            let Ok(mut iso) = ep9_vm::Isolate::new(ep9_vm::IsolateConfig::default()) else {
                assert_eq!(label, "isolate");
                return;
            };
            iso.terminate_handle().terminate();
            let res = iso.with_cx(|cx| match_debug_env_units(Some(cx), env_u, set_u));
            assert!(
                matches!(res, Err(ref e) if e.terminated),
                "{label}: expected termination, got {res:?}"
            );
        };
        // 1. Many comma-separated patterns interrupt promptly.
        let many_commas: Vec<u16> = "a,".repeat(1000).encode_utf16().collect::<Vec<u16>>();
        let short_set: Vec<u16> = "b".encode_utf16().collect::<Vec<u16>>();
        check_terminated(&many_commas, &short_set, "comma patterns");
        // 2. Single long pattern interrupts during canonicalization.
        let long_pat: Vec<u16> = format!("*{}z*", "a".repeat(5000))
            .encode_utf16()
            .collect::<Vec<u16>>();
        let long_set: Vec<u16> = "a".repeat(5000).encode_utf16().collect::<Vec<u16>>();
        check_terminated(&long_pat, &long_set, "long pattern");
        // 3. Many wildcard segments interrupt promptly.
        let many_stars: Vec<u16> = "*".repeat(1000).encode_utf16().collect::<Vec<u16>>();
        check_terminated(&many_stars, &short_set, "many wildcards");
    }
}

//! `node:util`, `node:util/types` and `node:sys` (map M4 S4 RT-NODE-B; lane L5 design
//! section 8), with 2 records that are not module ids: `K.mods["ep9:inspect"]` (the options
//! tables of `util.inspect`, `lib/inspect.js`) and `K.mods["ep9:comparisons"]` (node's deep
//! compare, `lib/comparisons.js`).
//!
//! ```text
//!  require("node:util") ─► get("node:util") ─► make_util: lib/util.js (n) ─► the exports
//!       n.inspect, n.errors ◄─ record "ep9:inspect" ◄─ lib/inspect.js (n.inspect = util_inspect)
//!       n.types             ◄─ get("node:util/types") ◄─ types_object (Rust host functions)
//!       n.comparisons()     ─► record "ep9:comparisons" ◄─ lib/comparisons.js (n.types: a copy)
//!  console.log(x) ─► inspect.rs ─► record "ep9:inspect" only for a custom inspect function or colors
//! ```
//!
//! The `util.types` checks are host functions on the public `ep9_vm` API (H40 rule A-2):
//!
//! | Check | Form |
//! |---|---|
//! | `isArrayBuffer`, `isSharedArrayBuffer`, `isAnyArrayBuffer`, `isDataView`, `isTypedArray` and the 11 element checks, `isPromise`, `isProxy`, `isNativeError`, `isDate`, `isMap`, `isSet`, `isRegExp`, `isWeakMap`, `isWeakSet`, `isMapIterator`, `isSetIterator`, the 5 boxed checks and `isBoxedPrimitive` | an `ep9_vm` check (M: exact) |
//! | `isArrayBufferView` | `ArrayBuffer.isView` itself, as in node |
//! | `isAsyncFunction`, `isGeneratorFunction` | the head of the function's source text (`inspect.rs` `function_kind`): exact for every function with a source text (D); a host, bound or proxy function is neither, as in V8 |
//! | `isExternal`, `isKeyObject`, `isCryptoKey` | false: ep9 makes no External, and has no node:crypto (node without OpenSSL gives false too) |
//! | `isArgumentsObject` | near form (G): own `length` and `callee` (a data property, or the `%ThrowTypeError%` accessor) and `@@iterator`, none enumerable. A gap: route W6-HOOKS, an arguments-object check |
//! | `isGeneratorObject` | near form (G): `%GeneratorPrototype%` or `%AsyncGeneratorPrototype%` on the prototype chain; a proxy on the chain gives false (no trap runs). A gap: route W6-HOOKS, a generator-object check |
//! | `isModuleNamespaceObject` | near form (G): null prototype, not extensible, an own `@@toStringTag` `"Module"` that is not writable, enumerable or configurable. A gap: route W6-HOOKS, a namespace check |
//!
//! Nothing here runs at startup: each object is made at its first use.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, IntrinsicId, JsObject, JsResult, Local, ObjectClass, PropertyDescriptor, Throw,
};

use super::inspect::{self, Options};
use super::{console, get, run_lib};
use crate::keep;

/// The `K.mods` key of the record of `lib/comparisons.js`. Not a module id.
pub(crate) const COMPARISONS: &str = "ep9:comparisons";

/// The `util.types` checks in node's key order. `true`: a C++ check in node (its function has
/// the name `''` and the length 0); `false`: a JS check (its name, the length 1).
const TYPES: [(&str, bool); 43] = [
    ("isArgumentsObject", true),
    ("isArrayBuffer", true),
    ("isAsyncFunction", true),
    ("isBigIntObject", true),
    ("isBooleanObject", true),
    ("isDate", true),
    ("isExternal", true),
    ("isGeneratorFunction", true),
    ("isGeneratorObject", true),
    ("isMap", true),
    ("isMapIterator", true),
    ("isModuleNamespaceObject", true),
    ("isNativeError", true),
    ("isNumberObject", true),
    ("isPromise", true),
    ("isProxy", true),
    ("isRegExp", true),
    ("isSet", true),
    ("isSetIterator", true),
    ("isSharedArrayBuffer", true),
    ("isStringObject", true),
    ("isSymbolObject", true),
    ("isWeakMap", true),
    ("isWeakSet", true),
    ("isAnyArrayBuffer", true),
    ("isBoxedPrimitive", true),
    ("isArrayBufferView", false),
    ("isDataView", false),
    ("isTypedArray", false),
    ("isUint8Array", false),
    ("isUint8ClampedArray", false),
    ("isUint16Array", false),
    ("isUint32Array", false),
    ("isInt8Array", false),
    ("isInt16Array", false),
    ("isInt32Array", false),
    ("isFloat16Array", false),
    ("isFloat32Array", false),
    ("isFloat64Array", false),
    ("isBigInt64Array", false),
    ("isBigUint64Array", false),
    ("isKeyObject", false),
    ("isCryptoKey", false),
];

/// The Table 71 row of each element check.
fn element_row(name: &str) -> Option<u8> {
    Some(match name {
        "isInt8Array" => 0,
        "isUint8Array" => 1,
        "isUint8ClampedArray" => 2,
        "isInt16Array" => 3,
        "isUint16Array" => 4,
        "isInt32Array" => 5,
        "isUint32Array" => 6,
        "isBigInt64Array" => 7,
        "isBigUint64Array" => 8,
        "isFloat16Array" => 9,
        "isFloat32Array" => 10,
        "isFloat64Array" => 11,
        _ => return None,
    })
}

/// The record of `lib/inspect.js` (`K.mods["ep9:inspect"]`).
pub(crate) fn make_inspect_record<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let f = run_lib(
        cx,
        "node:internal/util/inspect",
        include_str!("lib/inspect.js"),
    )?;
    let n = cx.new_object();
    let insp = cx.new_builtin_closure(util_inspect, "inspect", 2, Local::undefined());
    cx.create_data_property_or_throw(n, "inspect", insp)?;
    let mark = cx.new_builtin_closure(super::stack::host_mark, "mark", 1, Local::undefined());
    cx.create_data_property_or_throw(n, "mark", mark)?;
    cx.call(f, Local::undefined(), &[n.into()])
}

/// The record of `lib/comparisons.js` (`K.mods["ep9:comparisons"]`).
pub(crate) fn make_comparisons<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let f = run_lib(
        cx,
        "node:internal/util/comparisons",
        include_str!("lib/comparisons.js"),
    )?;
    let n = cx.new_object();
    let types = types_object(cx)?;
    cx.create_data_property_or_throw(n, "types", types)?;
    cx.call(f, Local::undefined(), &[n.into()])
}

/// The exports of `node:util/types`: a new object of the 43 checks.
pub(crate) fn types_object<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    for (i, (name, native)) in TYPES.iter().enumerate() {
        if *name == "isArrayBufferView" {
            // node: `isArrayBufferView: ArrayBufferIsView` (the built-in, read here).
            let ab = cx.intrinsic(IntrinsicId::ArrayBuffer);
            let is_view = cx.get(ab, "isView")?;
            cx.create_data_property_or_throw(o, *name, is_view)?;
            continue;
        }
        let (fname, len) = if *native { ("", 0) } else { (*name, 1) };
        let f = cx.new_builtin_closure(type_check, fname, len, Local::int32(i as i32));
        if matches!(*name, "isKeyObject" | "isCryptoKey") {
            // node: defined with ObjectDefineProperties (not writable, not configurable).
            cx.define_property_or_throw(
                o,
                *name,
                PropertyDescriptor::data(f.into(), false, true, false),
            )?;
        } else {
            cx.create_data_property_or_throw(o, *name, f)?;
        }
    }
    Ok(o)
}

/// The exports of `node:util`: runs `lib/util.js`.
pub(crate) fn make_util<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let rec = inspect::record(cx)?;
    let types = get(cx, k, "node:util/types")?;
    let process = get(cx, k, "node:process")?;
    let timers = get(cx, k, "node:timers")?;
    let f = run_lib(cx, "node:util", include_str!("lib/util.js"))?;
    let n = cx.new_object();
    let insp = cx.get(rec, "inspect")?;
    cx.create_data_property_or_throw(n, "inspect", insp)?;
    let errors = cx.get(rec, "errors")?;
    cx.create_data_property_or_throw(n, "errors", errors)?;
    cx.create_data_property_or_throw(n, "types", types)?;
    cx.create_data_property_or_throw(n, "process", process)?;
    cx.create_data_property_or_throw(n, "timers", timers)?;
    // (from the record: a program can have written the globals)
    let encoding = get(cx, k, crate::web::ENCODING)?;
    for name in ["TextDecoder", "TextEncoder"] {
        let class = cx.get_v(encoding, name)?;
        cx.create_data_property_or_throw(n, name, class)?;
    }
    let fns: [(&str, u32, ep9_vm::HostFn); 5] = [
        ("format", 0, util_format),
        ("formatWithOptions", 1, util_format_with_options),
        ("markPromiseAsHandled", 1, mark_promise_as_handled),
        ("comparisons", 0, comparisons),
        ("parseEnv", 1, super::dotenv::parse_env),
    ];
    for (name, len, h) in fns {
        let func = cx.new_builtin_closure(h, name, len, k);
        cx.create_data_property_or_throw(n, name, func)?;
    }
    let debug = match std::env::var_os("NODE_DEBUG") {
        Some(v) => cx.new_string(&v.to_string_lossy())?.into(),
        None => Local::undefined(),
    };
    cx.create_data_property_or_throw(n, "nodeDebug", debug)?;
    cx.call(f, Local::undefined(), &[n.into()])
}

/// The exports of `node:sys`: those of `node:util`, with node's DEP0025 warning (once: the
/// module is made once).
pub(crate) fn make_sys<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let util = get(cx, k, "node:util")?;
    let process = get(cx, k, "node:process")?;
    let emit = cx.get_v(process, "emitWarning")?;
    let msg = cx.new_string("sys is deprecated. Use util instead.")?;
    let ty = cx.new_string("DeprecationWarning")?;
    let code = cx.new_string("DEP0025")?;
    cx.call(emit, process, &[msg.into(), ty.into(), code.into()])?;
    Ok(util)
}

/// Throws node's ERR_INVALID_ARG_TYPE (the builder of `lib/inspect.js`).
fn invalid_arg_type<'s>(cx: &mut Cx<'s>, name: &str, want: &str, v: Local<'s>) -> Throw {
    let made = (|| -> JsResult<Local<'s>> {
        let rec = inspect::record(cx)?;
        let errors = cx.get(rec, "errors")?;
        let f = cx.get_v(errors, "invalidArgType")?;
        let n = cx.new_string(name)?;
        let w = cx.new_string(want)?;
        cx.call(f, Local::undefined(), &[n.into(), w.into(), v])
    })();
    match made {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

/// `util.inspect(value, opts)` (node's legacy form too: `(value, showHidden, depth, colors)`).
/// Also `n.inspect` of `web/lib/url.js`.
pub(crate) fn util_inspect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = Options::from_call(cx, args.len(), args.get(1), args.get(2), args.get(3))?;
    let text = inspect::inspect_with(cx, args.get(0), &o)?;
    Ok(cx.new_string(&text)?.into())
}

/// `util.format(...args)`.
fn util_format<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = console::format_with(cx, None, &args, 0)?;
    Ok(cx.new_string(&text)?.into())
}

/// `util.formatWithOptions(inspectOptions, ...args)`: node's
/// `validateObject(inspectOptions, 'inspectOptions', kValidateObjectAllowArray)` (an object or
/// an array; not null, not a function).
fn util_format_with_options<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let opts = args.get(0);
    let Some(o) = opts.as_object().filter(|_| !opts.is_callable()) else {
        return Err(invalid_arg_type(cx, "inspectOptions", "Object", opts));
    };
    let text = console::format_with(cx, Some(o), &args, 1)?;
    Ok(cx.new_string(&text)?.into())
}

/// `util.markPromiseAsHandled(promise)`: PerformPromiseThen with a reject handler that does
/// nothing and no result promise sets `[[PromiseIsHandled]]` (node's C++ sets the flag only;
/// ep9 adds a reaction that does nothing; the spec asserts that a reaction with no result
/// promise does not throw, so the reject handler is a function, not empty).
fn mark_promise_as_handled<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let p = args.get(0);
    match p.as_object().filter(|_| cx.is_promise(p)) {
        Some(o) => {
            let noop = cx.new_builtin_closure(nothing, "", 1, Local::undefined());
            cx.perform_promise_then(o, Local::undefined(), noop, None);
            Ok(Local::undefined())
        }
        None => Err(invalid_arg_type(cx, "promise", "Promise", p)),
    }
}

/// A host function that does nothing (the reject handler of `markPromiseAsHandled`).
fn nothing<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// `n.comparisons()`: the record of `lib/comparisons.js`, made at the first call.
pub(super) fn comparisons<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    get(cx, k, COMPARISONS)
}

/// One `util.types` check; the closure data is its row in [`TYPES`].
fn type_check<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let row = cx.closure_data(args.callee()).as_int32().unwrap_or(-1);
    let name = usize::try_from(row)
        .ok()
        .and_then(|i| TYPES.get(i))
        .map_or("", |(n, _)| *n);
    Ok(Local::boolean(check(cx, name, args.get(0))?))
}

/// The check `name` of `v`.
fn check<'s>(cx: &mut Cx<'s>, name: &str, v: Local<'s>) -> JsResult<bool> {
    let Some(o) = v.as_object() else {
        return Ok(false);
    };
    if let Some(row) = element_row(name) {
        return Ok(cx.typed_array_element(o) == Some(row));
    }
    let class = cx.object_class(o);
    let boxed = cx.primitive_data(o);
    Ok(match name {
        "isArgumentsObject" => is_arguments_like(cx, o)?,
        "isArrayBuffer" => cx.is_array_buffer(o),
        "isSharedArrayBuffer" => cx.is_shared_array_buffer(o),
        "isAnyArrayBuffer" => cx.is_array_buffer(o) || cx.is_shared_array_buffer(o),
        "isAsyncFunction" => function_kind(cx, o)?.is_async,
        "isGeneratorFunction" => function_kind(cx, o)?.is_generator,
        "isGeneratorObject" => is_generator_like(cx, o)?,
        "isModuleNamespaceObject" => is_namespace_like(cx, o)?,
        "isDate" => class == Some(ObjectClass::Date),
        "isMap" => class == Some(ObjectClass::Map),
        "isSet" => class == Some(ObjectClass::Set),
        "isMapIterator" => class == Some(ObjectClass::MapIterator),
        "isSetIterator" => class == Some(ObjectClass::SetIterator),
        "isRegExp" => class == Some(ObjectClass::RegExp),
        "isWeakMap" => class == Some(ObjectClass::WeakMap),
        "isWeakSet" => class == Some(ObjectClass::WeakSet),
        "isPromise" => cx.is_promise(o),
        "isProxy" => cx.is_proxy(o),
        "isNativeError" => cx.is_error(o),
        "isNumberObject" => boxed.is_some_and(|p| p.is_number()),
        "isStringObject" => boxed.is_some_and(|p| p.is_string()),
        "isBooleanObject" => boxed.is_some_and(|p| p.is_bool()),
        "isBigIntObject" => boxed.is_some_and(|p| cx.type_of(p) == "bigint"),
        "isSymbolObject" => inspect::is_symbol_object(cx, o)?,
        "isBoxedPrimitive" => boxed.is_some() || inspect::is_symbol_object(cx, o)?,
        "isDataView" => cx.is_data_view(o),
        "isTypedArray" => cx.typed_array_element(o).is_some(),
        // isExternal, isKeyObject, isCryptoKey.
        _ => false,
    })
}

/// The kind of the function `o` from its source text (none for a host, bound or proxy
/// function).
fn function_kind<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<inspect::FunctionKind> {
    if cx.is_proxy(o) {
        return Ok(inspect::FunctionKind::default());
    }
    match cx.function_source_text(o)? {
        Some(s) => {
            let text = cx.to_rust_string(s)?;
            Ok(inspect::function_kind(&text))
        }
        None => Ok(inspect::FunctionKind::default()),
    }
}

/// An own property `key` of `o` read with no trap and no getter (a proxy has none here).
fn own<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: &str,
) -> JsResult<Option<PropertyDescriptor<'s>>> {
    cx.get_own_property(o, key)
}

/// Near form of V8's IsJSArgumentsObject (G): see the module table.
fn is_arguments_like<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    if cx.is_proxy(o) || o.is_callable() || cx.is_array(o) {
        return Ok(false);
    }
    let not_enum = |d: &PropertyDescriptor<'s>| d.enumerable == Some(false);
    let Some(len) = own(cx, o, "length")? else {
        return Ok(false);
    };
    if !not_enum(&len) || len.value.is_none() {
        return Ok(false);
    }
    let Some(callee) = own(cx, o, "callee")? else {
        return Ok(false);
    };
    if !not_enum(&callee) {
        return Ok(false);
    }
    let callee_ok = match (callee.value, callee.get) {
        (Some(_), _) => true,
        (None, Some(g)) => {
            let thrower = cx.intrinsic(IntrinsicId::ThrowTypeError);
            cx.is_strictly_equal(g, thrower)
        }
        _ => false,
    };
    if !callee_ok {
        return Ok(false);
    }
    let symbol = cx.intrinsic(IntrinsicId::Symbol);
    let iter = cx.get(symbol, "iterator")?;
    let key = cx.to_property_key(iter)?;
    let it = cx.get_own_property(o, key)?;
    Ok(it.is_some_and(|d| d.enumerable == Some(false) && d.value.is_some()))
}

/// Near form of V8's IsJSGeneratorObject (G): see the module table.
fn is_generator_like<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    if cx.is_proxy(o) || o.is_callable() {
        return Ok(false);
    }
    let gen_proto = cx.intrinsic(IntrinsicId::GeneratorPrototype);
    let async_proto = cx.intrinsic(IntrinsicId::AsyncGeneratorPrototype);
    let mut p = o;
    for _ in 0..10_000 {
        match cx.get_prototype_of(p)?.as_object() {
            Some(next) => {
                if cx.is_strictly_equal(next, gen_proto) || cx.is_strictly_equal(next, async_proto)
                {
                    return Ok(true);
                }
                // The next step would run a getPrototypeOf trap (user code); node's check runs
                // none, and an object with a proxy on its chain is no generator object.
                if cx.is_proxy(next) {
                    return Ok(false);
                }
                p = next;
            }
            None => return Ok(false),
        }
    }
    Ok(false)
}

/// Near form of V8's IsJSModuleNamespace (G): see the module table.
fn is_namespace_like<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    if cx.is_proxy(o) || o.is_callable() {
        return Ok(false);
    }
    if !cx.get_prototype_of(o)?.is_null() || cx.is_extensible(o)? {
        return Ok(false);
    }
    let symbol = cx.intrinsic(IntrinsicId::Symbol);
    let tag = cx.get(symbol, "toStringTag")?;
    let key = cx.to_property_key(tag)?;
    let Some(d) = cx.get_own_property(o, key)? else {
        return Ok(false);
    };
    let is_module = match d.value.and_then(|v| v.as_string()) {
        Some(s) => cx.to_rust_string(s)? == "Module",
        None => false,
    };
    Ok(is_module
        && d.writable == Some(false)
        && d.enumerable == Some(false)
        && d.configurable == Some(false))
}

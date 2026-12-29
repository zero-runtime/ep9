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
// Ported for ep9 from Node.js lib/util.js, lib/internal/util.js, lib/internal/util/inspect.js,
// lib/internal/util/debuglog.js, lib/internal/util/colors.js, lib/internal/tty.js and
// lib/internal/util/types.js (v24.22.1). MIT (THIRD-PARTY-LICENSE, "Node.js").

//! `node:util`, `node:util/types`, `node:sys` and the records `ep9:inspect` and `ep9:colors`
//! (all Rust host functions on `HostTable`; `lib/util.js`, `lib/inspect.js` and `lib/colors.js`
//! are gone). `K.mods["ep9:comparisons"]` (`assert/compare.rs`, Rust) is loaded lazily on the
//! first `util.isDeepStrictEqual` call.
//!
//! ```text
//!  require("node:util") ─► make_util ─► HostTable ("node:util") + one util_record (22 slots)
//!       inspect         ◄─ K.mods["ep9:inspect"]  ◄─ util/inspect_glue.rs (colors, styles, defaults)
//!       types           ◄─ K.mods["node:util/types"] ◄─ util/types.rs (HostTable, 43 checks)
//!       TextDecoder/Enc ◄─ K.mods["ep9:encoding"]
//!       comparisons     ─► lazy K.mods["ep9:comparisons"] on first isDeepStrictEqual
//!  ep9:colors           ◄─ util/colors.rs (getColorDepth, hasColors; used by tty, process, util)
//! ```
//!
//! Nothing here runs at startup: each object is made at its first use.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod colors;
pub(super) mod inspect_glue;
mod text;
mod types;
mod wrap;

use ep9_vm::{
    Args, Cx, HostFn, HostMember, HostTable, IntrinsicId, JsArray, JsObject, JsResult, JsStr,
    Local, ObjectClass, PropAttrs, PropertyDescriptor,
};

use super::buffer::check::old_kind;
use super::inspect::{self, Options};
use super::{console, dotenv, errors, get, shared};

pub(crate) use colors::make_colors;
pub(crate) use inspect_glue::make_inspect_record;
pub(crate) use types::types_object;

/// The `K.mods` key of the record of `lib/comparisons.js`. Not a module id.
pub(crate) const COMPARISONS: &str = "ep9:comparisons";

/// Slots of the shared `util_record` (a JS array record, closure data of `node:util` functions).
pub(super) mod slot {
    pub(super) const KEEP: u64 = 0;
    pub(super) const PROCESS: u64 = 1;
    pub(super) const INSPECT: u64 = 2;
    pub(super) const TYPES: u64 = 3;
    pub(super) const TEXT_DECODER: u64 = 4;
    pub(super) const TEXT_ENCODER: u64 = 5;
    pub(super) const EXTEND: u64 = 6;
    pub(super) const IS_ARRAY: u64 = 7;
    pub(super) const SYM_PROMISIFY_CUSTOM: u64 = 8;
    pub(super) const SYM_PROMISIFY_ARGS: u64 = 9;
    pub(super) const CODES_WARNED: u64 = 10;
    pub(super) const DEBUG_IMPLS: u64 = 11;
    pub(super) const DEBUG_NOOP: u64 = 12;
    pub(super) const NODE_DEBUG: u64 = 13;
    pub(super) const DEEP_EQUAL: u64 = 14;
    pub(super) const STYLE_CACHE: u64 = 15;
    pub(super) const KEY_VALIDATE_STREAM: u64 = 16;
    pub(super) const KEY_NO_DEPRECATION: u64 = 17;
    pub(super) const KEY_LENGTH: u64 = 18;
    pub(super) const KEY_NAME: u64 = 19;
    pub(super) const KEY_PROTOTYPE: u64 = 20;
    pub(super) const KEY_MODIFY_PROTOTYPE: u64 = 21;
    pub(super) const FN_BIND: u64 = 22;
    pub(super) const OBJECT_KEYS: u64 = 23;
    pub(super) const STR_TO_UPPER: u64 = 24;
}

old_kind! {
    util_inspect_fn => util_inspect_steps;
    util_format_fn => util_format_steps;
    util_format_with_options_fn => util_format_with_options_steps;
    mark_promise_as_handled_fn => mark_promise_as_handled_steps;
    parse_env_fn => parse_env_steps;
    inherits_fn => inherits;
    extend_inner_fn => extend_inner;
}

/// Defines a constructible function member with `{writable, enumerable, configurable}` attributes.
#[inline(never)]
pub(super) fn old<'t>(
    t: &'t mut HostTable,
    key: &'static str,
    length: u32,
    f: HostFn,
) -> &'t mut HostMember {
    t.method(key, length, f).attrs(PropAttrs::ALL).constructs()
}

/// Attaches a fresh `{ constructor: func }` prototype (`w--`) to a constructible host function,
/// matching a JS `function` declaration in node.
pub(super) fn attach_prototype<'s>(cx: &mut Cx<'s>, func: Local<'s, JsObject>) -> JsResult<()> {
    let k_proto = cx.key("prototype");
    let k_ctor = cx.key("constructor");
    attach_prototype_keys(cx, func, k_proto, k_ctor)
}

/// [`attach_prototype`] reusing pre-interned `"prototype"` and `"constructor"` keys.
pub(super) fn attach_prototype_keys<'s>(
    cx: &mut Cx<'s>,
    func: Local<'s, JsObject>,
    k_proto: Local<'s, ep9_vm::JsKey>,
    k_ctor: Local<'s, ep9_vm::JsKey>,
) -> JsResult<()> {
    let proto = cx.new_object();
    cx.define_property_or_throw(
        proto,
        k_ctor,
        PropertyDescriptor::data(func.into(), true, false, true),
    )?;
    cx.define_property_or_throw(
        func,
        k_proto,
        PropertyDescriptor::data(proto.into(), true, false, false),
    )
}

fn util_exports(t: &mut HostTable) {
    t.file("node:util");
    t.item("_extend", slot::EXTEND as u32).attrs(PropAttrs::ALL);
    old(t, "callbackify", 1, wrap::callbackify_fn);
    old(t, "debug", 2, wrap::debuglog_fn).named("debuglog");
    t.same("debuglog", "debug").attrs(PropAttrs::ALL);
    old(t, "deprecate", 3, wrap::deprecate_fn);
    old(t, "format", 0, util_format_fn);
    old(t, "styleText", 3, text::style_text_fn);
    old(t, "formatWithOptions", 1, util_format_with_options_fn);
    old(t, "inherits", 2, inherits_fn);
    t.item("inspect", slot::INSPECT as u32)
        .attrs(PropAttrs::ALL);
    t.item("isArray", slot::IS_ARRAY as u32)
        .attrs(PropAttrs::ALL);
    t.method("isDeepStrictEqual", 3, is_deep_strict_equal)
        .attrs(PropAttrs::ALL);
    old(t, "markPromiseAsHandled", 1, mark_promise_as_handled_fn);
    old(t, "promisify", 1, wrap::promisify_fn);
    old(t, "stripVTControlCharacters", 1, text::strip_vt_fn);
    t.method("toUSVString", 1, to_usv_string)
        .attrs(PropAttrs::ALL);
    t.item("types", slot::TYPES as u32).attrs(PropAttrs::ALL);
    old(t, "parseEnv", 1, parse_env_fn);
    t.item("TextDecoder", slot::TEXT_DECODER as u32)
        .attrs(PropAttrs::ALL);
    t.item("TextEncoder", slot::TEXT_ENCODER as u32)
        .attrs(PropAttrs::ALL);
}

fn extend_table(t: &mut HostTable) {
    t.file("node:util");
    t.function_class("_extend", 2, extend_inner_fn);
}

/// The exports of `node:util` (all Rust host functions on `HostTable`).
pub(crate) fn make_util<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let rec = inspect::record(cx)?;
    let insp = cx.get(rec, "inspect")?;
    let types = get(cx, k, "node:util/types")?;
    let process = get(cx, k, "node:process")?;
    let timers = get(cx, k, "node:timers")?;
    // (from the record: a program can have written the globals)
    let encoding = get(cx, k, crate::web::ENCODING)?;
    let text_decoder = cx.get_v(encoding, "TextDecoder")?;
    let text_encoder = cx.get_v(encoding, "TextEncoder")?;

    let sym_custom_name = cx.new_string("nodejs.util.promisify.custom")?;
    let sym_custom = cx.symbol_for(sym_custom_name)?;
    let sym_args_name = cx.new_string("nodejs.util.promisify.args")?;
    let sym_args = cx.symbol_for(sym_args_name)?;

    let set_proto = cx.intrinsic(IntrinsicId::SetPrototype);
    let codes_warned = cx.new_collection(set_proto, ObjectClass::Set);
    let debug_impls = cx.new_object_with_proto(Local::null());
    let debug_noop = cx.new_builtin_closure(wrap::debug_noop, "noop", 0, Local::undefined());

    let node_debug = initial_node_debug(cx)?;

    let k_validate_stream = cx.key("validateStream").value();
    let k_no_deprecation = cx.key("noDeprecation").value();
    let k_length = cx.key("length").value();
    let k_name = cx.key("name").value();
    let k_prototype = cx.key("prototype").value();
    let k_modify_prototype = cx.key("modifyPrototype").value();
    let fn_bind = match inspect_glue::builtin_host_fn(IntrinsicId::FunctionPrototype, "bind") {
        Some((f, len)) => cx
            .new_builtin_closure(f, "bind", len, Local::undefined())
            .into(),
        None => {
            let fp = cx.intrinsic(IntrinsicId::FunctionPrototype);
            cx.get(fp, "bind")?
        }
    };

    let object_keys = match inspect_glue::builtin_host_fn(IntrinsicId::Object, "keys") {
        Some((f, len)) => cx
            .new_builtin_closure(f, "keys", len, Local::undefined())
            .into(),
        None => {
            let obj = cx.intrinsic(IntrinsicId::Object);
            cx.get(obj, "keys")?
        }
    };

    let str_to_upper =
        match inspect_glue::builtin_host_fn(IntrinsicId::StringPrototype, "toUpperCase") {
            Some((f, len)) => cx
                .new_builtin_closure(f, "toUpperCase", len, Local::undefined())
                .into(),
            None => {
                let sp = cx.intrinsic(IntrinsicId::StringPrototype);
                cx.get(sp, "toUpperCase")?
            }
        };

    let util_rec = cx.new_record(&[
        k.into(),
        process,
        insp,
        types,
        text_decoder,
        text_encoder,
        Local::undefined(), // EXTEND
        Local::undefined(), // IS_ARRAY
        sym_custom.into(),
        sym_args.into(),
        codes_warned.into(),
        debug_impls.into(),
        debug_noop.into(),
        node_debug,
        Local::undefined(), // DEEP_EQUAL (lazy)
        Local::undefined(), // STYLE_CACHE (lazy)
        k_validate_stream,
        k_no_deprecation,
        k_length,
        k_name,
        k_prototype,
        k_modify_prototype,
        fn_bind,
        object_keys,
        str_to_upper,
    ]);

    // `util._extend`: deprecated wrapper around `_extend`.
    let raw_extend = cx.new_host_class(extend_table, util_rec, None)?;
    let extend_msg =
        cx.new_string("The `util._extend` API is deprecated. Please use Object.assign() instead.")?;
    let extend_code = cx.new_string("DEP0060")?;
    let dep_extend = wrap::internal_deprecate(
        cx,
        util_rec,
        raw_extend.into(),
        extend_msg.into(),
        extend_code.into(),
        true,
    )?;
    set_slot(cx, util_rec, slot::EXTEND, dep_extend)?;

    // `util.isArray`: deprecated wrapper around built-in `Array.isArray`.
    let array_is_array = builtin_array_is_array(cx)?;
    let is_array_msg = cx.new_string(
        "The `util.isArray` API is deprecated. Please use `Array.isArray()` instead.",
    )?;
    let is_array_code = cx.new_string("DEP0044")?;
    let dep_is_array = wrap::internal_deprecate(
        cx,
        util_rec,
        array_is_array,
        is_array_msg.into(),
        is_array_code.into(),
        true,
    )?;
    set_slot(cx, util_rec, slot::IS_ARRAY, dep_is_array)?;

    let exports = cx.new_object();
    cx.define_host_members(exports, util_exports, util_rec)?;

    // Attach `.prototype` (`w--`) to the 11 constructible module exports (`debug` === `debuglog`).
    let k_proto_key = cx.key("prototype");
    let k_ctor_key = cx.key("constructor");
    for name in [
        "callbackify",
        "debug",
        "deprecate",
        "format",
        "styleText",
        "formatWithOptions",
        "inherits",
        "markPromiseAsHandled",
        "parseEnv",
        "promisify",
        "stripVTControlCharacters",
    ] {
        if let Some(f) = cx.get(exports, name)?.as_object() {
            attach_prototype_keys(cx, f, k_proto_key, k_ctor_key)?;
        }
    }

    // `promisify.custom = Symbol.for('nodejs.util.promisify.custom')`.
    if let Some(promisify_obj) = cx.get(exports, "promisify")?.as_object() {
        cx.create_data_property_or_throw(promisify_obj, "custom", sym_custom)?;
    }

    // Install `util.promisify.custom` getters on `setTimeout` and `setImmediate`.
    let custom_key = cx.to_property_key(sym_custom)?;
    wrap::install_timer_promisify(cx, k, timers, custom_key)?;

    Ok(exports.into())
}

/// Reads the initial `NODE_DEBUG` environment variable (respecting worker custom `env`).
/// OS `std::env` is case-insensitive on Windows (matching node), while Worker custom `env`
/// objects are always case-sensitive (`NODE_DEBUG` only) on every OS.
fn initial_node_debug<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let found = match shared(cx)?.workers.env() {
        Some(pairs) => pairs
            .iter()
            .rev()
            .find(|(name, _)| name == "NODE_DEBUG")
            .map(|(_, val)| val.clone()),
        None => std::env::var_os("NODE_DEBUG").map(|v| v.to_string_lossy().into_owned()),
    };
    match found {
        Some(s) if !s.is_empty() => Ok(cx.new_string(&s)?.into()),
        _ => Ok(Local::undefined()),
    }
}

/// Built-in `Array.isArray` (keeps the intrinsic identity if unmodified, else a clean host
/// closure from `ep9_builtins::TABLE` so pre-require monkeypatching cannot hijack `util.isArray`).
fn builtin_array_is_array<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let arr = cx.intrinsic(IntrinsicId::Array);
    let current = cx.get(arr, "isArray")?;
    if let Some((host, len)) = inspect_glue::builtin_host_fn(IntrinsicId::Array, "isArray") {
        if cx.runs_host(current, host) {
            return Ok(current);
        }
        return Ok(cx
            .new_builtin_closure(host, "isArray", len, Local::undefined())
            .into());
    }
    Ok(current)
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

/// The record of `assert/compare.rs` (`K.mods["ep9:comparisons"]`).
pub(crate) fn make_comparisons<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    super::assert::make_comparisons(cx)
}

// ---- direct exports -----------------------------------------------------------------------------

/// `util.inspect(value, opts)` (node's legacy form too: `(value, showHidden, depth, colors)`).
/// Also `n.inspect` of the files in `lib/`.
pub(crate) fn util_inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    util_inspect_steps(cx, this, args)
}

fn util_inspect_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let o = Options::from_call(cx, args.len(), args.get(1), args.get(2), args.get(3))?;
    Ok(inspect::inspect_with_js(cx, args.get(0), &o)?.into())
}

/// `util.format(...args)`.
pub(super) fn util_format<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    util_format_steps(cx, this, args)
}

fn util_format_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let text = console::format_with(cx, None, &args, 0)?;
    Ok(cx.new_string(&text)?.into())
}

/// `util.formatWithOptions(inspectOptions, ...args)`: node's
/// `validateObject(inspectOptions, 'inspectOptions', kValidateObjectAllowArray)`.
fn util_format_with_options_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let opts = args.get(0);
    let Some(o) = opts.as_object().filter(|_| !opts.is_callable()) else {
        return Err(errors::invalid_arg_type(
            cx,
            &"inspectOptions".into(),
            &["Object".into()],
            opts,
        ));
    };
    let text = console::format_with(cx, Some(o), &args, 1)?;
    Ok(cx.new_string(&text)?.into())
}

/// `util.markPromiseAsHandled(promise)`.
fn mark_promise_as_handled_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let p = args.get(0);
    match p.as_object().filter(|_| cx.is_promise(p)) {
        Some(o) => {
            let noop = cx.new_builtin_closure(nothing, "", 1, Local::undefined());
            cx.perform_promise_then(o, Local::undefined(), noop, None);
            Ok(Local::undefined())
        }
        None => Err(errors::invalid_arg_type(
            cx,
            &"promise".into(),
            &["Promise".into()],
            p,
        )),
    }
}

fn nothing<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

fn parse_env_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    dotenv::parse_env(cx, this, args, Local::undefined())
}

/// `util.inherits(ctor, superCtor)` (`lib/util.js`).
fn inherits<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let ctor = args.get(0);
    let super_ctor = args.get(1);
    if ctor.is_undefined_or_null() {
        return Err(errors::invalid_arg_type(
            cx,
            &"ctor".into(),
            &["Function".into()],
            ctor,
        ));
    }
    if super_ctor.is_undefined_or_null() {
        return Err(errors::invalid_arg_type(
            cx,
            &"superCtor".into(),
            &["Function".into()],
            super_ctor,
        ));
    }
    let super_proto = cx.get_v(super_ctor, "prototype")?;
    if super_proto.is_undefined() {
        // Node evaluates `superCtor.prototype` again when building `ERR_INVALID_ARG_TYPE`.
        let actual = cx.get_v(super_ctor, "prototype")?;
        return Err(errors::invalid_arg_type(
            cx,
            &"superCtor.prototype".into(),
            &["Object".into()],
            actual,
        ));
    }
    let Some(ctor_obj) = ctor.as_object() else {
        return Err(cx.throw_type_error("Object.defineProperty called on non-object"));
    };
    cx.define_property_or_throw(
        ctor_obj,
        "super_",
        PropertyDescriptor::data(super_ctor, true, false, true),
    )?;
    let ctor_proto = cx.get(ctor_obj, "prototype")?;
    // Node reads `superCtor.prototype` again as the 2nd argument of `ObjectSetPrototypeOf`.
    let super_proto2 = cx.get_v(super_ctor, "prototype")?;
    // `ObjectSetPrototypeOf(ctor.prototype, superCtor.prototype)` (§20.1.2.21):
    // 1. RequireObjectCoercible(O) throws for null/undefined; 2. proto must be Object or null;
    // 3. primitive O returns O without throwing.
    if ctor_proto.is_undefined_or_null() {
        return Err(cx.throw_type_error("Object.setPrototypeOf called on null or undefined"));
    }
    if !super_proto2.is_object() && !super_proto2.is_null() {
        let shown = cx.display(super_proto2);
        return Err(cx.throw_type_error(&format!(
            "Object prototype may only be an Object or null: {shown}"
        )));
    }
    if let Some(ctor_proto_obj) = ctor_proto.as_object()
        && !cx.set_prototype_of(ctor_proto_obj, super_proto2)?
    {
        return Err(cx.throw_type_error("Could not set prototype"));
    }
    Ok(Local::undefined())
}

/// `util._extend(target, source)` inner function (`lib/util.js`): copies own enumerable string
/// keys in reverse order (`while (i--)`), matching node.
fn extend_inner<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let target = args.get(0);
    let source = args.get(1);
    if source.is_null() || !source.is_object() || source.is_callable() {
        return Ok(target);
    }
    let Some(source_obj) = source.as_object() else {
        return Ok(target);
    };
    let util_rec = util_record_of(cx, &args)?;
    let object_keys = cx
        .dense_element(util_rec, slot::OBJECT_KEYS)
        .unwrap_or(Local::undefined());
    let keys = cx.call(object_keys, Local::undefined(), &[source])?;
    let mut i = cx.array_length(keys).unwrap_or(0);
    if let Some(arr) = keys.as_array() {
        while i > 0 {
            i -= 1;
            let k = cx.dense_element(arr, i).unwrap_or(Local::undefined());
            let key = cx.to_property_key(k)?;
            let v = cx.get(source_obj, key)?;
            cx.put(target, key, v)?;
        }
    }
    Ok(target)
}

/// `util.isDeepStrictEqual(a, b, skipPrototype)`: loads `ep9:comparisons` lazily on first call.
fn is_deep_strict_equal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let util_rec = util_record_of(cx, &args)?;
    let f = match cx.dense_element(util_rec, slot::DEEP_EQUAL) {
        Some(f) if !f.is_undefined() => f,
        _ => {
            let Some(k) = cx
                .dense_element(util_rec, slot::KEEP)
                .and_then(|v| v.as_object())
            else {
                return Err(cx.throw_type_error("ep9_rt: util keep table missing"));
            };
            let comp = get(cx, k, COMPARISONS)?;
            let f = cx.get_v(comp, "isDeepStrictEqual")?;
            set_slot(cx, util_rec, slot::DEEP_EQUAL, f)?;
            f
        }
    };
    cx.call(
        f,
        Local::undefined(),
        &[args.get(0), args.get(1), args.get(2)],
    )
}

/// `util.toUSVString(input)` (`lib/util.js`): `String.prototype.toWellFormed(`${input}`)`.
fn to_usv_string<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = cx.to_string(args.get(0))?;
    if cx.string_is_well_formed(s) {
        return Ok(s.into());
    }
    let flat = cx.flatten(s)?;
    match cx.json_units(flat) {
        JsStr::Latin1(_) => Ok(s.into()),
        JsStr::Utf16(units) => {
            let mut out: Vec<u16> = Vec::with_capacity(units.len());
            let mut i = 0usize;
            while i < units.len() {
                let u = match units.get(i) {
                    Some(&x) => x,
                    None => break,
                };
                if (0xD800..=0xDBFF).contains(&u) {
                    if let Some(&low) = units.get(i + 1)
                        && (0xDC00..=0xDFFF).contains(&low)
                    {
                        out.push(u);
                        out.push(low);
                        i += 2;
                        continue;
                    }
                    out.push(0xFFFD);
                } else if (0xDC00..=0xDFFF).contains(&u) {
                    out.push(0xFFFD);
                } else {
                    out.push(u);
                }
                i += 1;
            }
            Ok(cx.new_string_utf16(&out)?.into())
        }
    }
}

// ---- shared helpers and validators --------------------------------------------------------------

pub(super) fn util_record_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsArray>> {
    cx.closure_data(args.callee())
        .as_array()
        .ok_or_else(|| cx.throw_type_error("ep9_rt: util record missing"))
}

/// Writes `v` into slot `i` of an internal dense record array, falling back to
/// `create_data_property_index_or_throw` when dense fast paths are off
/// (`Cx::set_human_fast_paths(false)`).
#[inline(never)]
pub(super) fn set_slot<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s, JsArray>,
    i: u64,
    v: Local<'s>,
) -> JsResult<()> {
    if !cx.set_dense_item(rec, i, v) {
        cx.create_data_property_index_or_throw(rec, i, v)?;
    }
    Ok(())
}

/// Returns the ASCII bytes of a flattened `JsStr` (including UTF-16 slices of two-byte strings
/// whose code units are all ASCII `<= 0x7f` and fit in `buf`), avoiding storage-dependent
/// divergence between equal JS strings.
pub(super) fn ascii_slice<'a>(s: JsStr<'a>, buf: &'a mut [u8; 32]) -> Option<&'a [u8]> {
    match s {
        JsStr::Latin1(bytes) => Some(bytes),
        JsStr::Utf16(units) => {
            if units.len() > buf.len() {
                return None;
            }
            for (dst, &u) in buf.iter_mut().zip(units.iter()) {
                if u > 0x7f {
                    return None;
                }
                *dst = u as u8;
            }
            buf.get(..units.len())
        }
    }
}

pub(super) fn str_eq<'s>(cx: &mut Cx<'s>, v: Local<'s>, target: &str) -> JsResult<bool> {
    let Some(s) = v.as_string() else {
        return Ok(false);
    };
    if cx.string_len(s) != target.len() {
        return Ok(false);
    }
    let flat = cx.flatten(s)?;
    let mut buf = [0u8; 32];
    if let Some(bytes) = ascii_slice(cx.json_units(flat), &mut buf) {
        return Ok(bytes == target.as_bytes());
    }
    Ok(cx.to_rust_string(s)? == target)
}

pub(super) fn validate_string<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    if v.is_string() {
        Ok(())
    } else {
        Err(errors::invalid_arg_type(
            cx,
            &name.into(),
            &["string".into()],
            v,
        ))
    }
}

pub(super) fn validate_function<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    if v.is_callable() {
        Ok(())
    } else {
        Err(errors::invalid_arg_type(
            cx,
            &name.into(),
            &["Function".into()],
            v,
        ))
    }
}

pub(super) fn validate_boolean<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    if v.is_bool() {
        Ok(())
    } else {
        Err(errors::invalid_arg_type(
            cx,
            &name.into(),
            &["boolean".into()],
            v,
        ))
    }
}

pub(super) fn validate_object<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    if !v.is_null() && v.is_object() && !v.is_callable() && !cx.is_array_or_throw(v)? {
        Ok(())
    } else {
        Err(errors::invalid_arg_type(
            cx,
            &name.into(),
            &["Object".into()],
            v,
        ))
    }
}

pub(super) fn validate_integer<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: &str,
    min: f64,
    max: f64,
) -> JsResult<f64> {
    let Some(n) = v.as_number() else {
        return Err(errors::invalid_arg_type(
            cx,
            &name.into(),
            &["number".into()],
            v,
        ));
    };
    if !n.is_finite() || n.trunc() != n {
        return Err(errors::out_of_range(cx, &name.into(), "an integer", v));
    }
    if n < min || n > max {
        let lo = cx.to_rust_string(Local::number(min))?;
        let hi = cx.to_rust_string(Local::number(max))?;
        let range = format!(">= {lo} && <= {hi}");
        return Err(errors::out_of_range(cx, &name.into(), &range, v));
    }
    Ok(n)
}

pub(super) fn validate_one_of<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: &str,
    allowed: Local<'s, JsArray>,
) -> JsResult<()> {
    let mut shown = String::from("must be one of: ");
    let mut i = 0u64;
    while let Some(one) = cx.dense_element(allowed, i) {
        if cx.is_strictly_equal(one, v) {
            return Ok(());
        }
        let quote = if one.is_string() { "'" } else { "" };
        let text = match one.as_symbol() {
            Some(sym) => cx.descriptive_string(sym)?.into(),
            None => one,
        };
        let text = cx.to_rust_string(text)?;
        if i > 0 {
            shown.push_str(", ");
        }
        shown.extend([quote, &text, quote]);
        i += 1;
    }
    Err(errors::invalid_arg_value(
        cx,
        &name.into(),
        v,
        &shown.as_str().into(),
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use crate::options::{Entry, EntryKind, RuntimeOptions, Stdio};
    use crate::runtime::Runtime;

    #[test]
    fn util_works_with_human_fast_paths_disabled() {
        let out: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::<u8>::new()));
        let code = String::from(
            r#"
            const util = require('node:util');
            if (typeof util._extend !== 'function') throw new Error('_extend missing');
            if (typeof util.isArray !== 'function') throw new Error('isArray missing');

            const warns = [];
            const origEmit = process.emitWarning;
            process.emitWarning = (m, t, c) => { warns.push(c || t || m); };
            try {
              const ext = util._extend({ a: 1 }, { b: 2 });
              if (ext.a !== 1 || ext.b !== 2) throw new Error('_extend failed');
              if (!util.isArray([1, 2]) || util.isArray({})) throw new Error('isArray failed');

              const d = util.deprecate((x) => x + 1, 'm', 'DEP_HFP_1');
              if (d(1) !== 2 || d(2) !== 3) throw new Error('deprecate call failed');

              let dlCalls = 0;
              const log = util.debuglog('hfp_test', () => { dlCalls++; });
              log('a');
              log('b');
              if (log.enabled !== false) throw new Error('debuglog enabled mismatch');
              if (dlCalls !== 1) throw new Error('debuglog cb called ' + dlCalls);

              const s1 = util.styleText('red', 'hi', { validateStream: false });
              const s2 = util.styleText('red', 'hi', { validateStream: false });
              if (s1 !== '\u001b[31mhi\u001b[39m' || s2 !== s1) throw new Error('styleText failed');

              if (!util.isDeepStrictEqual({ x: [1] }, { x: [1] })) throw new Error('deepEq failed');

              const d1 = globalThis.__colors.getColorDepth({ FORCE_COLOR: '1', NO_COLOR: '1' });
              const d2 = globalThis.__colors.getColorDepth({ FORCE_COLOR: '1', NO_COLOR: '1' });
              if (d1 !== 4 || d2 !== 4) throw new Error('getColorDepth failed');
            } finally {
              process.emitWarning = origEmit;
            }
            const wantWarns = 'DEP0060,DEP0044,DEP_HFP_1,Warning';
            if (warns.join(',') !== wantWarns) throw new Error('warns=' + warns.join(','));

            const p1 = util.promisify((x, cb) => {
              cb(null, x * 2);
              cb(new Error('second'));
              throw new Error('sync-after-cb');
            });
            p1(21).then(
              (v) => { print('HFP_OK:' + v); },
              (e) => { print('HFP_ERR:' + e.message); process.exitCode = 1; },
            );
            "#,
        );
        let handle = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let opts = RuntimeOptions {
                    entry: Entry::Eval {
                        code,
                        kind: EntryKind::Auto,
                    },
                    stdio: Stdio::Capture(Arc::clone(&out)),
                    ..RuntimeOptions::default()
                };
                let Ok(mut rt) = Runtime::new(opts) else {
                    return (255u8, String::from("Runtime::new failed"));
                };
                let setup = rt.isolate().with_cx(|cx| {
                    // Pre-load `process` (`node:events`) before disabling human fast paths
                    // (its first-load record setup uses unchecked `set_dense_item`).
                    let g = cx.global();
                    let _ = cx.get(g, "process")?;
                    cx.set_human_fast_paths(false);
                    let k = crate::keep::of_global(cx)?;
                    let colors = crate::node::get(cx, k, "ep9:colors")?;
                    cx.create_data_property_or_throw(g, "__colors", colors)?;
                    Ok(())
                });
                if let Err(e) = setup {
                    let _ = rt.isolate().with_cx(|cx| {
                        cx.set_human_fast_paths(true);
                        Ok(())
                    });
                    return (254u8, e.message);
                }
                let rc = rt.run_main();
                let _ = rt.isolate().with_cx(|cx| {
                    cx.set_human_fast_paths(true);
                    Ok(())
                });
                let text = out
                    .lock()
                    .ok()
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_default();
                (rc, text)
            });
        let Ok(handle) = handle else {
            assert_eq!("spawn", "ok");
            return;
        };
        let Ok((rc, text)) = handle.join() else {
            assert_eq!("join", "ok");
            return;
        };
        assert_eq!(rc, 0, "stderr/stdout: {text}");
        assert_eq!(text.trim(), "HFP_OK:42");
    }
}

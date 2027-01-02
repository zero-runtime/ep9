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

pub(super) mod colors;
pub(super) mod inspect_glue;
mod mime;
mod more;
mod parse_args;
mod rate;
mod system;
mod text;
pub(super) mod types;
pub(super) mod width;
mod wrap;

use ep9_vm::{
    Args, Cx, HostFn, HostMember, HostTable, IntrinsicId, JsArray, JsObject, JsResult, JsStr,
    Local, ObjectClass, PropAttrs, PropertyDescriptor,
};

use super::buffer::check::old_kind;
use super::inspect::{self, Options};
use super::{console, dotenv, errors, get, shared};
pub(super) use text::strip_utf16 as strip_vt;

pub(crate) use colors::make_colors;
pub(super) use colors::should_colorize;
pub(crate) use inspect_glue::make_inspect_record;
pub(crate) use types::types_object;

/// The `K.mods` key of the record of `node/assert/compare.rs`. Not a module id.
pub(crate) const COMPARISONS: &str = "ep9:comparisons";

/// Slots of the shared `util_record` (a JS array record, closure data of `node:util` functions).
pub(super) mod slot {
    pub(super) const KEEP: u64 = 0;
    pub(super) const PROCESS: u64 = 1;
    pub(super) const INSPECT: u64 = 2;
    pub(super) const INSPECT_REC: u64 = 3;
    pub(super) const TYPES: u64 = 4;
    pub(super) const TEXT_DECODER: u64 = 5;
    pub(super) const TEXT_ENCODER: u64 = 6;
    pub(super) const EXTEND: u64 = 7;
    pub(super) const IS_ARRAY: u64 = 8;
    pub(super) const SYM_PROMISIFY_CUSTOM: u64 = 9;
    pub(super) const SYM_PROMISIFY_ARGS: u64 = 10;
    pub(super) const CODES_WARNED: u64 = 11;
    pub(super) const DEBUG_IMPLS: u64 = 12;
    pub(super) const DEBUG_NOOP: u64 = 13;
    pub(super) const NODE_DEBUG: u64 = 14;
    pub(super) const DEEP_EQUAL: u64 = 15;
    pub(super) const STYLE_CACHE: u64 = 16;
    pub(super) const KEY_VALIDATE_STREAM: u64 = 17;
    pub(super) const KEY_NO_DEPRECATION: u64 = 18;
    pub(super) const KEY_LENGTH: u64 = 19;
    pub(super) const KEY_NAME: u64 = 20;
    pub(super) const KEY_PROTOTYPE: u64 = 21;
    pub(super) const KEY_MODIFY_PROTOTYPE: u64 = 22;
    pub(super) const FN_BIND: u64 = 23;
    pub(super) const OBJECT_KEYS: u64 = 24;
    pub(super) const STR_TO_UPPER: u64 = 25;
    pub(super) const KEY_DEFAULTS: u64 = 26;
    pub(super) const KEY_COLORS: u64 = 27;
    pub(super) const KEY_NUM_SEP: u64 = 28;
    /// The functions and classes of the lazy names that were read.
    pub(super) const LATE: u64 = 29;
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
    let proto = cx.new_object();
    cx.define_property_or_throw(
        proto,
        "constructor",
        PropertyDescriptor::data(func.into(), true, false, true),
    )?;
    cx.define_property_or_throw(
        func,
        "prototype",
        PropertyDescriptor::data(proto.into(), true, false, false),
    )
}

fn util_exports(t: &mut HostTable) {
    t.file("node:util");
    old(t, "_errnoException", 0, more::errno_exception::<false>);
    old(
        t,
        "_exceptionWithHostPort",
        0,
        more::errno_exception::<true>,
    );
    t.item("_extend", slot::EXTEND as u32).attrs(PropAttrs::ALL);
    old(t, "callbackify", 1, wrap::callbackify_fn);
    old(t, "convertProcessSignalToExitCode", 1, more::exit_code);
    old(t, "debug", 2, wrap::debuglog_fn).named("debuglog");
    t.same("debuglog", "debug").attrs(PropAttrs::ALL);
    old(t, "deprecate", 3, wrap::deprecate_fn);
    old(t, "format", 0, util_format_fn);
    old(t, "styleText", 3, text::style_text_fn);
    old(t, "formatWithOptions", 1, util_format_with_options_fn);
    old(t, "getCallSites", 0, system::get_call_sites);
    old(t, "getSystemErrorMap", 0, system::get_system_error_map);
    old(t, "getSystemErrorName", 1, system::get_system_error_name);
    old(
        t,
        "getSystemErrorMessage",
        1,
        system::get_system_error_message,
    );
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
    lazy(
        t,
        "transferableAbortSignal",
        late::<{ Late::Signal as u8 }>,
        None,
    );
    lazy(
        t,
        "transferableAbortController",
        late::<{ Late::Controller as u8 }>,
        None,
    );
    lazy(t, "aborted", late::<{ Late::Aborted as u8 }>, None);
    t.item("types", slot::TYPES as u32).attrs(PropAttrs::ALL);
    old(t, "parseEnv", 1, parse_env_fn);
    lazy(
        t,
        "parseArgs",
        late::<{ Late::ParseArgs as u8 }>,
        Some(set_own::<0>),
    );
    t.item("TextDecoder", slot::TEXT_DECODER as u32)
        .attrs(PropAttrs::ALL);
    t.item("TextEncoder", slot::TEXT_ENCODER as u32)
        .attrs(PropAttrs::ALL);
    lazy(
        t,
        "MIMEType",
        late::<{ Late::MimeType as u8 }>,
        Some(set_own::<1>),
    );
    lazy(
        t,
        "MIMEParams",
        late::<{ Late::MimeParams as u8 }>,
        Some(set_own::<2>),
    );
    lazy(t, "diff", late::<{ Late::Diff as u8 }>, Some(set_own::<3>));
    lazy(t, "debounce", late::<{ Late::Debounce as u8 }>, None);
    lazy(t, "throttle", late::<{ Late::Throttle as u8 }>, None);
    lazy(
        t,
        "setTraceSigInt",
        late::<{ Late::TraceSigInt as u8 }>,
        Some(set_own::<4>),
    );
}

/// The names that node makes at their first read.
const OWN: [&str; 5] = [
    "parseArgs",
    "MIMEType",
    "MIMEParams",
    "diff",
    "setTraceSigInt",
];

/// An accessor of `node:util` (node's `defineLazyProperties`, which also takes a write, and its getters).
fn lazy(t: &mut HostTable, name: &'static str, get: HostFn, set: Option<HostFn>) {
    let m = match set {
        Some(set) => t.accessor(name, get, set),
        None => t.getter(name, get),
    };
    m.enumerable();
}

/// What a lazy name gives: a function that is made once, or a class.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Late {
    Signal,
    Controller,
    Aborted,
    ParseArgs,
    MimeType,
    MimeParams,
    Diff,
    Debounce,
    Throttle,
    TraceSigInt,
}

const LATE: [(&str, u32, HostFn); 10] = [
    ("transferableAbortSignal", 1, more::transferable_signal),
    (
        "transferableAbortController",
        0,
        more::transferable_controller,
    ),
    ("aborted", 2, more::aborted),
    ("parseArgs", 0, parse_args::parse_args),
    ("MIMEType", 1, nothing),
    ("MIMEParams", 0, nothing),
    ("diff", 2, more::diff),
    ("debounce", 2, rate::debounce),
    ("throttle", 3, rate::throttle),
    ("setTraceSigInt", 1, more::set_trace_sigint),
];

fn late<'s, const WHAT: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(rec) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let found = cx
        .dense_element(rec, slot::LATE)
        .and_then(|v| v.as_object());
    let made = match found {
        Some(made) => made,
        None => {
            let made = cx.new_object_with_proto(Local::null());
            set_slot(cx, rec, slot::LATE, made.into())?;
            made
        }
    };
    let Some(&(name, length, f)) = LATE.get(WHAT as usize) else {
        return Ok(Local::undefined());
    };
    let v = cx.get(made, name)?;
    if !v.is_undefined() {
        return Ok(v);
    }
    if name.starts_with("MIME") {
        let classes = mime::make(cx)?;
        for name in ["MIMEType", "MIMEParams"] {
            let class = cx.get_v(classes, name)?;
            cx.put(made, name, class)?;
        }
        return cx.get(made, name);
    }
    // (`debounce`, `throttle` and `setTraceSigInt` are functions that `new` takes; no program does that)
    let f = cx.new_builtin_closure(f, name, length, Local::undefined());
    cx.put(made, name, f)?;
    Ok(f.into())
}

/// A write to a lazy name: an own value.
fn set_own<'s, const WHAT: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let (Some(o), Some(&name)) = (this.as_object(), OWN.get(WHAT as usize)) {
        let d = PropertyDescriptor::data(args.get(0), true, true, true);
        cx.define_property_or_throw(o, name, d)?;
    }
    Ok(Local::undefined())
}

fn extend_table(t: &mut HostTable) {
    t.file("node:util");
    t.function_class("_extend", 2, extend_inner_fn);
}

/// The exports of `node:util` (all Rust host functions on `HostTable`).
/// Keeps exact Node 24.22.1 data descriptors on all exports while deferring `codes_warned`,
/// `debug_impls`, `debug_noop`, `promisify.args`, primordial closures, and `ep9:comparisons`
/// until first use. `node:process` is resolved here (already cached in normal CJS startup) so
/// post-require `EventEmitter.prototype.emit` mutations cannot break `callbackify`/`deprecate`.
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

    let node_debug = initial_node_debug(cx)?;

    let k_validate_stream = cx.key("validateStream").value();
    let k_no_deprecation = cx.key("noDeprecation").value();
    let k_length = cx.key("length").value();
    let k_name = cx.key("name").value();
    let k_prototype = cx.key("prototype").value();
    let k_modify_prototype = cx.key("modifyPrototype").value();

    let util_rec = cx.new_record(&[
        k.into(),
        process,
        insp,
        rec.into(), // INSPECT_REC
        types,
        text_decoder,
        text_encoder,
        Local::undefined(), // EXTEND
        Local::undefined(), // IS_ARRAY
        sym_custom.into(),
        Local::undefined(), // SYM_PROMISIFY_ARGS (lazy)
        Local::undefined(), // CODES_WARNED (lazy)
        Local::undefined(), // DEBUG_IMPLS (lazy)
        Local::undefined(), // DEBUG_NOOP (lazy)
        node_debug,
        Local::undefined(), // DEEP_EQUAL (lazy Cmp record)
        Local::undefined(), // STYLE_CACHE (lazy)
        k_validate_stream,
        k_no_deprecation,
        k_length,
        k_name,
        k_prototype,
        k_modify_prototype,
        Local::undefined(), // FN_BIND (lazy)
        Local::undefined(), // OBJECT_KEYS (lazy)
        Local::undefined(), // STR_TO_UPPER (lazy)
        Local::undefined(), // KEY_DEFAULTS (lazy)
        Local::undefined(), // KEY_COLORS (lazy)
        Local::undefined(), // KEY_NUM_SEP (lazy)
        Local::undefined(), // LATE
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
    // All 11 constructible module exports use `.constructs()`, so `ep9_vm`'s lazy `prototype`
    // (`exotic::is_lazy_prototype`) provides exact own `.prototype` (`w--`) on demand.
    cx.define_host_members(exports, util_exports, util_rec)?;

    // Materialize `promisify.prototype` before defining `promisify.custom` so own-key order
    // stays `['length', 'name', 'prototype', 'custom']`, matching Node 24.22.1.
    if let Some(promisify_obj) = cx.get(exports, "promisify")?.as_object() {
        let _ = cx.get(promisify_obj, "prototype")?;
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

fn format_cache<'s>(
    cx: &mut Cx<'s>,
    callee: Local<'s, ep9_vm::JsFunction>,
) -> JsResult<console::FormatCache<'s>> {
    let Some(util_rec) = cx.closure_data(callee).as_array() else {
        return Ok(console::FormatCache::none());
    };
    let inspect_rec = cx
        .dense_element(util_rec, slot::INSPECT_REC)
        .and_then(|v| v.as_object());
    let k_defaults = cx
        .dense_element(util_rec, slot::KEY_DEFAULTS)
        .and_then(|v| cx.as_key(v));
    let k_colors = cx
        .dense_element(util_rec, slot::KEY_COLORS)
        .and_then(|v| cx.as_key(v));
    let k_num_sep = cx
        .dense_element(util_rec, slot::KEY_NUM_SEP)
        .and_then(|v| cx.as_key(v));
    if let (Some(kd), Some(kc), Some(kn)) = (k_defaults, k_colors, k_num_sep) {
        return Ok(console::FormatCache::new(
            inspect_rec,
            Some(kd),
            Some(kc),
            Some(kn),
        ));
    }
    init_format_cache(cx, util_rec, inspect_rec)
}

#[cold]
#[inline(never)]
fn init_format_cache<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
    inspect_rec: Option<Local<'s, JsObject>>,
) -> JsResult<console::FormatCache<'s>> {
    let kd = cx.key("defaults");
    let kc = cx.key("colors");
    let kn = cx.key("numericSeparator");
    set_slot(cx, util_rec, slot::KEY_DEFAULTS, kd.value())?;
    set_slot(cx, util_rec, slot::KEY_COLORS, kc.value())?;
    set_slot(cx, util_rec, slot::KEY_NUM_SEP, kn.value())?;
    Ok(console::FormatCache::new(
        inspect_rec,
        Some(kd),
        Some(kc),
        Some(kn),
    ))
}

fn util_format_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let cache = format_cache(cx, args.callee())?;
    Ok(console::format_with_js(cx, None, &args, 0, cache)?.into())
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
    let cache = format_cache(cx, args.callee())?;
    Ok(console::format_with_js(cx, Some(o), &args, 1, cache)?.into())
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
    let object_keys = object_keys_of(cx, util_rec)?;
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

/// `util.isDeepStrictEqual(a, b, skipPrototype)`: loads `ep9:comparisons` lazily on first call
/// and calls `assert::is_deep_strict_equal_direct` directly in Rust without a nested JS frame.
fn is_deep_strict_equal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let util_rec = util_record_of(cx, &args)?;
    let cmp_val = match cx.dense_element(util_rec, slot::DEEP_EQUAL) {
        Some(v) if !v.is_undefined() => v,
        _ => load_cmp_record(cx, util_rec)?,
    };
    let eq = super::assert::is_deep_strict_equal_direct(
        cx,
        cmp_val,
        args.get(0),
        args.get(1),
        args.get(2),
    )?;
    Ok(Local::boolean(eq))
}

#[cold]
#[inline(never)]
fn load_cmp_record<'s>(cx: &mut Cx<'s>, util_rec: Local<'s, JsArray>) -> JsResult<Local<'s>> {
    let Some(k) = cx
        .dense_element(util_rec, slot::KEEP)
        .and_then(|v| v.as_object())
    else {
        return Err(cx.throw_type_error("ep9_rt: util keep table missing"));
    };
    let comp = get(cx, k, COMPARISONS)?;
    let f = cx.get_v(comp, "isDeepStrictEqual")?;
    let cmp_val = cx.closure_data(f);
    set_slot(cx, util_rec, slot::DEEP_EQUAL, cmp_val)?;
    Ok(cmp_val)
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

/// Lazily interns `Symbol.for("nodejs.util.promisify.args")` inside `util_rec`.
#[inline]
pub(super) fn sym_promisify_args_of<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
) -> JsResult<Local<'s>> {
    if let Some(s) = cx.dense_element(util_rec, slot::SYM_PROMISIFY_ARGS)
        && !s.is_undefined()
    {
        return Ok(s);
    }
    init_sym_promisify_args(cx, util_rec)
}

#[cold]
#[inline(never)]
fn init_sym_promisify_args<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
) -> JsResult<Local<'s>> {
    let name = cx.new_string("nodejs.util.promisify.args")?;
    let sym: Local<'s> = cx.symbol_for(name)?.into();
    set_slot(cx, util_rec, slot::SYM_PROMISIFY_ARGS, sym)?;
    Ok(sym)
}

/// Lazily allocates the `codesWarned` `Set` inside `util_rec`.
#[cold]
#[inline(never)]
pub(super) fn codes_warned_of<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
) -> JsResult<Local<'s>> {
    if let Some(s) = cx.dense_element(util_rec, slot::CODES_WARNED)
        && !s.is_undefined()
    {
        return Ok(s);
    }
    let set_proto = cx.intrinsic(IntrinsicId::SetPrototype);
    let set: Local<'s> = cx.new_collection(set_proto, ObjectClass::Set).into();
    set_slot(cx, util_rec, slot::CODES_WARNED, set)?;
    Ok(set)
}

/// Lazily allocates the null-prototype `debugImpls` map inside `util_rec`.
pub(super) fn debug_impls_of<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsObject>> {
    if let Some(o) = cx
        .dense_element(util_rec, slot::DEBUG_IMPLS)
        .and_then(|v| v.as_object())
    {
        return Ok(o);
    }
    let o = cx.new_object_with_proto(Local::null());
    set_slot(cx, util_rec, slot::DEBUG_IMPLS, o.into())?;
    Ok(o)
}

/// Lazily allocates the shared `debug_noop` closure inside `util_rec`.
pub(super) fn debug_noop_of<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
) -> JsResult<Local<'s>> {
    if let Some(f) = cx.dense_element(util_rec, slot::DEBUG_NOOP)
        && !f.is_undefined()
    {
        return Ok(f);
    }
    let f: Local<'s> = cx
        .new_builtin_closure(wrap::debug_noop, "noop", 0, Local::undefined())
        .into();
    set_slot(cx, util_rec, slot::DEBUG_NOOP, f)?;
    Ok(f)
}

#[cold]
#[inline(never)]
fn lazy_primordial<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
    slot_idx: u64,
    target: IntrinsicId,
    name: &'static str,
) -> JsResult<Local<'s>> {
    let func = match inspect_glue::builtin_host_fn(target, name) {
        Some((f, len)) => cx
            .new_builtin_closure(f, name, len, Local::undefined())
            .into(),
        None => {
            let obj = cx.intrinsic(target);
            cx.get(obj, name)?
        }
    };
    set_slot(cx, util_rec, slot_idx, func)?;
    Ok(func)
}

/// Lazily resolves primordial `Function.prototype.bind` from `ep9_builtins::TABLE`.
pub(super) fn fn_bind_of<'s>(cx: &mut Cx<'s>, util_rec: Local<'s, JsArray>) -> JsResult<Local<'s>> {
    if let Some(f) = cx.dense_element(util_rec, slot::FN_BIND)
        && !f.is_undefined()
    {
        return Ok(f);
    }
    lazy_primordial(
        cx,
        util_rec,
        slot::FN_BIND,
        IntrinsicId::FunctionPrototype,
        "bind",
    )
}

/// Lazily resolves primordial `Object.keys` from `ep9_builtins::TABLE`.
pub(super) fn object_keys_of<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
) -> JsResult<Local<'s>> {
    if let Some(f) = cx.dense_element(util_rec, slot::OBJECT_KEYS)
        && !f.is_undefined()
    {
        return Ok(f);
    }
    lazy_primordial(cx, util_rec, slot::OBJECT_KEYS, IntrinsicId::Object, "keys")
}

/// Lazily resolves primordial `String.prototype.toUpperCase` from `ep9_builtins::TABLE`.
pub(super) fn str_to_upper_of<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
) -> JsResult<Local<'s>> {
    if let Some(f) = cx.dense_element(util_rec, slot::STR_TO_UPPER)
        && !f.is_undefined()
    {
        return Ok(f);
    }
    lazy_primordial(
        cx,
        util_rec,
        slot::STR_TO_UPPER,
        IntrinsicId::StringPrototype,
        "toUpperCase",
    )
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
              if (!util.isDeepStrictEqual(new Map([['a', 1], ['b', undefined]]), new Map([['a', 1], ['b', undefined]]))) {
                throw new Error('deepEq Map eq failed');
              }
              if (util.isDeepStrictEqual(new Map([['a', 1]]), new Map([['a', 2]]))) {
                throw new Error('deepEq Map neq failed');
              }
              if (!util.isDeepStrictEqual(new Set(['a', 1]), new Set(['a', 1]))) {
                throw new Error('deepEq Set eq failed');
              }
              if (util.isDeepStrictEqual(new Set(['a']), new Set(['b']))) {
                throw new Error('deepEq Set neq failed');
              }

              const fmt1 = util.format('%s:%d:%j', 'item', 42, { a: 1, b: 'hi', c: true });
              if (fmt1 !== 'item:42:{"a":1,"b":"hi","c":true}') throw new Error('fmt1=' + fmt1);
              const fmt2 = util.format('hello', 'world', 123, -0, NaN, Infinity, true, null, undefined, Symbol('k'), 1000n);
              if (fmt2 !== 'hello world 123 -0 NaN Infinity true null undefined Symbol(k) 1000n') {
                throw new Error('fmt2=' + fmt2);
              }
              util.inspect.defaultOptions.numericSeparator = true;
              try {
                const fmtSep = util.format('%d', 1000);
                if (fmtSep !== '1_000') throw new Error('fmtSep=' + fmtSep);
                const fmtNoSep = util.formatWithOptions({ numericSeparator: false }, '%d', 1000);
                if (fmtNoSep !== '1000') throw new Error('fmtNoSep=' + fmtNoSep);
              } finally {
                util.inspect.defaultOptions.numericSeparator = false;
              }
              const circ = {}; circ.self = circ;
              if (util.format('%j', circ) !== '[Circular]') throw new Error('fmt circ failed');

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

    #[test]
    fn callbackify_survives_emit_getter_override_without_prior_process() {
        let out: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::<u8>::new()));
        let code = String::from(
            r#"
            const util = require('node:util');
            const { EventEmitter } = require('node:events');
            const origDesc = Object.getOwnPropertyDescriptor(EventEmitter.prototype, 'emit');
            Object.defineProperty(EventEmitter.prototype, 'emit', {
              get() { throw new Error('emit getter boom'); },
              configurable: true,
            });
            const cb = util.callbackify(async (x) => x * 2);
            cb(21, (err, val) => {
              Object.defineProperty(EventEmitter.prototype, 'emit', origDesc);
              if (err) {
                print('CB_ERR:' + err.message);
                process.exitCode = 1;
              } else {
                print('CB_OK:' + val);
              }
            });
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
                let rc = rt.run_main();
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
        assert_eq!(text.trim(), "CB_OK:42");
    }

    #[test]
    fn format_json_long_escaped_key_falls_back_cleanly() {
        let out: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::<u8>::new()));
        let code = String::from(
            r#"
            const util = require('node:util');
            // Key exceeds FAST_JSON_STR_CAP (1_000_000) and expands 6x under JSON escaping.
            const bigKey = '\u0000'.repeat(1_000_001);
            const obj = { [bigKey]: 1 };
            const s = util.format('%j', obj);
            if (s.length !== 1_000_001 * 6 + 6) throw new Error('len=' + s.length);
            if (!s.startsWith('{"\\u0000') || !s.endsWith('":1}')) throw new Error('bad ends');
            print('BIG_KEY_OK:' + s.length);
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
                let rc = rt.run_main();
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
        assert_eq!(text.trim(), "BIG_KEY_OK:6000012");
    }
}

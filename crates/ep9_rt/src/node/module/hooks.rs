// Ported for ep9 from Node.js lib/internal/modules/customization_hooks.js and from the parts of
// lib/internal/modules/esm/{loader,module_job,load,get_format,translators,assert}.js that a program
// with hooks can see. Read from the sources in the node v24.22.1 binary (the e2e reference node).
// MIT (THIRD-PARTY-LICENSE, "Node.js"):
//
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

//! Synchronous module customization hooks (`Module.registerHooks`) in Rust (`HostTable`, plan
//! `STD-RUST`, lane `sr-module-hooks`).
//!
//! ```text
//!  Module.registerHooks(hooks) ─► lazy HooksData record + frozen ModuleHooks instance
//!  require() / require.resolve() ─► resolve_for_cjs_with_hooks / load_source_with_hooks / load_builtin_with_hooks
//!  import() / require(esm) ─► custom::import_hook ─► link_import / link_required ─► walk()
//!       walk() runs resolve + load hooks depth-first and hands units/texts/answers to module/custom.rs;
//!       then the VM walks the graph with no JS running (rule G-5)
//!  import.meta.resolve() ─► meta_resolve ─► resolve_sync
//! ```
//!
//! Nothing in this file allocates until the first `Module.registerHooks()` call. Every JS value
//! lives in `HooksData` (`Data<'s>`), a closure record, or on the stack (H40 rule 4). No `RefCell`
//! borrow or buffer slice lives across a call into JS (H40 rule 12).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsArray, JsObject, JsResult, JsStr, JsString, Local,
    ObjectClass,
};

use super::load::{
    self, CjsResolveResult, default_load_impl_val, default_resolve_step, emplace, fields_of,
    find_longest_registered_extension, load_source,
};
use super::{
    ModuleItem, can_be_required_by_users, freeze_array, freeze_object, is_non_callable_object,
    is_url_like, k_of, normalize_requirable_id, throw_method_not_implemented,
    throw_unknown_builtin_module, throw_unknown_module_format,
};
use super::{call_js, get_prop, js_str, put_prop, rust_str, set_own_property};
use crate::keep::{self, Own};
use crate::module::custom::{self, LinkOutcome, ModuleRequest};
use crate::node::crypto::data::Data;
use crate::node::errors::{self, Code, Text, validate};
use crate::node::{self, buffer, path as node_path, path_win32, shared};
use crate::web::buffer_source;

const HOOKS_FILE: &str = "node:internal/modules/customization_hooks";

// ---- `HooksData` record layout (stored at `ModuleItem::Hooks`) ----------------------------------

#[derive(Clone, Copy)]
enum HooksItem {
    /// Back-reference to `ModuleData`.
    ModuleData = 0,
    /// `JsArray` of registered `ModuleHooks` instances with a `resolve` hook.
    ResolveHooks,
    /// `JsArray` of registered `ModuleHooks` instances with a `load` hook.
    LoadHooks,
    /// `Symbol('kModuleHooksIdKey')`.
    HookIdSym,
    /// Monotonic counter for `Symbol('module-hook-<n>')`.
    NextHookId,
    /// `ModuleHooks.prototype`.
    ModuleHooksProto,
    /// Lazy `ModuleResolveContext.prototype`.
    ResolveContextProto,
    /// Lazy template for `ModuleResolveContext`.
    ResolveContextLike,
    /// `Cx::prototype_changes()` epoch when `ResolveContextLike` was verified clean.
    ResolveContextEpoch,
    /// Lazy `ModuleLoadContext.prototype`.
    LoadContextProto,
    /// Lazy template for `ModuleLoadContext`.
    LoadContextLike,
    /// `Cx::prototype_changes()` epoch when `LoadContextLike` was verified clean.
    LoadContextEpoch,
    /// Lazy null-proto template `{ __proto__: null, url, format, importAttributes }`.
    ResolveResultLike,
    /// Lazy null-proto template `{ __proto__: null, format, responseURL, source }`.
    DefaultLoadLike,
    /// Lazy null-proto template `{ __proto__: null, url, format }`.
    PairUrlFormatLike,
    /// Lazy null-proto template `{ __proto__: null, paths, conditions }`.
    PairPathsCondsLike,
    /// Lazy plain template `{ source, format }` for CJS `defaultLoad`.
    CjsLoadResultLike,
    /// `Cx::prototype_changes()` epoch when `CjsLoadResultLike` was verified clean.
    CjsLoadResultEpoch,
    /// Lazy 7-element record of interned `JsKey` atoms for hot hook property reads.
    HotKeys,
    /// Lazy frozen array `['node', 'import', 'module-sync', ...addonConditions]`.
    ImportConditions,
    /// Lazy JS `Map`: module name -> record `[module, filename, source, format, url, resolved]`.
    CommonJs,
}

const K_URL: usize = 0;
const K_FORMAT: usize = 1;
const K_SOURCE: usize = 2;
const K_IMPORT_ATTRS: usize = 3;
const K_SHORT_CIRCUIT: usize = 4;
const K_CONDITIONS: usize = 5;
const K_PARENT_URL: usize = 6;

const HOT_KEY_NAMES: [&str; 7] = [
    "url",
    "format",
    "source",
    "importAttributes",
    "shortCircuit",
    "conditions",
    "parentURL",
];

const HOOKS_ITEMS: usize = HooksItem::CommonJs as usize + 1;

impl From<HooksItem> for u64 {
    fn from(item: HooksItem) -> u64 {
        item as u64
    }
}

/// Translated CommonJS / addon metadata handed from the ESM hook walk to `load::imported`.
pub(super) struct TranslatedCjs<'s> {
    pub(super) module: Local<'s>,
    pub(super) filename: Local<'s>,
    pub(super) source: Local<'s>,
    pub(super) format: Local<'s>,
    pub(super) url: Local<'s>,
    pub(super) resolved: bool,
}

/// Reads slot `i` of an internal `new_record` / dense array via `Cx::record_item` with fallback.
#[inline(always)]
fn rec_get<'s>(cx: &mut Cx<'s>, arr: Local<'s, JsArray>, i: usize) -> JsResult<Local<'s>> {
    if let Some(v) = cx.record_item(arr, i) {
        return Ok(v);
    }
    cx.get_index(arr, i as u64)
}

#[cold]
#[inline(never)]
fn init_hot_keys<'s>(cx: &mut Cx<'s>, hdata: Data<'s>) -> JsResult<Local<'s, JsArray>> {
    let items: [Local<'s>; 7] = [
        cx.key(HOT_KEY_NAMES[0]).into(),
        cx.key(HOT_KEY_NAMES[1]).into(),
        cx.key(HOT_KEY_NAMES[2]).into(),
        cx.key(HOT_KEY_NAMES[3]).into(),
        cx.key(HOT_KEY_NAMES[4]).into(),
        cx.key(HOT_KEY_NAMES[5]).into(),
        cx.key(HOT_KEY_NAMES[6]).into(),
    ];
    let rec = cx.new_record(&items);
    hdata.put(cx, HooksItem::HotKeys, rec)?;
    Ok(rec)
}

#[inline(never)]
fn read_hot<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    obj: Local<'s>,
    ki: usize,
) -> JsResult<Local<'s>> {
    let keys = match hdata.item(cx, HooksItem::HotKeys).as_array() {
        Some(a) => a,
        None => init_hot_keys(cx, hdata)?,
    };
    let key_v = rec_get(cx, keys, ki)?;
    if let Some(k) = cx.as_key(key_v) {
        return cx.read_prop(obj, k);
    }
    let name = HOT_KEY_NAMES.get(ki).copied().unwrap_or("");
    get_prop(cx, obj, name)
}

/// Writes `v` at `arr[i]` safely even when `Cx::set_human_fast_paths(false)` is active.
#[inline(never)]
fn set_slot<'s>(cx: &mut Cx<'s>, arr: Local<'s, JsArray>, i: u64, v: Local<'s>) -> JsResult<()> {
    if cx.set_dense_item(arr, i, v) {
        return Ok(());
    }
    cx.create_data_property_index_or_throw(arr, i, v)
}

#[inline(never)]
fn hooks_if_loaded<'s>(cx: &Cx<'s>, data: Data<'s>) -> Option<Data<'s>> {
    Data::from(data.item(cx, ModuleItem::Hooks))
}

#[inline(never)]
fn array_len(cx: &Cx<'_>, v: Local<'_>) -> u64 {
    v.as_array().and_then(|a| cx.array_length(a)).unwrap_or(0)
}

pub(super) fn has_resolve_hooks<'s>(cx: &Cx<'s>, data: Data<'s>) -> bool {
    let Some(hdata) = hooks_if_loaded(cx, data) else {
        return false;
    };
    array_len(cx, hdata.item(cx, HooksItem::ResolveHooks)) > 0
}

pub(super) fn has_load_hooks<'s>(cx: &Cx<'s>, data: Data<'s>) -> bool {
    let Some(hdata) = hooks_if_loaded(cx, data) else {
        return false;
    };
    array_len(cx, hdata.item(cx, HooksItem::LoadHooks)) > 0
}

/// Initializes `HooksData` lazily on the first `Module.registerHooks()` call: creates only
/// the hook lists, the id symbol, and `class ModuleHooks` (keeping first-use fast).
#[cold]
#[inline(never)]
fn ensure_hooks_data<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Data<'s>> {
    if let Some(hdata) = hooks_if_loaded(cx, data) {
        return Ok(hdata);
    }
    // Latch `module_hooks` once hooks are ever registered (H40:49 rules 8-9 / FIRST-CHANGE and
    // KNOWN-REQUIRE) so deregistering the last hook cannot re-enable stale fast-path entries in
    // `module/cjs.rs::again()`.
    shared(cx)?.module_hooks.set(true);
    let hdata = Data::new::<HOOKS_ITEMS>(cx);
    hdata.put(cx, HooksItem::ModuleData, data.value())?;
    let resolve_hooks = cx.new_array();
    let load_hooks = cx.new_array();
    let sym_name = js_str(cx, "kModuleHooksIdKey")?;
    let hook_id_sym = cx.new_symbol(sym_name)?;
    hdata.put(cx, HooksItem::ResolveHooks, resolve_hooks)?;
    hdata.put(cx, HooksItem::LoadHooks, load_hooks)?;
    hdata.put(cx, HooksItem::HookIdSym, hook_id_sym)?;
    hdata.put(cx, HooksItem::NextHookId, Local::int32(0))?;

    let ctor = cx.new_host_class(module_hooks_class, hdata.value(), None)?;
    let proto = get_prop(cx, ctor.into(), "prototype")?;
    hdata.put(cx, HooksItem::ModuleHooksProto, proto)?;

    data.put(cx, ModuleItem::Hooks, hdata.value())?;
    Ok(hdata)
}

fn module_data_of<'s>(cx: &mut Cx<'s>, hdata: Data<'s>) -> JsResult<Data<'s>> {
    match Data::from(hdata.item(cx, HooksItem::ModuleData)) {
        Some(data) => Ok(data),
        None => Err(cx.throw_type_error("ep9_rt: HooksData has no ModuleData")),
    }
}

// ---- `ModuleHooks` class and `registerHooks` (customization_hooks.js) ---------------------------

fn module_hooks_class(t: &mut HostTable) {
    t.file(HOOKS_FILE);
    t.class("ModuleHooks", 2, module_hooks_ctor);
    t.method("deregister", 0, module_hooks_deregister);
}

fn module_hooks_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(
            cx.throw_type_error("Class constructor ModuleHooks cannot be invoked without 'new'")
        );
    }
    let hdata = Data::of(cx, &args)?;
    let proto = get_prop(cx, nt, "prototype")?;
    let proto = if proto.is_object() {
        proto
    } else {
        hdata.item(cx, HooksItem::ModuleHooksProto)
    };
    construct_module_hooks(cx, hdata, proto, args.get(0), args.get(1)).map(Into::into)
}

#[derive(Clone, Copy)]
enum NullishKind {
    Read,
    DestructureHooks,
    DestructureResult,
}

#[cold]
#[inline(never)]
fn throw_nullish<'s>(
    cx: &mut Cx<'s>,
    is_null: bool,
    kind: NullishKind,
    prop: &str,
) -> ep9_vm::Throw {
    let what = if is_null { "null" } else { "undefined" };
    let mut msg = String::with_capacity(64 + prop.len());
    match kind {
        NullishKind::Read => {
            msg.push_str("Cannot read properties of ");
            msg.push_str(what);
            msg.push_str(" (reading '");
            msg.push_str(prop);
            msg.push_str("')");
        }
        NullishKind::DestructureHooks => {
            msg.push_str("Cannot destructure property '");
            msg.push_str(prop);
            msg.push_str("' of 'hooks' as it is ");
            msg.push_str(what);
            msg.push('.');
        }
        NullishKind::DestructureResult => {
            msg.push_str("Cannot destructure property '");
            msg.push_str(prop);
            msg.push_str("' of 'result' as it is ");
            msg.push_str(what);
            msg.push('.');
        }
    }
    cx.throw_type_error(&msg)
}

#[inline(always)]
fn check_non_nullish<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    kind: NullishKind,
    prop: &str,
) -> JsResult<()> {
    if v.is_undefined_or_null() {
        return Err(throw_nullish(cx, v.is_null(), kind, prop));
    }
    Ok(())
}

#[inline(never)]
fn construct_module_hooks<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    proto: Local<'s>,
    resolve: Local<'s>,
    load: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let next_id_v = hdata.item(cx, HooksItem::NextHookId);
    let next_id = next_id_v.as_number().unwrap_or(0.0);
    let next_val = if next_id + 1.0 <= f64::from(i32::MAX) {
        Local::int32((next_id as i32) + 1)
    } else {
        Local::number(next_id + 1.0)
    };
    hdata.put(cx, HooksItem::NextHookId, next_val)?;

    let mut label = String::with_capacity(24);
    label.push_str("module-hook-");
    let id_text = rust_str(cx, Local::number(next_id))?;
    label.push_str(&id_text);
    let label_js = js_str(cx, &label)?;
    let id_sym = cx.new_symbol(label_js)?;

    let hook_id_key = hdata.key(cx, HooksItem::HookIdSym)?;
    let obj = cx.new_object_with_proto(proto);
    cx.set(obj, hook_id_key, id_sym, true)?;
    put_prop(cx, obj.into(), "resolve", resolve)?;
    put_prop(cx, obj.into(), "load", load)?;

    if cx.to_boolean(resolve)
        && let Some(arr) = hdata.item(cx, HooksItem::ResolveHooks).as_array()
    {
        let len = cx.array_length(arr).unwrap_or(0);
        set_slot(cx, arr, len, obj.into())?;
    }
    if cx.to_boolean(load)
        && let Some(arr) = hdata.item(cx, HooksItem::LoadHooks).as_array()
    {
        let len = cx.array_length(arr).unwrap_or(0);
        set_slot(cx, arr, len, obj.into())?;
    }

    freeze_object(cx, obj)?;
    Ok(obj)
}

#[inline(never)]
fn remove_hook_by_id<'s>(
    cx: &mut Cx<'s>,
    arr: Local<'s, JsArray>,
    hook_id_key: Local<'s, ep9_vm::JsKey>,
    target_id: Local<'s>,
) -> JsResult<()> {
    let len = cx.array_length(arr).unwrap_or(0);
    let mut found = None;
    for i in 0..len {
        let item = cx.get_index(arr, i)?;
        let item_id = cx.get_v(item, hook_id_key)?;
        if cx.is_strictly_equal(item_id, target_id) {
            found = Some(i);
            break;
        }
    }
    if let Some(at) = found {
        for i in at + 1..len {
            let next = cx.get_index(arr, i)?;
            set_slot(cx, arr, i - 1, next)?;
        }
        cx.set(arr, "length", Local::number((len - 1) as f64), true)?;
    }
    Ok(())
}

fn module_hooks_deregister<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let hdata = Data::of(cx, &args)?;
    let hook_id_key = hdata.key(cx, HooksItem::HookIdSym)?;
    check_non_nullish(cx, this, NullishKind::Read, "Symbol(kModuleHooksIdKey)")?;
    let id = cx.get_v(this, hook_id_key)?;
    if let Some(arr) = hdata.item(cx, HooksItem::ResolveHooks).as_array() {
        remove_hook_by_id(cx, arr, hook_id_key, id)?;
    }
    if let Some(arr) = hdata.item(cx, HooksItem::LoadHooks).as_array() {
        remove_hook_by_id(cx, arr, hook_id_key, id)?;
    }
    Ok(Local::undefined())
}

/// `Module.registerHooks(hooks)` (`customization_hooks.js`).
#[inline(never)]
pub(super) fn register_hooks<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    hooks_arg: Local<'s>,
) -> JsResult<Local<'s>> {
    check_non_nullish(cx, hooks_arg, NullishKind::DestructureHooks, "resolve")?;
    let resolve = get_prop(cx, hooks_arg, "resolve")?;
    let load = get_prop(cx, hooks_arg, "load")?;
    if cx.to_boolean(resolve) {
        validate::function(cx, resolve, "hooks.resolve".into())?;
    }
    if cx.to_boolean(load) {
        validate::function(cx, load, "hooks.load".into())?;
    }
    let hdata = ensure_hooks_data(cx, data)?;
    let proto = hdata.item(cx, HooksItem::ModuleHooksProto);
    construct_module_hooks(cx, hdata, proto, resolve, load).map(Into::into)
}

// ---- `ModuleResolveContext` and `ModuleLoadContext` (lazy, template-backed) ---------------------

fn resolve_context_class(t: &mut HostTable) {
    t.file(HOOKS_FILE);
    t.class("ModuleResolveContext", 3, resolve_context_ctor);
}

fn load_context_class(t: &mut HostTable) {
    t.file(HOOKS_FILE);
    t.class("ModuleLoadContext", 3, load_context_ctor);
}

#[cold]
#[inline(never)]
fn context_ctor<'s>(
    cx: &mut Cx<'s>,
    args: Args<'s>,
    nt: Local<'s>,
    is_load: bool,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        let msg = if is_load {
            "Class constructor ModuleLoadContext cannot be invoked without 'new'"
        } else {
            "Class constructor ModuleResolveContext cannot be invoked without 'new'"
        };
        return Err(cx.throw_type_error(msg));
    }
    let hdata = Data::of(cx, &args)?;
    let proto = get_prop(cx, nt, "prototype")?;
    let proto = if proto.is_object() {
        proto
    } else {
        hdata.item(
            cx,
            if is_load {
                HooksItem::LoadContextProto
            } else {
                HooksItem::ResolveContextProto
            },
        )
    };
    let obj = cx.new_object_with_proto(proto);
    put_prop(
        cx,
        obj.into(),
        if is_load { "format" } else { "parentURL" },
        args.get(0),
    )?;
    put_prop(cx, obj.into(), "importAttributes", args.get(1))?;
    put_prop(cx, obj.into(), "conditions", args.get(2))?;
    Ok(obj.into())
}

fn resolve_context_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    context_ctor(cx, args, nt, false)
}

fn load_context_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    context_ctor(cx, args, nt, true)
}

#[inline(never)]
fn make_context<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    is_load: bool,
    v0: Local<'s>,
    v1: Local<'s>,
    v2: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let (proto_item, like_item, epoch_item, keys) = if is_load {
        (
            HooksItem::LoadContextProto,
            HooksItem::LoadContextLike,
            HooksItem::LoadContextEpoch,
            ["format", "importAttributes", "conditions"],
        )
    } else {
        (
            HooksItem::ResolveContextProto,
            HooksItem::ResolveContextLike,
            HooksItem::ResolveContextEpoch,
            ["parentURL", "importAttributes", "conditions"],
        )
    };

    let proto = if let Some(p) = hdata.item(cx, proto_item).as_object() {
        p
    } else {
        let ctor = cx.new_host_class(
            if is_load {
                load_context_class
            } else {
                resolve_context_class
            },
            hdata.value(),
            None,
        )?;
        let proto_v = get_prop(cx, ctor.into(), "prototype")?;
        let p = cx.to_object(proto_v)?;
        hdata.put(cx, proto_item, p)?;
        p
    };

    if let Some(epoch) = cx.prototype_changes() {
        let verified = hdata.item(cx, epoch_item).as_number() == Some(f64::from(epoch));
        if verified
            && let Some(like) = hdata.item(cx, like_item).as_object()
            && let Some(obj) = cx.new_object_from(like, &[v0, v1, v2])
        {
            return Ok(obj);
        }
        if !verified {
            let like = match hdata.item(cx, like_item).as_object() {
                Some(l) => l,
                None => {
                    let u = Local::undefined();
                    let fields = [
                        (cx.key(keys[0]), u),
                        (cx.key(keys[1]), u),
                        (cx.key(keys[2]), u),
                    ];
                    let l = cx.new_template(proto, &fields);
                    hdata.put(cx, like_item, l)?;
                    l
                }
            };
            let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
            let mut clean = cx.get_prototype_of(proto)?.is_same_bits(&obj_proto)
                && cx.get_prototype_of(obj_proto)?.is_null();
            if clean {
                for key in keys {
                    if cx.has_own_property(proto, key)? || cx.has_own_property(obj_proto, key)? {
                        clean = false;
                        break;
                    }
                }
            }
            if clean && let Some(fresh_epoch) = cx.prototype_changes() {
                hdata.put(cx, epoch_item, Local::number(f64::from(fresh_epoch)))?;
                if let Some(obj) = cx.new_object_from(like, &[v0, v1, v2]) {
                    return Ok(obj);
                }
            }
        }
    }

    let obj = cx.new_object_with_proto(proto);
    put_prop(cx, obj.into(), keys[0], v0)?;
    put_prop(cx, obj.into(), keys[1], v1)?;
    put_prop(cx, obj.into(), keys[2], v2)?;
    Ok(obj)
}

#[inline(never)]
fn make_null_pair<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    item: HooksItem,
    k0: &str,
    v0: Local<'s>,
    k1: &str,
    v1: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let like = match hdata.item(cx, item).as_object() {
        Some(l) => l,
        None => {
            let l = cx.new_object_with_proto(Local::null());
            let u = Local::undefined();
            set_own_property(cx, l, k0, u)?;
            set_own_property(cx, l, k1, u)?;
            hdata.put(cx, item, l)?;
            l
        }
    };
    if let Some(obj) = cx.new_object_from(like, &[v0, v1]) {
        return Ok(obj);
    }
    let obj = cx.new_object_with_proto(Local::null());
    set_own_property(cx, obj, k0, v0)?;
    set_own_property(cx, obj, k1, v1)?;
    Ok(obj)
}

#[inline(never)]
fn make_cjs_load_result<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    source: Local<'s>,
    format: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    if let Some(epoch) = cx.prototype_changes() {
        let verified =
            hdata.item(cx, HooksItem::CjsLoadResultEpoch).as_number() == Some(f64::from(epoch));
        if verified
            && let Some(like) = hdata.item(cx, HooksItem::CjsLoadResultLike).as_object()
            && let Some(obj) = cx.new_object_from(like, &[source, format])
        {
            return Ok(obj);
        }
        if !verified {
            let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
            let like = match hdata.item(cx, HooksItem::CjsLoadResultLike).as_object() {
                Some(l) => l,
                None => {
                    let u = Local::undefined();
                    let fields = [(cx.key("source"), u), (cx.key("format"), u)];
                    let l = cx.new_template(obj_proto, &fields);
                    hdata.put(cx, HooksItem::CjsLoadResultLike, l)?;
                    l
                }
            };
            let clean = cx.get_prototype_of(obj_proto)?.is_null()
                && !cx.has_own_property(obj_proto, "source")?
                && !cx.has_own_property(obj_proto, "format")?;
            if clean && let Some(fresh_epoch) = cx.prototype_changes() {
                hdata.put(
                    cx,
                    HooksItem::CjsLoadResultEpoch,
                    Local::number(f64::from(fresh_epoch)),
                )?;
                if let Some(obj) = cx.new_object_from(like, &[source, format]) {
                    return Ok(obj);
                }
            }
        }
    }
    let out = cx.new_object();
    set_own_property(cx, out, "source", source)?;
    set_own_property(cx, out, "format", format)?;
    Ok(out)
}

#[inline(never)]
fn make_null_triple<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    item: HooksItem,
    keys: [&str; 3],
    vals: [Local<'s>; 3],
) -> JsResult<Local<'s, JsObject>> {
    let like = match hdata.item(cx, item).as_object() {
        Some(l) => l,
        None => {
            let l = cx.new_object_with_proto(Local::null());
            let u = Local::undefined();
            set_own_property(cx, l, keys[0], u)?;
            set_own_property(cx, l, keys[1], u)?;
            set_own_property(cx, l, keys[2], u)?;
            hdata.put(cx, item, l)?;
            l
        }
    };
    if let Some(obj) = cx.new_object_from(like, &vals) {
        return Ok(obj);
    }
    let obj = cx.new_object_with_proto(Local::null());
    set_own_property(cx, obj, keys[0], vals[0])?;
    set_own_property(cx, obj, keys[1], vals[1])?;
    set_own_property(cx, obj, keys[2], vals[2])?;
    Ok(obj)
}

#[cold]
#[inline(never)]
fn import_conditions<'s>(cx: &mut Cx<'s>, hdata: Data<'s>) -> JsResult<Local<'s>> {
    let cur = hdata.item(cx, HooksItem::ImportConditions);
    if !cur.is_undefined() {
        return Ok(cur);
    }
    let addons = shared(cx)?.addons.allowed();
    let items: &[&str] = if addons {
        &["node", "import", "module-sync", "node-addons"]
    } else {
        &["node", "import", "module-sync"]
    };
    let node = std::sync::Arc::clone(&shared(cx)?.node);
    let more = node.list("--conditions").iter().map(String::as_str);
    let arr = cx.new_array();
    for (i, item) in items.iter().copied().chain(more).enumerate() {
        let s = js_str(cx, item)?;
        set_slot(cx, arr, i as u64, s.into())?;
    }
    freeze_array(cx, arr)?;
    hdata.put(cx, HooksItem::ImportConditions, arr)?;
    Ok(arr.into())
}

fn commonjs_map<'s>(cx: &mut Cx<'s>, hdata: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(m) = hdata.item(cx, HooksItem::CommonJs).as_object() {
        return Ok(m);
    }
    let proto = cx.intrinsic(IntrinsicId::MapPrototype);
    let m = cx.new_collection(proto, ObjectClass::Map);
    hdata.put(cx, HooksItem::CommonJs, m)?;
    Ok(m)
}

// ---- UTF-8 buffer decoding & type checks --------------------------------------------------------

#[inline(never)]
fn is_buffer_or_view(cx: &Cx<'_>, v: Local<'_>) -> bool {
    v.as_object().is_some_and(|o| {
        cx.is_array_buffer(o)
            || cx.is_shared_array_buffer(o)
            || cx.typed_array_element(o).is_some()
            || cx.is_data_view(o)
    })
}

/// Decodes an ArrayBuffer / SharedArrayBuffer / TypedArray / DataView as UTF-8 with WHATWG
/// default `TextDecoder` semantics (`fatal: false`, `ignoreBOM: false`).
#[inline(never)]
fn decode_buffer_source_to_string<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    let Some((buffer, offset, len)) = buffer_source(cx, v)? else {
        return Err(errors::arg_type_error(
            cx,
            "input",
            "ArrayBuffer or ArrayBufferView",
            v,
        ));
    };
    let mut bytes: Vec<u8> = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    cx.read_buffer_bytes(buffer, offset, len, &mut bytes)?;
    let decoded = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => {
            let raw = e.into_bytes();
            let mut out = String::with_capacity(raw.len() + 2);
            for chunk in raw.utf8_chunks() {
                out.push_str(chunk.valid());
                if !chunk.invalid().is_empty() {
                    out.push('\u{FFFD}');
                }
            }
            out
        }
    };
    if let Some(stripped) = decoded.strip_prefix('\u{FEFF}') {
        Ok(stripped.to_owned())
    } else {
        Ok(decoded)
    }
}

#[inline(never)]
fn decode_buffer_source_js<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let s = decode_buffer_source_to_string(cx, v)?;
    js_str(cx, &s)
}

fn is_well_formed_utf16<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<bool> {
    let flat = cx.flatten(s)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(_) => true,
        JsStr::Utf16(units) => String::from_utf16(units).is_ok(),
    })
}

#[inline(never)]
fn is_str_eq<'s>(cx: &mut Cx<'s>, v: Local<'s>, expected: &str) -> JsResult<bool> {
    debug_assert!(expected.is_ascii());
    let Some(s) = v.as_string() else {
        return Ok(false);
    };
    if cx.string_len(s) != expected.len() {
        return Ok(false);
    }
    let flat = cx.flatten(s)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(bytes) => bytes == expected.as_bytes(),
        JsStr::Utf16(units) => units.iter().copied().eq(expected.bytes().map(u16::from)),
    })
}

#[inline(never)]
fn starts_with_ascii<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, prefix: &[u8]) -> JsResult<bool> {
    if cx.string_len(s) < prefix.len() {
        return Ok(false);
    }
    let flat = cx.flatten(s)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(b) => b.starts_with(prefix),
        JsStr::Utf16(u) => u.get(..prefix.len()).is_some_and(|head| {
            head.iter()
                .copied()
                .eq(prefix.iter().map(|&c| u16::from(c)))
        }),
    })
}

fn is_absolute_path(p: &str) -> bool {
    if cfg!(windows) {
        path_win32::is_absolute(p)
    } else {
        p.starts_with('/')
    }
}

// ---- URL <-> file path conversion (matching Node's internal/url, un-monkey-patchable) -----------

const PATH_ESCAPES: [(u8, &[u8; 3]); 15] = [
    (b'\0', b"%00"),
    (b'\t', b"%09"),
    (b'\n', b"%0A"),
    (b'\r', b"%0D"),
    (b' ', b"%20"),
    (b'"', b"%22"),
    (b'#', b"%23"),
    (b'%', b"%25"),
    (b'?', b"%3F"),
    (b'[', b"%5B"),
    (b'\\', b"%5C"),
    (b']', b"%5D"),
    (b'^', b"%5E"),
    (b'|', b"%7C"),
    (b'~', b"%7E"),
];

fn encode_path_chars(input: &[u8], windows: bool) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(input.len() + 16);
    out.extend_from_slice(b"file://");
    for &c in input {
        if windows && c == b'\\' {
            out.push(b'/');
            continue;
        }
        if let Some((_, esc)) = PATH_ESCAPES.iter().find(|(b, _)| *b == c) {
            out.extend_from_slice(*esc);
        } else {
            out.push(c);
        }
    }
    out
}

#[cold]
#[inline(never)]
fn throw_invalid_url<'s>(cx: &mut Cx<'s>, input: Local<'s>) -> ep9_vm::Throw {
    let msg = match js_str(cx, "Invalid URL") {
        Ok(m) => m,
        Err(t) => return t,
    };
    let e = match errors::new_error(cx, Code::InvalidUrl, msg) {
        Ok(e) => e,
        Err(t) => return t,
    };
    let _ = set_own_property(cx, e, "input", input);
    cx.throw(e)
}

fn parse_url_or_throw<'s>(
    cx: &mut Cx<'s>,
    url_v: Local<'s>,
    url_str: &str,
) -> JsResult<ep9_url::Url> {
    match ep9_url::parse(url_str.as_bytes(), None) {
        Ok(u) => Ok(u),
        Err(_) => Err(throw_invalid_url(cx, url_v)),
    }
}

/// Internal `pathToFileURL(filename).href` without calling user-patched `node:url`.
#[inline(never)]
fn path_to_file_url_href<'s>(cx: &mut Cx<'s>, filename: &str) -> JsResult<String> {
    let windows = cfg!(windows);
    let is_unc = windows && filename.starts_with("\\\\");
    let mut resolved = if is_unc {
        filename.to_owned()
    } else if windows {
        let owned = [filename.to_owned()];
        node_path::with_cwd(cx, |cwd| path_win32::resolve(&owned, cwd))?
    } else {
        let cwd = shared(cx)?.proc.cwd.display().to_string();
        node_path::resolve_str(&[filename.to_owned()], &cwd)
    };
    if windows && resolved.starts_with("\\\\") {
        let start = if resolved.starts_with("\\\\?\\UNC\\") {
            8
        } else {
            2
        };
        let rest = resolved.get(start..).unwrap_or_default();
        let Some(at) = rest.find('\\').filter(|&at| start + at != 2) else {
            let reason = if rest.contains('\\') {
                "Empty UNC servername"
            } else {
                "Missing UNC resource path"
            };
            let arg = js_str(cx, if is_unc { filename } else { &resolved })?;
            return Err(errors::invalid_arg_value(
                cx,
                &"path".into(),
                arg.into(),
                &reason.into(),
            ));
        };
        let (host, share) = rest.split_at(at);
        let encoded = encode_path_chars(share.as_bytes(), true);
        let Ok(mut url) = ep9_url::parse(&encoded, None) else {
            let input = js_str(cx, share)?;
            return Err(throw_invalid_url(cx, input.into()));
        };
        if !url.set_hostname(host.as_bytes()) {
            let input = js_str(cx, share)?;
            return Err(throw_invalid_url(cx, input.into()));
        }
        return Ok(url.href().to_owned());
    }
    if (filename.ends_with('/') || (windows && filename.ends_with('\\')))
        && !resolved.ends_with(std::path::MAIN_SEPARATOR)
    {
        resolved.push('/');
    }
    let encoded = encode_path_chars(resolved.as_bytes(), windows);
    match ep9_url::parse(&encoded, None) {
        Ok(url) => Ok(url.href().to_owned()),
        Err(_) => {
            let input = js_str(cx, &resolved)?;
            Err(throw_invalid_url(cx, input.into()))
        }
    }
}

/// Fast path for plain `file:///` URLs with no `%` escapes and empty hostname; falls back to the
/// original un-monkey-patchable `fileURLToPath` (`keep::Own::FileUrlToPath`) on `parsed.href()`.
#[inline(never)]
fn file_url_to_path_internal<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    parsed: &ep9_url::Url,
) -> JsResult<String> {
    if parsed.protocol() == "file:" && parsed.hostname().is_empty() {
        let pathname = parsed.pathname();
        if !pathname.contains('%') {
            if !cfg!(windows) {
                return Ok(pathname.to_owned());
            }
            let b = pathname.as_bytes();
            if b.len() >= 3
                && b.first() == Some(&b'/')
                && b.get(1).is_some_and(u8::is_ascii_alphabetic)
                && b.get(2) == Some(&b':')
            {
                return Ok(pathname.get(1..).unwrap_or_default().replace('/', "\\"));
            }
        }
    }
    file_url_to_path_slow(cx, data, parsed.href())
}

#[cold]
#[inline(never)]
fn file_url_to_path_slow_val<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    arg: Local<'s>,
) -> JsResult<String> {
    let mut f = keep::own(cx, Own::FileUrlToPath)?;
    if f.is_undefined() {
        let k = k_of(cx, data)?;
        let url_mod = node::get(cx, k, "node:url")?;
        f = keep::own(cx, Own::FileUrlToPath)?;
        if f.is_undefined() {
            f = get_prop(cx, url_mod, "fileURLToPath")?;
        }
    }
    let out = call_js(cx, f, Local::undefined(), &[arg])?;
    rust_str(cx, out)
}

#[cold]
#[inline(never)]
fn file_url_to_path_slow<'s>(cx: &mut Cx<'s>, data: Data<'s>, href: &str) -> JsResult<String> {
    let href_js = js_str(cx, href)?;
    file_url_to_path_slow_val(cx, data, href_js.into())
}

#[inline(never)]
fn convert_cjs_filename_to_url<'s>(cx: &mut Cx<'s>, filename: &str) -> JsResult<String> {
    if filename.is_empty() {
        return Ok(String::new());
    }
    let normalized = filename.strip_prefix("node:").unwrap_or(filename);
    if can_be_required_by_users(normalized) {
        let mut s = String::with_capacity(5 + normalized.len());
        s.push_str("node:");
        s.push_str(normalized);
        return Ok(s);
    }
    if is_absolute_path(filename) {
        return path_to_file_url_href(cx, filename);
    }
    Ok(filename.to_owned())
}

#[inline(never)]
fn convert_cjs_filename_to_url_val<'s>(
    cx: &mut Cx<'s>,
    filename_v: Local<'s>,
) -> JsResult<Local<'s>> {
    if !cx.to_boolean(filename_v) {
        return Ok(filename_v);
    }
    let filename = rust_str(cx, filename_v)?;
    let url = convert_cjs_filename_to_url(cx, &filename)?;
    if url == filename && filename_v.is_string() {
        return Ok(filename_v);
    }
    Ok(js_str(cx, &url)?.into())
}

#[inline(never)]
fn convert_url_to_cjs_filename_val<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    url_v: Local<'s>,
) -> JsResult<Local<'s>> {
    if !cx.to_boolean(url_v) {
        return Ok(url_v);
    }
    if url_v.is_string() {
        let url_str = rust_str(cx, url_v)?;
        if let Some(builtin_id) = normalize_requirable_id(&url_str) {
            return Ok(js_str(cx, builtin_id)?.into());
        }
        if url_str.starts_with("file://") {
            let parsed = parse_url_or_throw(cx, url_v, &url_str)?;
            let path = file_url_to_path_internal(cx, data, &parsed)?;
            return Ok(js_str(cx, &path)?.into());
        }
        // Preserve original JS string (including any lone surrogates) for non-file virtual URLs.
        return Ok(url_v);
    }
    // Non-string values (numbers, objects, boxed Strings, URL instances): Node checks
    // `StringPrototypeStartsWith(url, 'file://')` and passes the raw value to `fileURLToPath`,
    // otherwise returns `url` untouched so `fs.readFileSync` validates/rejects it without turning
    // e.g. `123` into a relative path `"123"`.
    let coerced = cx.to_string(url_v)?;
    if starts_with_ascii(cx, coerced, b"file://")? {
        let path = file_url_to_path_slow_val(cx, data, url_v)?;
        return Ok(js_str(cx, &path)?.into());
    }
    Ok(url_v)
}

#[inline(never)]
fn url_to_filename<'s>(cx: &mut Cx<'s>, data: Data<'s>, url_str: &str) -> JsResult<String> {
    if url_str.starts_with("file://") {
        let Ok(parsed) = ep9_url::parse(url_str.as_bytes(), None) else {
            return Ok(url_str.to_owned());
        };
        return match file_url_to_path_internal(cx, data, &parsed) {
            Ok(path) => Ok(path),
            Err(t) => {
                cx.catch_exception(t)?;
                Ok(parsed.pathname().to_owned())
            }
        };
    }
    Ok(url_str.to_owned())
}

fn conversion_of<'s>(cx: &mut Cx<'s>, filename: &str) -> JsResult<String> {
    if let Some((url, _)) = custom::conversion_get(cx, filename)? {
        return Ok(url);
    }
    let url = convert_cjs_filename_to_url(cx, filename)?;
    custom::conversion_put(cx, filename.to_owned(), url.clone())?;
    Ok(url)
}

// ---- Hook chain execution (`buildHooks` / `nextStep`, customization_hooks.js) -------------------

/// `chain_state` record layout (length 5) shared by all `nextStep` closures of one hook invocation.
const CS_HDATA: usize = 0;
const CS_KIND: usize = 1;
const CS_CONTEXT: usize = 2;
const CS_LAST_RUN: usize = 3;
const CS_DEFAULT_ARG: usize = 4;

/// `step_data` record layout (length 4) for non-default `nextStep` closures (`index > 0`).
/// `index == 0` uses `chain_state` (length 5) directly as its closure data to skip an allocation.
const SD_CHAIN: usize = 0;
const SD_INDEX: usize = 1;
const SD_HOOK_FN: usize = 2;
const SD_NEXT_FN: usize = 3;

const CHAIN_RESOLVE_CJS: i32 = 0;
const CHAIN_RESOLVE_ESM: i32 = 1;
const CHAIN_LOAD_CJS_STRICT: i32 = 2;
const CHAIN_LOAD_ESM_SLOPPY: i32 = 3;

/// `default_arg` record layout for CJS `defaultResolve`.
const DR_PARENT: usize = 0;
const DR_IS_MAIN: usize = 1;
const DR_USE_WRAP: usize = 2;
const DR_REQ_OPTS: usize = 3;
const DR_KNOWN_FILENAME: usize = 4;
const DR_KNOWN_URL: usize = 5;

/// `default_arg` record layout for CJS `defaultLoad`.
const DL_ORIG_URL: usize = 0;
const DL_ORIG_FILENAME: usize = 1;

/// ES `Object.assign(target, source)` (own enumerable string & symbol keys, ignoring any user
/// monkey-patch of `Object.assign`).
#[inline(never)]
fn object_assign<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s, JsObject>,
    source: Local<'s>,
) -> JsResult<()> {
    let src = cx.to_object(source)?;
    let keys = cx.own_property_keys(src)?;
    let len = cx.array_length(keys).unwrap_or(0);
    for i in 0..len {
        cx.poll_interrupt()?;
        let k = cx.get_index(keys, i)?;
        let key = cx.to_property_key(k)?;
        if let Some(desc) = cx.get_own_property(src, key)?
            && desc.enumerable == Some(true)
        {
            let val = cx.get(src, key)?;
            cx.set(target, key, val, true)?;
        }
    }
    Ok(())
}

fn next_step_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(raw) = cx.closure_data(args.callee()).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: nextStep has no state"));
    };
    if cx.array_length(raw) == Some(5) {
        return run_step(
            cx,
            raw,
            0,
            Local::undefined(),
            Local::undefined(),
            args.get(0),
            args.get(1),
        );
    }
    let Some(chain_state) = rec_get(cx, raw, SD_CHAIN)?.as_array() else {
        return Err(cx.throw_type_error("ep9_rt: nextStep has no chain state"));
    };
    let index = rec_get(cx, raw, SD_INDEX)?.as_int32().unwrap_or(0);
    let hook_fn = rec_get(cx, raw, SD_HOOK_FN)?;
    let next_fn = rec_get(cx, raw, SD_NEXT_FN)?;
    run_step(
        cx,
        chain_state,
        index,
        hook_fn,
        next_fn,
        args.get(0),
        args.get(1),
    )
}

fn next_step_class(t: &mut HostTable) {
    t.file(HOOKS_FILE);
    t.function_class("nextStep", 2, next_step_fn);
}

#[inline(never)]
fn run_step<'s>(
    cx: &mut Cx<'s>,
    chain_state: Local<'s, JsArray>,
    index: i32,
    hook_fn: Local<'s>,
    next_fn: Local<'s>,
    arg0: Local<'s>,
    ctx_arg: Local<'s>,
) -> JsResult<Local<'s>> {
    set_slot(cx, chain_state, CS_LAST_RUN as u64, Local::int32(index))?;
    let Some(merged_context) = rec_get(cx, chain_state, CS_CONTEXT)?.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: hook chain has no context"));
    };
    if cx.to_boolean(ctx_arg) && !ctx_arg.is_same_bits(&merged_context) {
        object_assign(cx, merged_context, ctx_arg)?;
    }

    let Some(hdata) = Data::from(rec_get(cx, chain_state, CS_HDATA)?) else {
        return Err(cx.throw_type_error("ep9_rt: hook chain has no HooksData"));
    };
    let kind = rec_get(cx, chain_state, CS_KIND)?.as_int32().unwrap_or(0);

    let hook_result = if index == 0 {
        run_default_step(cx, hdata, chain_state, kind, arg0, merged_context)?
    } else {
        call_js(
            cx,
            hook_fn,
            Local::undefined(),
            &[arg0, merged_context.into(), next_fn],
        )?
    };

    let last_run = rec_get(cx, chain_state, CS_LAST_RUN)?
        .as_int32()
        .unwrap_or(0);
    if last_run > 0 && last_run == index {
        check_non_nullish(cx, hook_result, NullishKind::Read, "shortCircuit")?;
        let sc = read_hot(cx, hdata, hook_result, K_SHORT_CIRCUIT)?;
        if !cx.to_boolean(sc) {
            let sc2 = read_hot(cx, hdata, hook_result, K_SHORT_CIRCUIT)?;
            let hook_name = match kind {
                CHAIN_RESOLVE_CJS | CHAIN_RESOLVE_ESM => "resolve",
                _ => "load",
            };
            return Err(errors::invalid_return_property_value(
                cx,
                "true",
                hook_name,
                "shortCircuit",
                sc2,
            ));
        }
    }

    match kind {
        CHAIN_RESOLVE_CJS | CHAIN_RESOLVE_ESM => validate_resolve(cx, hdata, hook_result),
        CHAIN_LOAD_CJS_STRICT => validate_load_strict(cx, hdata, arg0, hook_result),
        _ => validate_load_sloppy(cx, hdata, arg0, hook_result),
    }
}

#[inline(never)]
fn run_hook_chain<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    hooks_arr: Local<'s, JsArray>,
    kind: i32,
    arg0: Local<'s>,
    context: Local<'s, JsObject>,
    default_arg: Local<'s>,
) -> JsResult<(Local<'s>, Local<'s, JsArray>)> {
    let prop_name = match kind {
        CHAIN_RESOLVE_CJS | CHAIN_RESOLVE_ESM => "resolve",
        _ => "load",
    };
    let n = cx.array_length(hooks_arr).unwrap_or(0);
    let chain_state = cx.new_record(&[
        hdata.value(),
        Local::int32(kind),
        context.into(),
        Local::int32(n as i32),
        default_arg,
    ]);

    // Build `chain[0]` (default step using `chain_state` directly, no extra record) and
    // `chain[1..k-1]`, re-reading the live array length after each hook property read (an
    // inherited `resolve`/`load` getter may deregister later hooks), and invoke the last step
    // directly from Rust so a single hook allocates only one closure.
    let mut prev = cx.new_host_class(next_step_class, chain_state, None)?;
    let mut i: u64 = 0;
    let mut pending: Option<(i32, Local<'s>)> = None;
    while i < cx.array_length(hooks_arr).unwrap_or(0) {
        cx.poll_interrupt()?;
        if let Some((idx, hfn)) = pending.take() {
            let sd = cx.new_record(&[chain_state.into(), Local::int32(idx), hfn, prev.into()]);
            prev = cx.new_host_class(next_step_class, sd, None)?;
        }
        let entry = rec_get(cx, hooks_arr, i as usize)?;
        let hook_fn = get_prop(cx, entry, prop_name)?;
        pending = Some(((i + 1) as i32, hook_fn));
        i += 1;
    }
    let out = if let Some((idx, hfn)) = pending {
        run_step(cx, chain_state, idx, hfn, prev.into(), arg0, context.into())?
    } else {
        run_step(
            cx,
            chain_state,
            0,
            Local::undefined(),
            Local::undefined(),
            arg0,
            context.into(),
        )?
    };
    Ok((out, chain_state))
}

// ---- Result validators (`customization_hooks.js`) -----------------------------------------------

#[inline(never)]
fn validate_resolve<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    result: Local<'s>,
) -> JsResult<Local<'s>> {
    check_non_nullish(cx, result, NullishKind::DestructureResult, "url")?;
    let url = read_hot(cx, hdata, result, K_URL)?;
    let format = read_hot(cx, hdata, result, K_FORMAT)?;
    let import_attrs = read_hot(cx, hdata, result, K_IMPORT_ATTRS)?;
    if !url.is_string() {
        return Err(errors::invalid_return_property_value(
            cx,
            "a URL string",
            "resolve",
            "url",
            url,
        ));
    }
    if cx.to_boolean(format) && !format.is_string() {
        return Err(errors::invalid_return_property_value(
            cx, "a string", "resolve", "format", format,
        ));
    }
    if cx.to_boolean(import_attrs) && !is_non_callable_object(import_attrs) {
        return Err(errors::invalid_return_property_value(
            cx,
            "an object",
            "resolve",
            "importAttributes",
            import_attrs,
        ));
    }
    make_null_triple(
        cx,
        hdata,
        HooksItem::ResolveResultLike,
        ["url", "format", "importAttributes"],
        [url, format, import_attrs],
    )
    .map(Into::into)
}

#[inline(never)]
fn validate_source_strict<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    url: Local<'s>,
    result: Local<'s>,
) -> JsResult<()> {
    check_non_nullish(cx, result, NullishKind::DestructureResult, "source")?;
    let source = read_hot(cx, hdata, result, K_SOURCE)?;
    let format = read_hot(cx, hdata, result, K_FORMAT)?;
    if url.is_undefined_or_null() {
        return Err(cx.throw_type_error("String.prototype.startsWith called on null or undefined"));
    }
    let url_s = cx.to_string(url)?;
    if !starts_with_ascii(cx, url_s, b"node:")? {
        let src2 = read_hot(cx, hdata, result, K_SOURCE)?;
        if !src2.is_string() && !is_buffer_or_view(cx, source) && !is_str_eq(cx, format, "addon")? {
            return Err(errors::invalid_return_property_value(
                cx,
                "a string, an ArrayBuffer, or a TypedArray",
                "load",
                "source",
                source,
            ));
        }
    }
    Ok(())
}

#[inline(never)]
fn validate_format<'s>(cx: &mut Cx<'s>, hdata: Data<'s>, result: Local<'s>) -> JsResult<()> {
    let format = read_hot(cx, hdata, result, K_FORMAT)?;
    if !format.is_string() && !format.is_undefined() {
        return Err(errors::invalid_return_property_value(
            cx, "a string", "load", "format", format,
        ));
    }
    Ok(())
}

#[inline(never)]
fn validate_load_strict<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    url: Local<'s>,
    result: Local<'s>,
) -> JsResult<Local<'s>> {
    validate_source_strict(cx, hdata, url, result)?;
    validate_format(cx, hdata, result)?;
    Ok(result)
}

#[inline(never)]
fn validate_load_sloppy<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    url: Local<'s>,
    result: Local<'s>,
) -> JsResult<Local<'s>> {
    check_non_nullish(cx, result, NullishKind::DestructureResult, "source")?;
    let source = read_hot(cx, hdata, result, K_SOURCE)?;
    let format = read_hot(cx, hdata, result, K_FORMAT)?;
    if !is_str_eq(cx, format, "commonjs")? || !source.is_undefined_or_null() {
        validate_source_strict(cx, hdata, url, result)?;
    }
    validate_format(cx, hdata, result)?;
    Ok(result)
}

// ---- Default resolve/load steps (`customization_hooks.js`, `esm/{resolve,load,get_format,assert}.js`)

fn run_default_step<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    chain_state: Local<'s, JsArray>,
    kind: i32,
    arg0: Local<'s>,
    context: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let data = module_data_of(cx, hdata)?;
    let default_arg = rec_get(cx, chain_state, CS_DEFAULT_ARG)?;
    match kind {
        CHAIN_RESOLVE_CJS => default_resolve_cjs(cx, data, hdata, default_arg, arg0, context),
        CHAIN_RESOLVE_ESM => default_resolve_esm(cx, hdata, chain_state, arg0, context),
        CHAIN_LOAD_CJS_STRICT => default_load_cjs(cx, data, hdata, default_arg, arg0, context),
        _ => default_load_esm(cx, data, hdata, arg0, context),
    }
}

#[inline(never)]
fn default_resolve_cjs<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    hdata: Data<'s>,
    default_arg: Local<'s>,
    specifier: Local<'s>,
    context: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let Some(rec) = default_arg.as_array() else {
        return Err(cx.throw_type_error("ep9_rt: defaultResolve has no state"));
    };
    let parent = rec_get(cx, rec, DR_PARENT)?;
    let is_main_v = rec_get(cx, rec, DR_IS_MAIN)?;
    let is_main = cx.to_boolean(is_main_v);
    let use_wrap_v = rec_get(cx, rec, DR_USE_WRAP)?;
    let use_wrap = cx.to_boolean(use_wrap_v);
    let req_opts = rec_get(cx, rec, DR_REQ_OPTS)?;

    let conditions = read_hot(cx, hdata, context.into(), K_CONDITIONS)?;
    let cjs_cond_arr = data.item(cx, ModuleItem::CjsConditionsArray);
    let condition_set = if !conditions.is_undefined() && !conditions.is_same_bits(&cjs_cond_arr) {
        if !conditions.is_object() || !cx.is_array_or_throw(conditions)? {
            return Err(errors::invalid_arg_value(
                cx,
                &"context.conditions".into(),
                conditions,
                &"expected an array".into(),
            ));
        }
        let set_ctor = cx.intrinsic(IntrinsicId::Set);
        cx.construct(set_ctor, &[conditions], set_ctor)?.into()
    } else {
        data.item(cx, ModuleItem::CjsConditionsSet)
    };

    let paths_v = if req_opts.is_undefined_or_null() {
        Local::undefined()
    } else {
        get_prop(cx, req_opts, "paths")?
    };
    let pass_opts = make_null_pair(
        cx,
        hdata,
        HooksItem::PairPathsCondsLike,
        "paths",
        paths_v,
        "conditions",
        condition_set,
    )?;

    let result = default_resolve_step(
        cx,
        data,
        specifier,
        parent,
        is_main,
        use_wrap,
        pass_opts.into(),
    )?;
    let url_v = if !result.url.is_undefined() {
        result.url
    } else if is_well_formed_utf16(cx, result.filename_js)? {
        let url_str = conversion_of(cx, &result.filename)?;
        let url_js: Local<'s> = js_str(cx, &url_str)?.into();
        set_slot(cx, rec, DR_KNOWN_FILENAME as u64, result.filename_js.into())?;
        set_slot(cx, rec, DR_KNOWN_URL as u64, url_js)?;
        url_js
    } else {
        convert_cjs_filename_to_url_val(cx, result.filename_js.into())?
    };
    make_null_pair(
        cx,
        hdata,
        HooksItem::PairUrlFormatLike,
        "url",
        url_v,
        "format",
        result.format,
    )
    .map(Into::into)
}

#[inline(never)]
fn default_resolve_esm<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    chain_state: Local<'s, JsArray>,
    specifier: Local<'s>,
    context: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    set_slot(cx, chain_state, CS_DEFAULT_ARG as u64, Local::boolean(true))?;
    let parent_url = read_hot(cx, hdata, context.into(), K_PARENT_URL)?;
    let conditions = read_hot(cx, hdata, context.into(), K_CONDITIONS)?;
    if !parent_url.is_undefined() && !parent_url.is_string() && !is_url_like(cx, parent_url)? {
        return Err(errors::invalid_arg_type(
            cx,
            &"parentURL".into(),
            &["string".into(), "URL".into()],
            parent_url,
        ));
    }
    let import_conds = import_conditions(cx, hdata)?;
    let needs_cond_iter = if conditions.is_same_bits(&import_conds) || conditions.is_undefined() {
        false
    } else if !conditions.is_object() || !cx.is_array_or_throw(conditions)? {
        return Err(errors::invalid_arg_value(
            cx,
            &"conditions".into(),
            conditions,
            &"expected an array".into(),
        ));
    } else {
        true
    };
    let spec_str = rust_str(cx, specifier)?;
    let parent_str = if parent_url.is_undefined() {
        None
    } else {
        Some(rust_str(cx, parent_url)?)
    };
    let cond_vec = if needs_cond_iter {
        let mut iter = cx.get_iterator(conditions)?;
        let mut out: Vec<String> = Vec::new();
        while let Some(item) = cx.iterator_step_value(&mut iter)? {
            if let Some(s) = item.as_string() {
                match rust_str(cx, s.into()) {
                    Ok(text) => out.push(text),
                    Err(t) => return cx.iterator_close(&iter, Err(t)),
                }
            }
        }
        Some(out)
    } else {
        None
    };
    let (url, format, null_if_none) =
        custom::resolve_import(cx, &spec_str, parent_str.as_deref(), cond_vec)?;
    let url_js = js_str(cx, &url)?;
    let format_v: Local<'s> = match format {
        Some(f) => js_str(cx, f)?.into(),
        None if null_if_none => Local::null(),
        None => Local::undefined(),
    };
    make_null_pair(
        cx,
        hdata,
        HooksItem::PairUrlFormatLike,
        "url",
        url_js.into(),
        "format",
        format_v,
    )
    .map(Into::into)
}

#[inline(never)]
fn default_load_cjs<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    hdata: Data<'s>,
    default_arg: Local<'s>,
    url_from_hook: Local<'s>,
    context: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let Some(rec) = default_arg.as_array() else {
        return Err(cx.throw_type_error("ep9_rt: defaultLoad has no state"));
    };
    let orig_url = rec_get(cx, rec, DL_ORIG_URL)?;
    let orig_filename = rec_get(cx, rec, DL_ORIG_FILENAME)?;
    let filename_v = if cx.is_strictly_equal(url_from_hook, orig_url) {
        orig_filename
    } else {
        convert_url_to_cjs_filename_val(cx, data, url_from_hook)?
    };
    let fmt_v = read_hot(cx, hdata, context.into(), K_FORMAT)?;
    let fmt_opt = if fmt_v.is_undefined_or_null() {
        None
    } else {
        Some(rust_str(cx, fmt_v)?)
    };
    let source = default_load_impl_val(cx, data, filename_v, fmt_opt.as_deref())?;
    make_cjs_load_result(cx, hdata, source, fmt_v).map(Into::into)
}

// ---- `esm/load.js`, `esm/get_format.js`, `esm/assert.js` ----------------------------------------

#[cold]
#[inline(never)]
fn throw_unsupported_scheme(cx: &mut Cx<'_>, protocol: &str, supported: &str) -> ep9_vm::Throw {
    let mut text = Text::new();
    text.push_all([
        "Only URLs with a scheme in: ",
        supported,
        " are supported by the default ESM loader",
    ]);
    if cfg!(windows) && protocol.len() == 2 {
        text.push(". On Windows, absolute paths must be valid file:// URLs");
    }
    text.push_all([". Received protocol '", protocol, "'"]);
    errors::throw(cx, Code::UnsupportedEsmUrlScheme, text)
}

#[cold]
#[inline(never)]
fn throw_import_attr_unsupported<'s>(
    cx: &mut Cx<'s>,
    attribute: &str,
    value: Local<'s>,
    url: &str,
) -> ep9_vm::Throw {
    let mut text = Text::new();
    text.push_all(["Import attribute \"", attribute, "\" with value \""]);
    if let Err(t) = text.push_value(cx, value) {
        return t;
    }
    text.push_all(["\" is not supported in ", url]);
    errors::throw(cx, Code::ImportAttributeUnsupported, text)
}

#[inline(never)]
fn get_source_sync<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    parsed: &ep9_url::Url,
) -> JsResult<Local<'s>> {
    match parsed.protocol() {
        "file:" => {
            let path = file_url_to_path_internal(cx, data, parsed)?;
            let k = k_of(cx, data)?;
            let fs_mod = node::get(cx, k, "node:fs")?;
            let read_fn = get_prop(cx, fs_mod, "readFileSync")?;
            let path_js = js_str(cx, &path)?;
            call_js(cx, read_fn, fs_mod, &[path_js.into()])
        }
        "data:" => {
            let href = parsed.href();
            let Some(bytes) = custom::data_bytes(href) else {
                let href_js = js_str(cx, href)?;
                return Err(throw_invalid_url(cx, href_js.into()));
            };
            let k = k_of(cx, data)?;
            buffer::new_buffer(cx, k, &bytes)
        }
        other => Err(throw_unsupported_scheme(cx, other, "file and data")),
    }
}

/// Plain scanner for `/^([^/]+\/[^;,]+)(?:;[^,]*)?,/`.
fn extract_data_mime(pathname: &str) -> Option<&str> {
    let (head, _) = pathname.split_once(',')?;
    let mime = head.split(';').next()?;
    let (ty, sub) = mime.split_once('/')?;
    (!ty.is_empty() && !sub.is_empty()).then_some(mime)
}

fn trim_js_ws(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}')
}

/// Plain scanner for `/^\s*(text|application)\/javascript\s*(;\s*charset=utf-?8\s*)?$/i` plus
/// `application/json` and `application/wasm`.
fn mime_to_format(mime: Option<&str>) -> Option<&'static str> {
    let mime = mime?;
    if mime == "application/json" {
        return Some("json");
    }
    if mime == "application/wasm" {
        return Some("wasm");
    }
    let s = trim_js_ws(mime);
    let (base, rest) = match s.split_once(';') {
        Some((b, r)) => (trim_js_ws(b), Some(trim_js_ws(r))),
        None => (s, None),
    };
    if !(base.eq_ignore_ascii_case("text/javascript")
        || base.eq_ignore_ascii_case("application/javascript"))
    {
        return None;
    }
    match rest {
        None => Some("module"),
        Some(param)
            if param.eq_ignore_ascii_case("charset=utf-8")
                || param.eq_ignore_ascii_case("charset=utf8") =>
        {
            Some("module")
        }
        Some(_) => None,
    }
}

#[inline(never)]
fn default_get_format<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    parsed: &ep9_url::Url,
    source: Local<'s>,
) -> JsResult<Local<'s>> {
    if parsed.protocol() == "data:" {
        return Ok(match mime_to_format(extract_data_mime(parsed.pathname())) {
            Some(f) => js_str(cx, f)?.into(),
            None => Local::null(),
        });
    }
    let path = file_url_to_path_internal(cx, data, parsed)?;
    let found = match custom::format_by_path(cx, &path)? {
        Some(known) => known,
        None => {
            let text = if source.is_string() {
                rust_str(cx, source)?
            } else {
                decode_buffer_source_to_string(cx, source)?
            };
            custom::detect_format_from_source(&path, &text)
        }
    };
    Ok(match found {
        Some(f) => js_str(cx, f)?.into(),
        None => Local::undefined(),
    })
}

fn valid_type_of_format(format: &str) -> Option<&'static str> {
    match format {
        "addon" | "builtin" | "commonjs" | "module" | "wasm" => Some("javascript"),
        "json" => Some("json"),
        "text" => Some("text"),
        _ => None,
    }
}

#[inline(never)]
fn validate_attributes<'s>(
    cx: &mut Cx<'s>,
    url_str: &str,
    format_v: Local<'s>,
    import_attrs_v: Local<'s>,
) -> JsResult<()> {
    let mut empty_attrs = false;
    let attrs_obj = if import_attrs_v.is_undefined() {
        empty_attrs = true;
        None
    } else {
        let o = cx.to_object(import_attrs_v)?;
        if cx.own_data_fields(o, &mut []) == Some(0) {
            empty_attrs = true;
        } else {
            // Collect all own enumerable string keys before reading any attribute value (matches
            // `Object.keys(importAttributes)` so later Proxy descriptor traps run first).
            let keys = cx.own_property_keys(o)?;
            let len = cx.array_length(keys).unwrap_or(0);
            let mut enum_keys: Vec<String> = Vec::new();
            for i in 0..len {
                cx.poll_interrupt()?;
                let k = cx.get_index(keys, i)?;
                if k.is_symbol() {
                    continue;
                }
                let key = cx.to_property_key(k)?;
                let Some(desc) = cx.get_own_property(o, key)? else {
                    continue;
                };
                if desc.enumerable == Some(true) {
                    enum_keys.push(rust_str(cx, k)?);
                }
            }
            for key_str in enum_keys {
                if key_str != "type" {
                    let val = get_prop(cx, o.into(), &key_str)?;
                    return Err(throw_import_attr_unsupported(cx, &key_str, val, url_str));
                }
            }
        }
        Some(o)
    };
    let Some(fmt_s) = format_v.as_string() else {
        return Ok(());
    };
    let fmt_str = rust_str(cx, fmt_s.into())?;
    let Some(valid_type) = valid_type_of_format(&fmt_str) else {
        return Ok(());
    };
    let given = match attrs_obj {
        Some(o) if !empty_attrs => cx.has_own_property(o, "type")?,
        _ => false,
    };
    if valid_type == "javascript" {
        if !given {
            return Ok(());
        }
    } else if let Some(o) = attrs_obj {
        let cur = get_prop(cx, o.into(), "type")?;
        if is_str_eq(cx, cur, valid_type)? {
            return Ok(());
        }
    }
    if !given {
        return Err(errors::throw_with(
            cx,
            Code::ImportAttributeMissing,
            &[url_str, "type", valid_type],
        ));
    }
    let o = match attrs_obj {
        Some(o) => o,
        None => cx.new_object_with_proto(Local::null()),
    };
    let ty = get_prop(cx, o.into(), "type")?;
    validate::string(cx, ty, "type".into())?;
    let ty_str = rust_str(cx, ty)?;
    if ty_str != "json" && ty_str != "text" {
        return Err(throw_import_attr_unsupported(cx, "type", ty, url_str));
    }
    Err(errors::throw_with(
        cx,
        Code::ImportAttributeTypeIncompatible,
        &[url_str, &ty_str],
    ))
}

#[inline(never)]
fn default_load_esm<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    hdata: Data<'s>,
    url_v: Local<'s>,
    context: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let import_attrs = read_hot(cx, hdata, context.into(), K_IMPORT_ATTRS)?;
    let mut format = read_hot(cx, hdata, context.into(), K_FORMAT)?;
    let mut source = read_hot(cx, hdata, context.into(), K_SOURCE)?;

    let url_str = rust_str(cx, url_v)?;
    let parsed = parse_url_or_throw(cx, url_v, &url_str)?;
    let protocol = parsed.protocol();
    if !matches!(protocol, "file:" | "data:" | "node:" | "https:" | "http:") {
        return Err(throw_unsupported_scheme(
            cx,
            protocol,
            "file, data, and node",
        ));
    }
    if protocol == "node:" {
        source = Local::null();
        if format.is_undefined_or_null() {
            format = js_str(cx, "builtin")?.into();
        }
    } else if is_str_eq(cx, format, "addon")? {
        source = Local::null();
    } else {
        if source.is_undefined_or_null() {
            source = get_source_sync(cx, data, &parsed)?;
        }
        if format.is_undefined_or_null() {
            let is_text = if !import_attrs.is_undefined_or_null() {
                let ty_v = get_prop(cx, import_attrs, "type")?;
                is_str_eq(cx, ty_v, "text")?
            } else {
                false
            };
            format = if is_text {
                js_str(cx, "text")?.into()
            } else {
                default_get_format(cx, data, &parsed, source)?
            };
        }
    }
    validate_attributes(cx, &url_str, format, import_attrs)?;
    make_null_triple(
        cx,
        hdata,
        HooksItem::DefaultLoadLike,
        ["format", "responseURL", "source"],
        [format, url_v, source],
    )
    .map(Into::into)
}

// ---- `resolveWithHooks` and `loadWithHooks` -----------------------------------------------------

struct LoadRequest<'s> {
    url: Local<'s>,
    original_format: Local<'s>,
    import_attrs: Local<'s>,
    conditions: Local<'s>,
    kind: i32,
    default_arg: Local<'s>,
}

#[inline(never)]
fn load_with_hooks<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    req: LoadRequest<'s>,
) -> JsResult<Local<'s>> {
    let context = make_context(
        cx,
        hdata,
        true,
        req.original_format,
        req.import_attrs,
        req.conditions,
    )?;
    let load_hooks_v = hdata.item(cx, HooksItem::LoadHooks);
    let len = array_len(cx, load_hooks_v);
    if len == 0 {
        let data = module_data_of(cx, hdata)?;
        return match req.kind {
            CHAIN_LOAD_CJS_STRICT => {
                default_load_cjs(cx, data, hdata, req.default_arg, req.url, context)
            }
            _ => default_load_esm(cx, data, hdata, req.url, context),
        };
    }
    let Some(load_hooks) = load_hooks_v.as_array() else {
        return Err(cx.throw_type_error("ep9_rt: loadHooks is not an array"));
    };
    let (result, _) = run_hook_chain(
        cx,
        hdata,
        load_hooks,
        req.kind,
        req.url,
        context,
        req.default_arg,
    )?;
    let source = read_hot(cx, hdata, result, K_SOURCE)?;
    let format = read_hot(cx, hdata, result, K_FORMAT)?;
    if !is_buffer_or_view(cx, source) {
        return Ok(result);
    }
    let is_text_format = if format.is_undefined() {
        true
    } else if let Some(s) = format.as_string() {
        matches!(
            rust_str(cx, s.into())?.as_str(),
            "module"
                | "commonjs"
                | "json"
                | "module-typescript"
                | "commonjs-typescript"
                | "typescript"
        )
    } else {
        false
    };
    if is_text_format {
        let decoded = decode_buffer_source_js(cx, source)?;
        put_prop(cx, result, "source", decoded.into())?;
    }
    Ok(result)
}

// ---- Public CJS hook entry points (called by `node/module/load.rs`) -----------------------------

#[cold]
#[inline(never)]
pub(super) fn resolve_for_cjs_with_hooks<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    specifier: Local<'s>,
    parent: Local<'s>,
    is_main: bool,
    require_resolve_options: Local<'s>,
) -> JsResult<CjsResolveResult<'s>> {
    let hdata = ensure_hooks_data(cx, data)?;
    let k_url = data.key(cx, ModuleItem::SymUrl)?;
    let parent_url = if cx.to_boolean(parent) {
        let cur_url = cx.get_v(parent, k_url)?;
        if !cx.to_boolean(cur_url) {
            let pfile = get_prop(cx, parent, "filename")?;
            if cx.to_boolean(pfile) {
                let u = convert_cjs_filename_to_url_val(cx, pfile)?;
                cx.put(parent, k_url, u)?;
            }
        }
        cx.get_v(parent, k_url)?
    } else {
        Local::undefined()
    };

    let conds = data.item(cx, ModuleItem::CjsConditionsArray);
    let context = make_context(cx, hdata, false, parent_url, Local::undefined(), conds)?;
    let default_arg = cx.new_record(&[
        parent,
        Local::boolean(is_main),
        Local::boolean(cx.to_boolean(require_resolve_options)),
        require_resolve_options,
        Local::undefined(),
        Local::undefined(),
    ]);

    let resolve_hooks_v = hdata.item(cx, HooksItem::ResolveHooks);
    let res = if let Some(hooks_arr) = resolve_hooks_v.as_array()
        && cx.array_length(hooks_arr).unwrap_or(0) > 0
    {
        run_hook_chain(
            cx,
            hdata,
            hooks_arr,
            CHAIN_RESOLVE_CJS,
            specifier,
            context,
            default_arg.into(),
        )?
        .0
    } else {
        default_resolve_cjs(cx, data, hdata, default_arg.into(), specifier, context)?
    };

    let url_v = read_hot(cx, hdata, res, K_URL)?;
    let fmt_v = read_hot(cx, hdata, res, K_FORMAT)?;
    let known_file_v = rec_get(cx, default_arg, DR_KNOWN_FILENAME)?;
    let known_url_v = rec_get(cx, default_arg, DR_KNOWN_URL)?;

    let filename_v = if !known_file_v.is_undefined() && cx.is_strictly_equal(url_v, known_url_v) {
        let orig_file = rust_str(cx, known_file_v)?;
        if let Some((_, Some(cached))) = custom::conversion_get(cx, &orig_file)? {
            if cached == orig_file {
                known_file_v
            } else {
                js_str(cx, &cached)?.into()
            }
        } else {
            let f = convert_url_to_cjs_filename_val(cx, data, url_v)?;
            let f_str = rust_str(cx, f)?;
            custom::conversion_set_filename(cx, &orig_file, f_str)?;
            f
        }
    } else {
        convert_url_to_cjs_filename_val(cx, data, url_v)?
    };

    let filename_js = cx.to_string(filename_v)?;
    Ok(CjsResolveResult {
        url: url_v,
        format: fmt_v,
        filename: rust_str(cx, filename_js.into())?,
        filename_js,
    })
}

#[cold]
#[inline(never)]
pub(super) fn load_builtin_with_hooks<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    id: &str,
    url_js: Local<'s>,
    format: &str,
) -> JsResult<Local<'s, JsObject>> {
    let hdata = ensure_hooks_data(cx, data)?;
    let id_js = js_str(cx, id)?;
    let fmt_js = js_str(cx, format)?;
    let conds = data.item(cx, ModuleItem::CjsConditionsArray);
    let default_arg = cx.new_record(&[url_js, id_js.into()]);
    let res = load_with_hooks(
        cx,
        hdata,
        LoadRequest {
            url: url_js,
            original_format: fmt_js.into(),
            import_attrs: Local::undefined(),
            conditions: conds,
            kind: CHAIN_LOAD_CJS_STRICT,
            default_arg: default_arg.into(),
        },
    )?;
    cx.to_object(res)
}

#[cold]
#[inline(never)]
pub(super) fn load_source_with_hooks<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    module: Local<'s>,
    own: Local<'s, JsObject>,
    filename: &str,
) -> JsResult<(Local<'s>, Local<'s>)> {
    let hdata = ensure_hooks_data(cx, data)?;
    let k_url = data.key(cx, ModuleItem::SymUrl)?;
    let k_format = data.key(cx, ModuleItem::SymFormat)?;
    let filename_js = js_str(cx, filename)?;
    if cx.get_v(module, k_url)?.is_undefined() {
        let u = convert_cjs_filename_to_url_val(cx, filename_js.into())?;
        cx.put(module, k_url, u)?;
    }
    let mod_url = cx.get_v(module, k_url)?;
    let mod_fmt = cx.get_v(module, k_format)?;
    let conds = data.item(cx, ModuleItem::CjsConditionsArray);
    let default_arg = cx.new_record(&[mod_url, filename_js.into()]);
    let res = load_with_hooks(
        cx,
        hdata,
        LoadRequest {
            url: mod_url,
            original_format: mod_fmt,
            import_attrs: Local::undefined(),
            conditions: conds,
            kind: CHAIN_LOAD_CJS_STRICT,
            default_arg: default_arg.into(),
        },
    )?;
    let new_fmt = read_hot(cx, hdata, res, K_FORMAT)?;
    if !new_fmt.is_undefined() {
        let new_fmt = read_hot(cx, hdata, res, K_FORMAT)?;
        cx.put(module, k_format, new_fmt)?;
    }
    let new_src = read_hot(cx, hdata, res, K_SOURCE)?;
    put_prop(cx, own.into(), "source", new_src)?;
    let final_fmt = cx.get_v(module, k_format)?;
    Ok((new_src, final_fmt))
}

// ---- ESM graph walk (`esm/loader.js`, `esm/module_job.js`, `esm/translators.js`) ----------------

#[inline(never)]
fn resolve_sync<'s>(
    cx: &mut Cx<'s>,
    hdata: Data<'s>,
    parent_url: Local<'s>,
    specifier: Local<'s>,
    import_attrs: Local<'s>,
) -> JsResult<(Local<'s>, bool)> {
    let conds = import_conditions(cx, hdata)?;
    let context = make_context(cx, hdata, false, parent_url, import_attrs, conds)?;
    let resolve_hooks_v = hdata.item(cx, HooksItem::ResolveHooks);
    let len = array_len(cx, resolve_hooks_v);
    if len == 0 {
        let state = cx.new_record(&[
            hdata.value(),
            Local::int32(CHAIN_RESOLVE_ESM),
            context.into(),
            Local::int32(0),
            Local::boolean(false),
        ]);
        let res = default_resolve_esm(cx, hdata, state, specifier, context)?;
        return Ok((res, true));
    }
    let Some(hooks_arr) = resolve_hooks_v.as_array() else {
        return Err(cx.throw_type_error("ep9_rt: resolveHooks is not an array"));
    };
    let (res, chain_state) = run_hook_chain(
        cx,
        hdata,
        hooks_arr,
        CHAIN_RESOLVE_ESM,
        specifier,
        context,
        Local::boolean(false),
    )?;
    let used_v = rec_get(cx, chain_state, CS_DEFAULT_ARG)?;
    let used_default = cx.to_boolean(used_v);
    Ok((res, used_default))
}

#[inline(never)]
fn stringify_source_js<'s>(cx: &mut Cx<'s>, body: Local<'s>) -> JsResult<Local<'s, JsString>> {
    if let Some(s) = body.as_string() {
        return Ok(s);
    }
    if is_buffer_or_view(cx, body) {
        return decode_buffer_source_js(cx, body);
    }
    Err(errors::invalid_return_property_value(
        cx,
        "string, array buffer, or typed array",
        "load",
        "source",
        body,
    ))
}

#[inline(never)]
fn cjs_preparse_module_exports<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    filename: &str,
    source_opt: Option<Local<'s>>,
    format_v: Local<'s>,
) -> JsResult<(Local<'s, JsObject>, Local<'s, JsObject>)> {
    cx.check_native_stack()?;
    let module = emplace(cx, data, filename)?;
    let own = fields_of(cx, data, module.into())?;
    let existing = get_prop(cx, own.into(), "exportNames")?;
    if !existing.is_undefined() {
        return Ok((module, cx.to_object(existing)?));
    }
    let prev_source = get_prop(cx, own.into(), "source")?;
    let source = match source_opt {
        Some(s) => s,
        None => load_source(cx, data, module.into(), filename, format_v)?.0,
    };
    put_prop(cx, own.into(), "source", source)?;

    let src_str = rust_str(cx, source)?;
    let found = custom::scan_cjs(&src_str);
    let set_proto = cx.intrinsic(IntrinsicId::SetPrototype);
    let export_names = cx.new_collection(set_proto, ObjectClass::Set);
    for name in &found.exports {
        let s = js_str(cx, name)?;
        cx.collection_set(export_names, ObjectClass::Set, s, Local::undefined())?;
    }
    // Set first for cycles; restore both `exportNames` and `source` on error so no partial or
    // stale state remains cached for retries.
    put_prop(cx, own.into(), "exportNames", export_names.into())?;

    let walk_reexports: JsResult<()> = (|| {
        for reexport in &found.reexports {
            cx.poll_interrupt()?;
            let reexp_js = js_str(cx, reexport)?;
            let res = match load::resolve_for_cjs_with_hooks(
                cx,
                data,
                reexp_js.into(),
                module.into(),
                false,
                Local::undefined(),
                false,
            ) {
                Ok(r) => r,
                Err(t) => {
                    cx.catch_exception(t)?;
                    continue;
                }
            };
            let is_cjs = is_str_eq(cx, res.format, "commonjs")?
                || (normalize_requirable_id(&res.filename).is_none()
                    && find_longest_registered_extension(cx, data, &res.filename)? == ".js");
            if is_cjs {
                let (_, sub_names) =
                    cjs_preparse_module_exports(cx, data, &res.filename, None, res.format)?;
                let mut entries: Vec<String> = Vec::new();
                collect_set_strings(cx, sub_names, &mut entries)?;
                for name in entries {
                    let s = js_str(cx, &name)?;
                    cx.collection_set(export_names, ObjectClass::Set, s, Local::undefined())?;
                }
            }
        }
        Ok(())
    })();
    if let Err(t) = walk_reexports {
        let _ = put_prop(cx, own.into(), "exportNames", Local::undefined());
        let _ = put_prop(cx, own.into(), "source", prev_source);
        return Err(t);
    }
    Ok((module, export_names))
}

fn collect_set_strings<'s>(
    cx: &mut Cx<'s>,
    set_obj: Local<'s, JsObject>,
    out: &mut Vec<String>,
) -> JsResult<()> {
    let mut cursor = cx.collection_cursor(set_obj, ObjectClass::Set)?;
    while let Some((item, _)) = cx.collection_next(&mut cursor) {
        cx.poll_interrupt()?;
        out.push(rust_str(cx, item)?);
    }
    Ok(())
}

struct Translated {
    name: String,
    ty: Option<String>,
    requests: Vec<ModuleRequest>,
}

struct TranslateInput<'a, 's> {
    url_v: Local<'s>,
    url_str: &'a str,
    resolved_format: Local<'s>,
    used_default: bool,
    import_attrs: Local<'s>,
}

#[inline(never)]
fn translate<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    hdata: Data<'s>,
    input: TranslateInput<'_, 's>,
) -> JsResult<Translated> {
    let TranslateInput {
        url_v,
        url_str,
        resolved_format,
        used_default,
        import_attrs,
    } = input;
    let conds = import_conditions(cx, hdata)?;
    let loaded = load_with_hooks(
        cx,
        hdata,
        LoadRequest {
            url: url_v,
            original_format: resolved_format,
            import_attrs,
            conditions: conds,
            kind: CHAIN_LOAD_ESM_SLOPPY,
            default_arg: Local::undefined(),
        },
    )?;
    let format_v = read_hot(cx, hdata, loaded, K_FORMAT)?;
    if format_v.is_undefined_or_null() {
        let bad = url_str
            .strip_prefix("data:")
            .and_then(extract_data_mime)
            .unwrap_or(if format_v.is_null() {
                "null"
            } else {
                "undefined"
            });
        return Err(throw_unknown_module_format(cx, bad, url_str));
    }
    let format_str = rust_str(cx, format_v)?;
    let name = custom::name_of(url_str, format_str != "builtin");
    match format_str.as_str() {
        "module" | "module-typescript" => {
            let src_v = read_hot(cx, hdata, loaded, K_SOURCE)?;
            let src_js = stringify_source_js(cx, src_v)?;
            let src_str = rust_str(cx, src_js.into())?;
            let requests = custom::give_module(
                cx,
                &name,
                url_str,
                &src_str,
                format_str == "module-typescript",
            )?;
            Ok(Translated {
                name,
                ty: None,
                requests,
            })
        }
        "commonjs" | "commonjs-typescript" => {
            let filename = url_to_filename(cx, data, url_str)?;
            let mut source = read_hot(cx, hdata, loaded, K_SOURCE)?;
            let prep: JsResult<()> = (|| {
                let src_val = if source.is_undefined_or_null() {
                    let parsed = parse_url_or_throw(cx, url_v, url_str)?;
                    get_source_sync(cx, data, &parsed)?
                } else {
                    source
                };
                let s_js = stringify_source_js(cx, src_val)?;
                source = s_js.into();
                if format_str == "commonjs-typescript" {
                    let s_str = rust_str(cx, s_js.into())?;
                    if let Some(stripped) = custom::without_types(cx, &filename, &s_str)? {
                        source = js_str(cx, &stripped)?.into();
                    }
                }
                Ok(())
            })();
            if let Err(t) = prep {
                cx.catch_exception(t)?;
            }
            let source_opt = (!source.is_undefined()).then_some(source);
            let (module, export_names_set) =
                cjs_preparse_module_exports(cx, data, &filename, source_opt, format_v)?;
            let mut names: Vec<String> = Vec::new();
            collect_set_strings(cx, export_names_set, &mut names)?;
            let map = commonjs_map(cx, hdata)?;
            let name_js = js_str(cx, &name)?;
            let filename_js = js_str(cx, &filename)?;
            let rec = cx.new_record(&[
                module.into(),
                filename_js.into(),
                source,
                format_v,
                url_v,
                Local::boolean(!used_default),
            ]);
            cx.collection_set(map, ObjectClass::Map, name_js, rec)?;
            custom::give_commonjs(cx, &name, url_str, names)?;
            Ok(Translated {
                name,
                ty: None,
                requests: Vec::new(),
            })
        }
        "json" | "text" => {
            let src_v = read_hot(cx, hdata, loaded, K_SOURCE)?;
            let text_js = stringify_source_js(cx, src_v)?;
            if format_str == "json" {
                let flat = cx.flatten(text_js)?;
                let has_bom = matches!(cx.string_units(flat), JsStr::Utf16([0xFEFF, ..]));
                let trimmed: Local<'s> = if has_bom {
                    let len = cx.string_len(text_js);
                    cx.substring(text_js, 1, len)?.into()
                } else {
                    text_js.into()
                };
                let k = k_of(cx, data)?;
                let parse = keep::json_parse(cx, k)?;
                if let Err(t) = call_js(cx, parse, Local::undefined(), &[trimmed]) {
                    let e = cx.catch_exception(t)?;
                    if let Some(o) = e.as_object() {
                        let old_v = get_prop(cx, o.into(), "message")?;
                        let old = rust_str(cx, old_v)?;
                        let file_label = url_to_filename(cx, data, url_str)?;
                        let mut msg = String::with_capacity(file_label.len() + 2 + old.len());
                        msg.push_str(&file_label);
                        msg.push_str(": ");
                        msg.push_str(&old);
                        let new_msg = js_str(cx, &msg)?;
                        put_prop(cx, o.into(), "message", new_msg.into())?;
                    }
                    return Err(cx.throw(e));
                }
            }
            let text_str = rust_str(cx, text_js.into())?;
            custom::give_text(cx, &name, url_str, &format_str, &text_str)?;
            Ok(Translated {
                name,
                ty: Some(format_str),
                requests: Vec::new(),
            })
        }
        "builtin" => {
            if !url_str
                .strip_prefix("node:")
                .is_some_and(can_be_required_by_users)
            {
                return Err(throw_unknown_builtin_module(cx, url_str));
            }
            custom::give_builtin(cx, &name)?;
            Ok(Translated {
                name,
                ty: None,
                requests: Vec::new(),
            })
        }
        "addon" => {
            let src_v = read_hot(cx, hdata, loaded, K_SOURCE)?;
            if !src_v.is_null() {
                return Err(errors::invalid_return_property_value(
                    cx, "null", "load", "source", src_v,
                ));
            }
            let filename = url_to_filename(cx, data, url_str)?;
            let module = emplace(cx, data, &filename)?;
            let map = commonjs_map(cx, hdata)?;
            let name_js = js_str(cx, &name)?;
            let filename_js = js_str(cx, &filename)?;
            let rec = cx.new_record(&[
                module.into(),
                filename_js.into(),
                Local::undefined(),
                format_v,
                url_v,
                Local::boolean(true),
            ]);
            cx.collection_set(map, ObjectClass::Map, name_js, rec)?;
            custom::give_addon(cx, &name, url_str)?;
            Ok(Translated {
                name,
                ty: None,
                requests: Vec::new(),
            })
        }
        "wasm" => {
            let mut msg = String::with_capacity(32 + url_str.len());
            msg.push_str("import of the format 'wasm' (");
            msg.push_str(url_str);
            msg.push(')');
            Err(throw_method_not_implemented(cx, &msg))
        }
        _ => Err(throw_unknown_module_format(cx, &format_str, url_str)),
    }
}

struct WalkFrame {
    target_key: Option<String>,
    target_id: Option<u64>,
    name: String,
    url: String,
    requests: Vec<ModuleRequest>,
    next: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WalkKind {
    Import,
    Required,
}

fn make_attrs_object<'s>(
    cx: &mut Cx<'s>,
    attrs: &[(String, String)],
) -> JsResult<Local<'s, JsObject>> {
    let obj = cx.new_object_with_proto(Local::null());
    for (k, v) in attrs {
        let val = js_str(cx, v)?;
        set_own_property(cx, obj, k, val.into())?;
    }
    Ok(obj)
}

/// Depth-first walk over static/dynamic import requests, running resolve + load hooks and handing
/// results to `module/custom.rs`. Holds no `Local`s in Rust containers across JS calls.
#[inline(never)]
fn walk<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    hdata: Data<'s>,
    root_name: &str,
    root_url: &str,
    root_requests: Vec<ModuleRequest>,
    kind: WalkKind,
) -> JsResult<Option<String>> {
    let mut open: Vec<WalkFrame> = vec![WalkFrame {
        target_key: None,
        target_id: None,
        name: root_name.to_owned(),
        url: root_url.to_owned(),
        requests: root_requests,
        next: 0,
    }];
    let mut given: Vec<(String, u64, String)> = Vec::new();
    let mut answers: Vec<(String, String)> = Vec::new();
    let mut root_type: Option<String> = None;

    let step_res: JsResult<()> = (|| {
        while let Some(frame) = open.last_mut() {
            cx.poll_interrupt()?;
            let req_index = frame.next;
            let Some((specifier, req_attrs)) = frame.requests.get(req_index).cloned() else {
                open.pop();
                continue;
            };
            frame.next += 1;
            let frame_target_key = frame.target_key.clone();
            let frame_target_id = frame.target_id;
            let frame_name = frame.name.clone();
            let frame_url = frame.url.clone();

            let attrs_obj = make_attrs_object(cx, &req_attrs)?;
            let parent_url_js = js_str(cx, &frame_url)?;
            let spec_js = js_str(cx, &specifier)?;
            let (resolved_obj, used_default) = resolve_sync(
                cx,
                hdata,
                parent_url_js.into(),
                spec_js.into(),
                attrs_obj.into(),
            )?;

            let resolved_url_v = read_hot(cx, hdata, resolved_obj, K_URL)?;
            let resolved_url = rust_str(cx, resolved_url_v)?;
            let resolved_fmt = read_hot(cx, hdata, resolved_obj, K_FORMAT)?;
            let resolved_attrs = read_hot(cx, hdata, resolved_obj, K_IMPORT_ATTRS)?;
            let import_attrs = if resolved_attrs.is_undefined_or_null() {
                attrs_obj.into()
            } else {
                resolved_attrs
            };
            let type_v = get_prop(cx, import_attrs, "type")?;
            let type_opt = if type_v.is_undefined() {
                None
            } else {
                Some(rust_str(cx, type_v)?)
            };
            let mut key = String::with_capacity(
                resolved_url.len() + 2 + type_opt.as_deref().map_or(0, str::len),
            );
            key.push_str(&resolved_url);
            key.push('\0');
            if let Some(t) = &type_opt {
                key.push('1');
                key.push_str(t);
            } else {
                key.push('0');
            }

            let (target_id, target_name, target_ty) =
                if let Some((id, name, ty)) = custom::seen_get(cx, &key)? {
                    (Some(id), name, ty)
                } else if let Some(loaded_name) =
                    custom::loaded(cx, &resolved_url, type_opt.as_deref())?
                {
                    (None, loaded_name, type_opt)
                } else {
                    let tr = translate(
                        cx,
                        data,
                        hdata,
                        TranslateInput {
                            url_v: resolved_url_v,
                            url_str: &resolved_url,
                            resolved_format: resolved_fmt,
                            used_default,
                            import_attrs,
                        },
                    )?;
                    let id = custom::seen_insert(cx, key.clone(), tr.name.clone(), tr.ty.clone())?;
                    given.push((key.clone(), id, tr.name.clone()));
                    if !tr.requests.is_empty() {
                        open.push(WalkFrame {
                            target_key: Some(key),
                            target_id: Some(id),
                            name: tr.name.clone(),
                            url: resolved_url,
                            requests: tr.requests,
                            next: 0,
                        });
                    }
                    (Some(id), tr.name, tr.ty)
                };

            if let (Some(pkey), Some(pid)) = (frame_target_key, frame_target_id) {
                if let Some(cid) = target_id {
                    custom::seen_add_need(cx, &pkey, pid, cid)?;
                }
                custom::answer(cx, &frame_name, &specifier, &target_name)?;
            } else {
                answers.push((specifier, target_name));
            }

            if kind == WalkKind::Import && frame_target_id.is_none() && req_index == 0 {
                root_type = target_ty;
            } else {
                custom::set_type(cx, &frame_name, req_index, target_ty.as_deref())?;
            }
        }
        Ok(())
    })();

    if let Err(t) = step_res {
        let open_ids: Vec<u64> = open.iter().filter_map(|f| f.target_id).collect();
        custom::forget_walk(cx, &given, &open_ids)?;
        return Err(t);
    }

    custom::seen_clear_needs(cx, &given)?;
    for (specifier, target_name) in answers {
        match kind {
            WalkKind::Import => custom::answer_import(cx, root_name, &specifier, &target_name)?,
            WalkKind::Required => custom::answer(cx, root_name, &specifier, &target_name)?,
        }
    }
    Ok(root_type)
}

// ---- `link_import`, `link_required`, `meta_resolve`, `translated` -------------------------------

#[inline(never)]
pub(super) fn link_import<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    referrer: &str,
    specifier: &str,
    attributes: &[(String, String)],
) -> JsResult<LinkOutcome> {
    if !has_resolve_hooks(cx, data) && !has_load_hooks(cx, data) {
        return Ok(LinkOutcome::NoHooks);
    }
    if keep::in_context(cx)? {
        return Ok(LinkOutcome::InContextRefused);
    }
    let Some(hdata) = hooks_if_loaded(cx, data) else {
        return Ok(LinkOutcome::NoHooks);
    };
    let root_url = custom::url_of(cx, referrer)?;
    let ty = walk(
        cx,
        data,
        hdata,
        referrer,
        &root_url,
        vec![(specifier.to_owned(), attributes.to_vec())],
        WalkKind::Import,
    )?;
    Ok(LinkOutcome::Linked(ty))
}

#[inline(never)]
pub(super) fn link_required<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    filename: &str,
    source: &str,
    typescript: bool,
) -> JsResult<()> {
    let Some(hdata) = hooks_if_loaded(cx, data) else {
        return Ok(());
    };
    let url = convert_cjs_filename_to_url(cx, filename)?;
    if custom::loaded(cx, &url, None)?.is_some() {
        return Ok(());
    }
    let requests = custom::give_module(cx, filename, &url, source, typescript)?;
    if let Err(t) = walk(
        cx,
        data,
        hdata,
        filename,
        &url,
        requests,
        WalkKind::Required,
    ) {
        custom::forget(cx, filename)?;
        return Err(t);
    }
    Ok(())
}

#[inline(never)]
pub(super) fn meta_resolve<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    referrer: Local<'s>,
    specifier: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    if !has_resolve_hooks(cx, data) {
        return Ok(None);
    }
    let Some(hdata) = hooks_if_loaded(cx, data) else {
        return Ok(None);
    };
    let ref_str = rust_str(cx, referrer)?;
    let parent_url = custom::url_of(cx, &ref_str)?;
    let parent_url_js = js_str(cx, &parent_url)?;
    let empty_attrs = cx.new_object_with_proto(Local::null());
    match resolve_sync(
        cx,
        hdata,
        parent_url_js.into(),
        specifier,
        empty_attrs.into(),
    ) {
        Ok((res, _)) => get_prop(cx, res, "url").map(Some),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            if !e.is_undefined_or_null() {
                let code = get_prop(cx, e, "code")?;
                if is_str_eq(cx, code, "ERR_UNSUPPORTED_DIR_IMPORT")?
                    || is_str_eq(cx, code, "ERR_MODULE_NOT_FOUND")?
                {
                    let url = get_prop(cx, e, "url")?;
                    if cx.to_boolean(url) {
                        return Ok(Some(url));
                    }
                }
            }
            Err(cx.throw(e))
        }
    }
}

#[inline(never)]
pub(super) fn translated<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    name: &str,
) -> JsResult<Option<TranslatedCjs<'s>>> {
    let Some(hdata) = hooks_if_loaded(cx, data) else {
        return Ok(None);
    };
    let Some(map) = hdata.item(cx, HooksItem::CommonJs).as_object() else {
        return Ok(None);
    };
    let name_js = js_str(cx, name)?;
    let Some(found) = cx.collection_get(map, ObjectClass::Map, name_js)? else {
        return Ok(None);
    };
    cx.collection_delete(map, ObjectClass::Map, name_js)?;
    let Some(rec) = found.as_array() else {
        return Ok(None);
    };
    let resolved_v = rec_get(cx, rec, 5)?;
    Ok(Some(TranslatedCjs {
        module: rec_get(cx, rec, 0)?,
        filename: rec_get(cx, rec, 1)?,
        source: rec_get(cx, rec, 2)?,
        format: rec_get(cx, rec, 3)?,
        url: rec_get(cx, rec, 4)?,
        resolved: cx.to_boolean(resolved_v),
    }))
}

#[cfg(test)]
mod tests {
    use super::{extract_data_mime, mime_to_format};

    #[test]
    fn data_url_mime_scanner_matches_node() {
        for (pathname, want) in [
            ("text/javascript,export default 1", Some("module")),
            ("TEXT/JAVASCRIPT;charset=utf-8,1", Some("module")),
            ("application/javascript; charset=utf8 ,1", Some("module")),
            ("  text/javascript ; charset=utf-8 ,1", Some("module")),
            ("application/json,{}", Some("json")),
            ("application/wasm,abc", Some("wasm")),
            ("Application/json,{}", None),
            ("text/plain,hi", None),
            ("text/javascript", None),
            (",hi", None),
            ("/javascript,hi", None),
            ("text/,hi", None),
        ] {
            assert_eq!(
                mime_to_format(extract_data_mime(pathname)),
                want,
                "{pathname}"
            );
        }
    }

    /// FASTDIFF: `Module.registerHooks` (CJS require, ESM `import()`, `import.meta.resolve`,
    /// chaining, `shortCircuit`, `deregister`, and TypedArray/Buffer source decoding) gives
    /// identical output with `Cx::set_human_fast_paths` on or off.
    #[test]
    fn fast_paths_off_gives_the_same_results() {
        use std::sync::{Arc, Mutex, PoisonError};

        use crate::{ClockKind, Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

        let code = r#"
import Module, { registerHooks, createRequire } from 'node:module';
const out = [];
let regCode = '';
try { Module.register('./x.mjs'); } catch (e) { regCode = e.name + ':' + e.code; }
out.push(regCode);
const order = [];
const h1 = registerHooks({
  resolve(spec, ctx, next) {
    order.push('r1:' + spec);
    if (spec === 'v:cjs') return { url: 'v:cjs', format: 'commonjs', shortCircuit: true };
    if (spec === 'v:esm') return { url: 'v:esm', shortCircuit: true };
    if (spec === 'v:json') return { url: 'v:json', shortCircuit: true };
    return next(spec, ctx);
  },
  load(url, ctx, next) {
    order.push('l1:' + url);
    if (url === 'v:cjs') {
      return {
        format: 'commonjs',
        source: new TextEncoder().encode('exports.a = 1;'),
        shortCircuit: true,
      };
    }
    if (url === 'v:esm') {
      return {
        format: 'module',
        source: Buffer.from('import j from "v:json" with { type: "json" }; export const sum = j.v + 10;'),
        shortCircuit: true,
      };
    }
    if (url === 'v:json') {
      return {
        format: 'json',
        source: new Uint8Array(Buffer.from('\uFEFF{"v":32}')),
        shortCircuit: true,
      };
    }
    return next(url, ctx);
  },
});
const h2 = registerHooks({
  resolve(spec, ctx, next) {
    order.push('r2:' + spec);
    return next(spec, ctx);
  },
  load(url, ctx, next) {
    order.push('l2:' + url);
    return next(url, ctx);
  },
});
const req = createRequire('/tmp/entry.js');
out.push(
  Object.isFrozen(h1),
  h1.constructor.name,
  req('v:cjs').a,
  import.meta.resolve('v:esm'),
  (await import('v:esm')).sum,
);
h2.deregister();
h1.deregister();
h1.deregister();
out.push(order.join(','));
print(out.join('|'));
"#;
        let run = |on: bool| -> (u8, String) {
            let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::<u8>::new()));
            let opts = RuntimeOptions {
                entry: Entry::Eval {
                    code: code.to_string(),
                    kind: EntryKind::Module,
                },
                stdio: Stdio::Capture(Arc::clone(&buf)),
                clock: ClockKind::Test,
                ..RuntimeOptions::default()
            };
            let status = std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn(move || {
                    let mut rt = Runtime::new(opts).ok()?;
                    let _ = rt.isolate().with_cx(|cx| {
                        // Pre-load `Buffer` and `process` before disabling fast paths.
                        let g = cx.global();
                        let _ = cx.get(g, "Buffer")?;
                        let _ = cx.get(g, "process")?;
                        cx.set_human_fast_paths(on);
                        Ok(())
                    });
                    Some(rt.run_main())
                })
                .ok()
                .and_then(|t| t.join().ok())
                .flatten()
                .unwrap_or(u8::MAX);
            let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
                .into_owned();
            (status, out)
        };
        let (s_on, out_on) = run(true);
        let (s_off, out_off) = run(false);
        assert_eq!(s_on, 0, "{out_on}");
        assert_eq!(s_off, 0, "{out_off}");
        assert_eq!(out_on, out_off);
        assert!(
            out_on.starts_with("Error:ERR_METHOD_NOT_IMPLEMENTED|true|ModuleHooks|1|v:esm|42|"),
            "{out_on}"
        );
    }
}

// Ported for ep9 from Node.js lib/internal/modules/cjs/loader.js, lib/internal/modules/helpers.js,
// lib/internal/source_map/source_map_cache.js and lib/internal/modules/run_main.js. Read from the
// sources in the node v24.22.1 binary (the e2e reference node). MIT (THIRD-PARTY-LICENSE, "Node.js"):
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

//! `node:module`: the class `Module`, node's CommonJS loader, `package.json` resolver, and
//! synchronous module hooks (`Module.registerHooks`) in Rust (`HostTable`, plan `STD-RUST`, lanes
//! `sr-module` and `sr-module-hooks`).
//!
//! ```text
//!  make ─► Module (HostTable) + Module.prototype + ModuleData record ─► class::opened
//!  require / require.resolve / import ─► unchanged? cjs.rs : load.rs (reads replaced members)
//!  Module._findPath / findPackageJSON ─► resolve.rs (exports, imports, package.json caches)
//!  Module.registerHooks ─► hooks.rs (lazy HooksData, chains, ESM graph walk)
//! ```
//!
//! Every JS value lives in `ModuleData` (`Data<'s>`), `HooksData`, or `K.loader`; Rust keeps no
//! JS value between calls (H40 rule 4) and holds no `RefCell` borrow across a call into JS
//! (H40 rule 12).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod hooks;
mod load;
mod resolve;

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostTable, IntrinsicId, JsArray, JsObject, JsResult, JsStr,
    JsString, Local, ObjectClass, PropAttrs, PropertyDescriptor,
};

use super::buffer::check::old_kind;
use super::crypto::data::Data;
use super::errors::{self, Code, Text, validate};
use super::source_map::cache as source_map;
use super::{fs, path as node_path, path_win32, shared, string_arg};
use crate::keep;
use crate::load::{self as code_load, EnableError, Enabled};
use crate::module::class::{self, Class};
use crate::module::{builtin, cjs, plain};

/// Stack trace filename for `Module` and CJS loader functions.
pub(super) const LOADER_FILE: &str = "node:internal/modules/cjs/loader";

/// Bit flags stored as an int32 in [`ModuleItem::Flags`].
pub(super) const FLAG_PATCHED: i32 = 1 << 0;
pub(super) const FLAG_IS_PRELOADING: i32 = 1 << 1;
pub(super) const FLAG_CHANGED_ONCE: i32 = 1 << 2;

/// Indices in the `ModuleData` record (`Data<'s>`).
#[derive(Clone, Copy)]
pub(super) enum ModuleItem {
    /// Keep table `K`.
    K = 0,
    /// `K.loader` array.
    ClassList,
    /// `Module` constructor function.
    Module,
    /// `Module.prototype` object.
    Proto,
    /// Initial `Module._cache` (`K.cjs`).
    Cache,
    /// Initial `Module._pathCache` (`{ __proto__: null }`).
    PathCache,
    /// Initial `Module._extensions`.
    Extensions,
    /// `WeakMap` `parents` (shared with `class.rs`).
    Parents,
    /// `WeakMap` `fields`: `module -> { lastParent, source, exported, visited, exportNames }`.
    Fields,
    /// Null-proto cache `parent.path + "\0" + request -> filename`.
    RelResolveCache,
    /// Frozen array `Module.builtinModules`.
    BuiltinModules,
    /// Frozen object `Module.constants`.
    Constants,
    /// `SourceMap` class (`super::source_map::cache`).
    SourceMap,
    /// Internal `modulePaths` array (separate from `Module.globalPaths`).
    ModulePaths,
    /// Initial `Module.globalPaths` array (copied from `modulePaths`).
    GlobalPaths,
    /// Current `_stat` function.
    StatFn,
    /// Original default `_stat` function.
    DefaultStatFn,
    /// Original `Module._stat` getter (for `own_is_as(..., true)`).
    GetStatFn,
    /// Current `_readPackage` function.
    ReadPackageFn,
    /// Original default `_readPackage` function.
    DefaultReadPackageFn,
    /// Original `Module._readPackage` getter (for `own_is_as(..., true)`).
    GetReadPackageFn,
    /// Current `Module.wrap` function.
    WrapFn,
    /// Current `Module.wrapper` value (initially `wrapperProxy`).
    WrapperProxy,
    /// Frozen CJS conditions array.
    CjsConditionsArray,
    /// CJS conditions `Set`.
    CjsConditionsSet,
    /// Lazy `HooksData` record (undefined until `registerHooks` is called).
    Hooks,
    /// Lazy `Map`: `jsonPath -> { data, exists: true, path }`.
    Packages,
    /// Lazy `Map`: `dir -> known | null`.
    Nearest,
    /// Lazy `Set`: emitted `DEP0155` warning keys.
    EmittedWarnings,
    /// Int32 bitmask: `FLAG_PATCHED | FLAG_IS_PRELOADING | FLAG_CHANGED_ONCE`.
    Flags,
    /// Initial functions for `is_unchanged`.
    FirstLoad,
    FirstResolveFilename,
    FirstFindPath,
    FirstResolveLookupPaths,
    FirstNodeModulePaths,
    FirstProtoLoad,
    FirstProtoRequire,
    FirstProtoCompile,
    /// Interned property keys for `is_unchanged` and hot paths.
    KeyLoad,
    KeyResolveFilename,
    KeyFindPath,
    KeyResolveLookupPaths,
    KeyNodeModulePaths,
    KeyCache,
    KeyExtensions,
    KeyPathCache,
    KeyStat,
    KeyReadPackage,
    KeyProtoLoad,
    KeyProtoRequire,
    KeyProtoCompile,
    KeyDirname,
    KeyIsAbsolute,
    KeyMods,
    /// Template object for `new Module(id)` (6 own properties, `Module.prototype`).
    NewModuleLike,
    /// `cx.prototype_changes()` epoch when `Module.prototype -> Object.prototype` was last verified
    /// free of `id`/`path`/`filename`/`loaded`/`children` own properties.
    NewModuleProtoEpoch,
    /// The 5 module symbols from `class.rs`:
    /// `kIsMainSymbol`, `kIsCachedByESMLoader`, `kURL`, `kFormat`, `kIsExecuting`.
    SymIsMain,
    SymIsCachedByEsm,
    SymUrl,
    SymFormat,
    SymIsExecuting,
    /// Captured `Array.prototype.{includes, push, join}`.
    ArrayIncludes,
    ArrayPush,
    ArrayJoin,
    /// Lazy null-proto shadow map of `(cache_key -> resolved)` entries written to
    /// `Module._pathCache` by fast `require.resolve`, so `is_unchanged` can distinguish them
    /// from user-injected `_pathCache` entries.
    PathCacheOwned,
    /// `kEmptyObject`: frozen null-proto empty object.
    EmptyObject,
}

const ITEMS: usize = ModuleItem::EmptyObject as usize + 1;

impl From<ModuleItem> for u64 {
    fn from(item: ModuleItem) -> u64 {
        item as u64
    }
}

pub(super) fn flags(cx: &Cx<'_>, data: Data<'_>) -> i32 {
    data.item(cx, ModuleItem::Flags).as_int32().unwrap_or(0)
}

pub(super) fn set_flag<'s>(cx: &mut Cx<'s>, data: Data<'s>, bit: i32, on: bool) -> JsResult<()> {
    let cur = flags(cx, data);
    let next = if on { cur | bit } else { cur & !bit };
    if next != cur {
        data.put(cx, ModuleItem::Flags, Local::int32(next))?;
    }
    Ok(())
}

pub(super) fn has_flag(cx: &Cx<'_>, data: Data<'_>, bit: i32) -> bool {
    flags(cx, data) & bit != 0
}

pub(super) fn k_of<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    data.object(cx, ModuleItem::K)
}

/// Non-generic wrappers for cold `node:module` paths (same idiom as `node/errors/mod.rs`),
/// keeping one outlined copy of each `Cx` operation instead of monomorphizing across ~500 sites.
#[inline(never)]
pub(super) fn set_own_property<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s, JsObject>,
    key: &str,
    v: Local<'s>,
) -> JsResult<()> {
    cx.create_data_property_or_throw(target, key, v)
}

#[inline(never)]
pub(super) fn get_prop<'s>(cx: &mut Cx<'s>, target: Local<'s>, key: &str) -> JsResult<Local<'s>> {
    cx.get_v(target, key)
}

#[inline(never)]
pub(super) fn put_prop<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s>,
    key: &str,
    v: Local<'s>,
) -> JsResult<()> {
    cx.put(target, key, v)
}

#[inline(never)]
pub(super) fn js_str<'s>(cx: &mut Cx<'s>, s: &str) -> JsResult<Local<'s, JsString>> {
    cx.new_string(s)
}

#[inline(never)]
pub(super) fn rust_str<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    cx.to_rust_string(v)
}

#[inline(never)]
pub(super) fn call_js<'s>(
    cx: &mut Cx<'s>,
    callee: Local<'s>,
    this: Local<'s>,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    cx.call(callee, this, args)
}

/// True iff `typeof v === 'object' && v !== null` (excludes callable functions).
#[inline]
pub(super) fn is_non_callable_object(v: Local<'_>) -> bool {
    v.is_object() && !v.is_callable()
}

// ---- built-in id helpers (lib/internal/bootstrap/realm.js) --------------------------------------

pub(super) fn can_be_required_without_scheme(id: &str) -> bool {
    builtin::is_bare(id)
}

pub(super) fn can_be_required_by_users(id: &str) -> bool {
    builtin::is_bare(id) || builtin::PREFIXED.contains(&id)
}

pub(super) fn normalize_requirable_id(id: &str) -> Option<&str> {
    if let Some(rest) = id.strip_prefix("node:") {
        can_be_required_by_users(rest).then_some(rest)
    } else {
        builtin::is_bare(id).then_some(id)
    }
}

// ---- path helpers (respect user patches to `require('node:path')` when loaded) ------------------

fn loaded_path_module<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let k = k_of(cx, data)?;
    let mods_key = data.key(cx, ModuleItem::KeyMods)?;
    Ok(keep::mods_get_by(cx, (k, mods_key), "node:path")?.as_object())
}

#[inline(never)]
fn call_path_method<'s>(
    cx: &mut Cx<'s>,
    path_mod: Local<'s, JsObject>,
    method: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = cx.get(path_mod, method)?;
    call_js(cx, f, path_mod.into(), args)
}

#[inline(never)]
fn call_path_strs<'s>(
    cx: &mut Cx<'s>,
    path_mod: Local<'s, JsObject>,
    method: &str,
    parts: &[&str],
) -> JsResult<String> {
    let f = cx.get(path_mod, method)?;
    let mut args = cx.args_builder();
    for part in parts {
        let s = js_str(cx, part)?;
        args.push(cx, s)?;
    }
    let out = cx.call_built(f, path_mod, args)?;
    rust_str(cx, out)
}

pub(super) fn path_dirname<'s>(cx: &mut Cx<'s>, data: Data<'s>, p: &str) -> JsResult<String> {
    if let Some(path_mod) = loaded_path_module(cx, data)? {
        return call_path_strs(cx, path_mod, "dirname", &[p]);
    }
    Ok(if cfg!(windows) {
        path_win32::dirname(p)
    } else {
        node_path::dirname_str(p)
    })
}

pub(super) fn path_dirname_val<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(path_mod) = loaded_path_module(cx, data)? {
        let key = data.key(cx, ModuleItem::KeyDirname)?;
        let f = cx.get(path_mod, key)?;
        return call_js(cx, f, path_mod.into(), &[v]);
    }
    let p = string_arg(cx, v, "path")?;
    let out = if cfg!(windows) {
        path_win32::dirname(&p)
    } else {
        node_path::dirname_str(&p)
    };
    Ok(js_str(cx, &out)?.into())
}

pub(super) fn path_basename<'s>(cx: &mut Cx<'s>, data: Data<'s>, p: &str) -> JsResult<String> {
    if let Some(path_mod) = loaded_path_module(cx, data)? {
        return call_path_strs(cx, path_mod, "basename", &[p]);
    }
    Ok(if cfg!(windows) {
        path_win32::basename(p, None)
    } else {
        node_path::basename_str(p, None)
    })
}

pub(super) fn path_basename_val<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
) -> JsResult<String> {
    if let Some(path_mod) = loaded_path_module(cx, data)? {
        let out = call_path_method(cx, path_mod, "basename", &[v])?;
        return rust_str(cx, out);
    }
    let p = string_arg(cx, v, "path")?;
    Ok(if cfg!(windows) {
        path_win32::basename(&p, None)
    } else {
        node_path::basename_str(&p, None)
    })
}

pub(super) fn path_is_absolute<'s>(cx: &mut Cx<'s>, data: Data<'s>, p: &str) -> JsResult<bool> {
    if let Some(path_mod) = loaded_path_module(cx, data)? {
        let arg = js_str(cx, p)?;
        let out = call_path_method(cx, path_mod, "isAbsolute", &[arg.into()])?;
        return Ok(cx.to_boolean(out));
    }
    Ok(if cfg!(windows) {
        path_win32::is_absolute(p)
    } else {
        p.starts_with('/')
    })
}

pub(super) fn path_is_absolute_val<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
) -> JsResult<bool> {
    if let Some(path_mod) = loaded_path_module(cx, data)? {
        let out = call_path_method(cx, path_mod, "isAbsolute", &[v])?;
        return Ok(cx.to_boolean(out));
    }
    let p = string_arg(cx, v, "path")?;
    Ok(if cfg!(windows) {
        path_win32::is_absolute(&p)
    } else {
        p.starts_with('/')
    })
}

pub(super) fn path_normalize<'s>(cx: &mut Cx<'s>, data: Data<'s>, p: &str) -> JsResult<String> {
    if let Some(path_mod) = loaded_path_module(cx, data)? {
        return call_path_strs(cx, path_mod, "normalize", &[p]);
    }
    Ok(if cfg!(windows) {
        path_win32::normalize(p)
    } else {
        node_path::normalize_str(p)
    })
}

pub(super) fn path_resolve<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    parts: &[&str],
) -> JsResult<String> {
    if let Some(path_mod) = loaded_path_module(cx, data)? {
        return call_path_strs(cx, path_mod, "resolve", parts);
    }
    resolve_native(cx, parts)
}

#[inline(never)]
fn resolve_native(cx: &mut Cx<'_>, parts: &[&str]) -> JsResult<String> {
    let owned: Vec<String> = parts
        .iter()
        .map(|s| (*s).to_owned())
        .collect::<Vec<String>>();
    if cfg!(windows) {
        node_path::with_cwd(cx, |c| path_win32::resolve(&owned, c))
    } else {
        let cwd = shared(cx)?.proc.cwd.display().to_string();
        Ok(node_path::resolve_str(&owned, &cwd))
    }
}

pub(super) fn path_resolve_val<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    part: Local<'s>,
) -> JsResult<String> {
    if let Some(p) = loaded_path_module(cx, data)? {
        let out = call_path_method(cx, p, "resolve", &[part])?;
        return rust_str(cx, out);
    }
    validate::string(cx, part, "paths[0]".into())?;
    let s = rust_str(cx, part)?;
    resolve_native(cx, &[&s])
}

fn path_resolve_with_tail<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    part: Local<'s>,
    tail: &str,
) -> JsResult<String> {
    if let Some(p) = loaded_path_module(cx, data)? {
        let tail_js = js_str(cx, tail)?;
        let out = call_path_method(cx, p, "resolve", &[part, tail_js.into()])?;
        return rust_str(cx, out);
    }
    validate::string(cx, part, "paths[0]".into())?;
    let s = rust_str(cx, part)?;
    resolve_native(cx, &[&s, tail])
}

pub(super) fn path_join<'s>(cx: &mut Cx<'s>, data: Data<'s>, parts: &[&str]) -> JsResult<String> {
    if let Some(path_mod) = loaded_path_module(cx, data)? {
        return call_path_strs(cx, path_mod, "join", parts);
    }
    if cfg!(windows) {
        let owned: Vec<String> = parts
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<Vec<String>>();
        return Ok(path_win32::join(&owned));
    }
    let mut joined = String::new();
    for &part in parts {
        if part.is_empty() {
            continue;
        }
        if !joined.is_empty() {
            joined.push('/');
        }
        joined.push_str(part);
    }
    if joined.is_empty() {
        return Ok(".".to_owned());
    }
    Ok(node_path::normalize_str(&joined))
}

pub(super) fn path_to_namespaced<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    p: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(path_mod) = loaded_path_module(cx, data)? {
        return call_path_method(cx, path_mod, "toNamespacedPath", &[p]);
    }
    if !cfg!(windows) {
        return Ok(p);
    }
    let Some(s) = p.as_string() else {
        return Ok(p);
    };
    let text = rust_str(cx, s.into())?;
    if text.is_empty() {
        return Ok(p);
    }
    node_path::namespaced(cx, &text)
}

pub(super) fn path_sep() -> &'static str {
    if cfg!(windows) { "\\" } else { "/" }
}

pub(super) fn path_delimiter() -> char {
    if cfg!(windows) { ';' } else { ':' }
}

pub(super) fn is_relative(p: &str) -> bool {
    let b = p.as_bytes();
    if b.first() != Some(&b'.') {
        return false;
    }
    p.len() == 1
        || p == ".."
        || p.starts_with("./")
        || p.starts_with("../")
        || (cfg!(windows) && (p.starts_with(".\\") || p.starts_with("..\\")))
}

// ---- lazy `node:process` helpers ----------------------------------------------------------------

pub(super) fn lazy_process<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s>> {
    let k = k_of(cx, data)?;
    super::get(cx, k, "node:process")
}

#[cold]
#[inline(never)]
pub(super) fn emit_warning<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    message: &str,
    kind: &str,
    code: Option<&str>,
) -> JsResult<()> {
    let process = lazy_process(cx, data)?;
    let emit = get_prop(cx, process, "emitWarning")?;
    let msg = js_str(cx, message)?;
    let kind = js_str(cx, kind)?;
    if let Some(code) = code {
        let code = js_str(cx, code)?;
        call_js(cx, emit, process, &[msg.into(), kind.into(), code.into()])?;
    } else {
        call_js(cx, emit, process, &[msg.into(), kind.into()])?;
    }
    Ok(())
}

#[cold]
#[inline(never)]
pub(super) fn emit_experimental_warning<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    feature: &str,
) -> JsResult<()> {
    let mut msg = String::with_capacity(feature.len() + 58);
    msg.push_str(feature);
    msg.push_str(" is an experimental feature and might change at any time");
    emit_warning(cx, data, &msg, "ExperimentalWarning", None)
}

// ---- node's `isURL` check (lib/internal/url.js) -------------------------------------------------

/// `Boolean(self?.href && self.protocol && self.auth === undefined && self.path === undefined)`.
pub(super) fn is_url_like<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    if v.is_undefined_or_null() {
        return Ok(false);
    }
    let href = get_prop(cx, v, "href")?;
    if !cx.to_boolean(href) {
        return Ok(false);
    }
    let proto = get_prop(cx, v, "protocol")?;
    if !cx.to_boolean(proto) {
        return Ok(false);
    }
    if !get_prop(cx, v, "auth")?.is_undefined() {
        return Ok(false);
    }
    Ok(get_prop(cx, v, "path")?.is_undefined())
}

// ---- error helpers ------------------------------------------------------------------------------

#[cold]
#[inline(never)]
pub(super) fn throw_invalid_module_specifier(
    cx: &mut Cx<'_>,
    request: &str,
    reason: &str,
    base: Option<&str>,
) -> ep9_vm::Throw {
    let mut text = Text::new();
    text.push_all(["Invalid module \"", request, "\" ", reason]);
    if let Some(base) = base.filter(|b| !b.is_empty()) {
        text.push_all([" imported from ", base]);
    }
    errors::throw(cx, Code::InvalidModuleSpecifier, text)
}

#[cold]
#[inline(never)]
pub(super) fn throw_unknown_builtin_module(cx: &mut Cx<'_>, id: &str) -> ep9_vm::Throw {
    errors::throw_with(cx, Code::UnknownBuiltinModule, &[id])
}

#[cold]
#[inline(never)]
pub(super) fn throw_unknown_module_format(
    cx: &mut Cx<'_>,
    format: &str,
    url: &str,
) -> ep9_vm::Throw {
    errors::throw_with(cx, Code::UnknownModuleFormat, &[format, url])
}

#[cold]
#[inline(never)]
pub(super) fn throw_method_not_implemented(cx: &mut Cx<'_>, name: &str) -> ep9_vm::Throw {
    errors::throw_with(cx, Code::MethodNotImplemented, &[name])
}

// ---- make `node:module` -------------------------------------------------------------------------

#[inline(never)]
fn put_item<'s>(cx: &mut Cx<'s>, data: Data<'s>, item: ModuleItem, v: Local<'s>) -> JsResult<()> {
    data.put(cx, item, v)
}

/// Makes the `node:module` export (`Module` constructor with all static properties and prototype
/// members) and registers it with `module/class.rs`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let class = class::of(cx, k)?;
    let data = Data::new::<ITEMS>(cx);
    put_item(cx, data, ModuleItem::K, k.into())?;
    put_item(cx, data, ModuleItem::ClassList, class.list().into())?;
    put_item(cx, data, ModuleItem::Flags, Local::int32(0))?;

    for (item, name) in [
        (ModuleItem::KeyLoad, "_load"),
        (ModuleItem::KeyResolveFilename, "_resolveFilename"),
        (ModuleItem::KeyFindPath, "_findPath"),
        (ModuleItem::KeyResolveLookupPaths, "_resolveLookupPaths"),
        (ModuleItem::KeyNodeModulePaths, "_nodeModulePaths"),
        (ModuleItem::KeyCache, "_cache"),
        (ModuleItem::KeyExtensions, "_extensions"),
        (ModuleItem::KeyPathCache, "_pathCache"),
        (ModuleItem::KeyStat, "_stat"),
        (ModuleItem::KeyReadPackage, "_readPackage"),
        (ModuleItem::KeyProtoLoad, "load"),
        (ModuleItem::KeyProtoRequire, "require"),
        (ModuleItem::KeyProtoCompile, "_compile"),
        (ModuleItem::KeyDirname, "dirname"),
        (ModuleItem::KeyIsAbsolute, "isAbsolute"),
        (ModuleItem::KeyMods, "mods"),
    ] {
        let key = cx.key(name);
        put_item(cx, data, item, key.value())?;
    }

    let proto = class.proto(cx)?;
    let cache = keep::cjs_cache(cx, k)?;
    let extensions = class.extensions();
    let parents = class.parents(cx)?;
    let path_cache = cx.new_object_with_proto(Local::null());
    // Migrate any pre-open `require.resolve` entries into `Module._pathCache` (mirroring up to
    // 16 entries in `PathCacheOwned`; above 16 we store `Local::boolean(true)` as an O(1) marker).
    let preopen = shared(cx)?.loader.borrow_mut().take_resolved_path_cache();
    if !preopen.is_empty() {
        let owned = if preopen.len() <= 16 {
            Some(cx.new_object_with_proto(Local::null()))
        } else {
            None
        };
        for (k_str, v_str) in preopen {
            let k_js = cx.new_string(&k_str)?;
            let k_key = cx.to_property_key(k_js)?;
            let v_js = cx.new_string(&v_str)?;
            cx.put(path_cache, k_key, v_js)?;
            if let Some(owned_obj) = owned {
                cx.put(owned_obj, k_key, v_js)?;
            }
        }
        if let Some(owned_obj) = owned {
            put_item(cx, data, ModuleItem::PathCacheOwned, owned_obj.into())?;
        } else {
            put_item(cx, data, ModuleItem::PathCacheOwned, Local::boolean(true))?;
        }
    }
    let rel_cache = cx.new_object_with_proto(Local::null());
    let empty = cx.new_object_with_proto(Local::null());
    freeze_object(cx, empty)?;

    let wm_proto = cx.intrinsic(IntrinsicId::WeakMapPrototype);
    let fields = cx.new_collection(wm_proto, ObjectClass::WeakMap);

    for (item, val) in [
        (ModuleItem::Proto, proto.into()),
        (ModuleItem::Cache, cache),
        (ModuleItem::PathCache, path_cache.into()),
        (ModuleItem::Extensions, extensions),
        (ModuleItem::Parents, parents),
        (ModuleItem::Fields, fields.into()),
        (ModuleItem::RelResolveCache, rel_cache.into()),
        (ModuleItem::EmptyObject, empty.into()),
    ] {
        put_item(cx, data, item, val)?;
    }

    for (i, item) in [
        ModuleItem::SymIsMain,
        ModuleItem::SymIsCachedByEsm,
        ModuleItem::SymUrl,
        ModuleItem::SymFormat,
        ModuleItem::SymIsExecuting,
    ]
    .into_iter()
    .enumerate()
    {
        let sym = class.symbol(cx, i)?;
        put_item(cx, data, item, sym.into())?;
    }

    // Capture Array.prototype.{includes, push} and the primordial Array.prototype.join for
    // `updateChildren` and `_findPath`.
    let arr_proto = cx.intrinsic(IntrinsicId::ArrayPrototype);
    let arr_includes = get_prop(cx, arr_proto.into(), "includes")?;
    let arr_push = get_prop(cx, arr_proto.into(), "push")?;
    let arr_join = match keep::own(cx, keep::Own::ArrayJoin) {
        Ok(v) if !v.is_undefined() => v,
        _ => get_prop(cx, arr_proto.into(), "join")?,
    };
    put_item(cx, data, ModuleItem::ArrayIncludes, arr_includes)?;
    put_item(cx, data, ModuleItem::ArrayPush, arr_push)?;
    put_item(cx, data, ModuleItem::ArrayJoin, arr_join)?;

    // Frozen `builtinModules`, `constants`, `SourceMap`, and CJS conditions.
    let builtins = make_builtin_modules(cx)?;
    let constants = make_constants(cx)?;
    let sm = super::source_map::cache::class(cx, k)?;
    let (cond_arr, cond_set) = make_cjs_conditions(cx)?;
    for (item, val) in [
        (ModuleItem::BuiltinModules, builtins.into()),
        (ModuleItem::Constants, constants.into()),
        (ModuleItem::SourceMap, sm),
        (ModuleItem::CjsConditionsArray, cond_arr.into()),
        (ModuleItem::CjsConditionsSet, cond_set.into()),
    ] {
        put_item(cx, data, item, val)?;
    }

    // Build accessor & helper functions via HostTable (so they have proper stack frames and names).
    let helper_bag = cx.new_object_with_proto(Local::null());
    cx.define_host_members(helper_bag, helper_fns_table, data.value())?;

    let default_stat = get_prop(cx, helper_bag.into(), "stat")?;
    let default_read_pkg = get_prop(cx, helper_bag.into(), "_readPackage")?;
    let default_wrap = get_prop(cx, helper_bag.into(), "wrap")?;
    let get_stat = get_prop(cx, helper_bag.into(), "get_stat")?;
    let set_stat = get_prop(cx, helper_bag.into(), "set_stat")?;
    let get_wrap = get_prop(cx, helper_bag.into(), "get_wrap")?;
    let set_wrap = get_prop(cx, helper_bag.into(), "set_wrap")?;
    let get_wrapper = get_prop(cx, helper_bag.into(), "get_wrapper")?;
    let set_wrapper = get_prop(cx, helper_bag.into(), "set_wrapper")?;
    let get_read_pkg = get_prop(cx, helper_bag.into(), "get_read_pkg")?;
    let set_read_pkg = get_prop(cx, helper_bag.into(), "set_read_pkg")?;
    let proxy_set = get_prop(cx, helper_bag.into(), "proxy_set")?;
    let proxy_define = get_prop(cx, helper_bag.into(), "proxy_define")?;

    for (item, val) in [
        (ModuleItem::StatFn, default_stat),
        (ModuleItem::DefaultStatFn, default_stat),
        (ModuleItem::GetStatFn, get_stat),
        (ModuleItem::ReadPackageFn, default_read_pkg),
        (ModuleItem::DefaultReadPackageFn, default_read_pkg),
        (ModuleItem::GetReadPackageFn, get_read_pkg),
        (ModuleItem::WrapFn, default_wrap),
    ] {
        put_item(cx, data, item, val)?;
    }

    // Build `wrapper` array and `wrapperProxy`.
    let w0 = js_str(
        cx,
        "(function (exports, require, module, __filename, __dirname) { ",
    )?;
    let w1 = js_str(cx, "\n});")?;
    let wrapper = cx.create_array_from_list(&[w0.into(), w1.into()])?;
    let handler = cx.new_object_with_proto(Local::null());
    set_own_property(cx, handler, "set", proxy_set)?;
    set_own_property(cx, handler, "defineProperty", proxy_define)?;
    let wrapper_proxy = cx.proxy_create(wrapper, handler)?;
    put_item(cx, data, ModuleItem::WrapperProxy, wrapper_proxy.into())?;

    // Initialize `modulePaths` and `globalPaths` from startup environment (matching node).
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(|v| v.to_string_lossy().into_owned());
    let node_path_env = std::env::var_os("NODE_PATH").map(|v| v.to_string_lossy().into_owned());
    let exec_path = shared(cx)?.proc.exec_path.clone();
    let (module_paths, global_paths) = compute_init_paths(
        cx,
        data,
        home.as_deref(),
        node_path_env.as_deref(),
        &exec_path,
    )?;
    put_item(cx, data, ModuleItem::ModulePaths, module_paths.into())?;
    put_item(cx, data, ModuleItem::GlobalPaths, global_paths.into())?;

    // Build the `Module` constructor (`function_class`: writable `prototype`, callable without `new`).
    let module_ctor = cx.new_host_class(module_class_head, data.value(), None)?;
    put_item(cx, data, ModuleItem::Module, module_ctor.into())?;
    // Point `Module.prototype` to the pre-existing prototype object from `class.rs`.
    cx.set(module_ctor, "prototype", proto, true)?;

    // Define static members on `Module` in node 24.22.1's exact own-key order.
    let module_obj: Local<'s, JsObject> = module_ctor.into();
    define_accessor(cx, module_obj, "_stat", get_stat, set_stat, true)?;
    cx.define_host_members(module_ctor, statics_1, data.value())?;
    define_accessor(cx, module_obj, "wrap", get_wrap, set_wrap, false)?;
    define_accessor(cx, module_obj, "wrapper", get_wrapper, set_wrapper, false)?;
    cx.define_host_members(module_ctor, statics_2, data.value())?;
    define_accessor(
        cx,
        module_obj,
        "_readPackage",
        get_read_pkg,
        set_read_pkg,
        true,
    )?;
    cx.define_host_members(module_ctor, statics_3, data.value())?;

    // Replace the 6 lazy accessors on `Module.prototype` with the real prototype members.
    install_prototype(cx, proto, data)?;

    // Store initial function references and interned keys for fast `is_unchanged` checks.
    let first_load = get_prop(cx, module_ctor.into(), "_load")?;
    let first_resolve_filename = get_prop(cx, module_ctor.into(), "_resolveFilename")?;
    let first_find_path = get_prop(cx, module_ctor.into(), "_findPath")?;
    let first_resolve_lookup = get_prop(cx, module_ctor.into(), "_resolveLookupPaths")?;
    let first_node_module_paths = get_prop(cx, module_ctor.into(), "_nodeModulePaths")?;
    let first_proto_load = get_prop(cx, proto.into(), "load")?;
    let first_proto_require = get_prop(cx, proto.into(), "require")?;
    let first_proto_compile = get_prop(cx, proto.into(), "_compile")?;
    let main_mod = keep::main_module(cx, k)?;
    if !main_mod.is_undefined()
        && let Some(req_obj) = first_proto_require.as_object()
    {
        set_own_property(cx, req_obj, "main", main_mod)?;
    }

    for (item, val) in [
        (ModuleItem::FirstLoad, first_load),
        (ModuleItem::FirstResolveFilename, first_resolve_filename),
        (ModuleItem::FirstFindPath, first_find_path),
        (ModuleItem::FirstResolveLookupPaths, first_resolve_lookup),
        (ModuleItem::FirstNodeModulePaths, first_node_module_paths),
        (ModuleItem::FirstProtoLoad, first_proto_load),
        (ModuleItem::FirstProtoRequire, first_proto_require),
        (ModuleItem::FirstProtoCompile, first_proto_compile),
    ] {
        put_item(cx, data, item, val)?;
    }

    class::opened(
        cx,
        k,
        data.value(),
        module_ctor.into(),
        first_load,
        first_proto_require,
        first_resolve_filename,
    )?;

    Ok(module_ctor.into())
}

fn define_accessor<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s, JsObject>,
    name: &str,
    get: Local<'s>,
    set: Local<'s>,
    configurable: bool,
) -> JsResult<()> {
    let desc = PropertyDescriptor {
        value: None,
        writable: None,
        get: Some(get),
        set: Some(set),
        enumerable: Some(false),
        configurable: Some(configurable),
    };
    cx.define_property_or_throw(target, name, desc)
}

/// Replaces the 6 lazy accessors on `Module.prototype` with the real members from
/// `module_proto_table` in place (without deleting properties, keeping `Module.prototype` in fast
/// shape mode).
fn install_prototype<'s>(
    cx: &mut Cx<'s>,
    proto: Local<'s, JsObject>,
    data: Data<'s>,
) -> JsResult<()> {
    let names = [
        "constructor",
        "isPreloading",
        "parent",
        "load",
        "require",
        "_compile",
    ];
    let tmp = cx.new_object_with_proto(Local::null());
    cx.define_host_members(tmp, module_proto_table, data.value())?;
    for name in names {
        if let Some(desc) = cx.get_own_property(tmp, name)? {
            cx.define_property_or_throw(proto, name, desc)?;
        }
    }
    Ok(())
}

// ---- HostTable definitions ----------------------------------------------------------------------

fn module_class_head(t: &mut HostTable) {
    t.file(LOADER_FILE);
    t.function_class("Module", 0, load::module_ctor);
}

fn module_proto_table(t: &mut HostTable) {
    t.file(LOADER_FILE);
    t.getter("constructor", proto_constructor)
        .named("get")
        .constructs()
        .attrs(PropAttrs::NONE);
    t.getter("isPreloading", proto_is_preloading)
        .named("get")
        .attrs(PropAttrs::NONE);
    t.accessor("parent", proto_get_parent, proto_set_parent)
        .named("deprecated")
        .constructs()
        .attrs(PropAttrs::NONE);
    t.method("load", 1, load::proto_load)
        .enumerable()
        .named("")
        .constructs();
    t.method("require", 1, load::proto_require)
        .enumerable()
        .named("")
        .constructs();
    t.method("_compile", 3, load::proto_compile)
        .enumerable()
        .named("")
        .constructs();
}

fn helper_fns_table(t: &mut HostTable) {
    t.file(LOADER_FILE);
    const HELPERS: [(&str, u32, HostFn, Option<&str>, bool); 13] = [
        ("stat", 1, default_stat, None, true),
        ("_readPackage", 1, default_read_package, None, false),
        ("wrap", 1, default_wrap, None, true),
        ("get_stat", 0, get_stat, Some("get"), false),
        ("set_stat", 1, set_stat, Some("set"), false),
        ("get_wrap", 0, get_wrap, Some("get"), false),
        ("set_wrap", 1, set_wrap, Some("set"), false),
        ("get_wrapper", 0, get_wrapper, Some("get"), false),
        ("set_wrapper", 1, set_wrapper, Some("set"), false),
        ("get_read_pkg", 0, get_read_package, Some("get"), false),
        ("set_read_pkg", 1, set_read_package, Some("set"), false),
        ("proxy_set", 4, wrapper_proxy_set, Some("set"), false),
        (
            "proxy_define",
            3,
            wrapper_proxy_define_property,
            Some("defineProperty"),
            false,
        ),
    ];
    for (prop, len, f, named, constructs) in HELPERS {
        let mut m = t.method(prop, len, f);
        if let Some(n) = named {
            m = m.named(n);
        }
        if constructs {
            m.constructs();
        }
    }
}

fn statics_1(t: &mut HostTable) {
    t.file(LOADER_FILE);
    for (name, item) in [
        ("_cache", ModuleItem::Cache),
        ("_pathCache", ModuleItem::PathCache),
        ("_extensions", ModuleItem::Extensions),
        ("globalPaths", ModuleItem::GlobalPaths),
    ] {
        t.item(name, item as u32).enumerable();
    }
}

fn statics_2(t: &mut HostTable) {
    t.file(LOADER_FILE);
    t.method("_debug", 0, debug_noop)
        .enumerable()
        .named("deprecated")
        .constructs();
    t.method("isBuiltin", 1, is_builtin).enumerable();
}

enum Static3 {
    Method(&'static str, u32, HostFn, Option<&'static str>, bool),
    Item(&'static str, ModuleItem),
}

fn statics_3(t: &mut HostTable) {
    use Static3::{Item, Method};
    t.file(LOADER_FILE);
    const ENTRIES: [Static3; 24] = [
        Method("_findPath", 3, load::find_path, Some(""), true),
        Method(
            "_nodeModulePaths",
            1,
            load::node_module_paths,
            Some(""),
            true,
        ),
        Method(
            "_resolveLookupPaths",
            2,
            load::resolve_lookup_paths,
            Some(""),
            true,
        ),
        Method("_load", 3, load::module_load, Some(""), true),
        Method(
            "_resolveFilename",
            4,
            load::resolve_filename,
            Some(""),
            true,
        ),
        Method("createRequire", 1, create_require, None, true),
        Method("_initPaths", 0, init_paths_method, Some(""), true),
        Method("_preloadModules", 1, preload_modules, Some(""), true),
        Method(
            "syncBuiltinESMExports",
            0,
            sync_builtin_esm_exports,
            None,
            true,
        ),
        Item("Module", ModuleItem::Module),
        Method("registerHooks", 1, register_hooks, None, true),
        Item("builtinModules", ModuleItem::BuiltinModules),
        Method("runMain", 0, run_main, Some("executeUserEntryPoint"), true),
        Method("register", 1, register_method, None, true),
        Item("constants", ModuleItem::Constants),
        Method("enableCompileCache", 1, enable_compile_cache, None, true),
        Method("findPackageJSON", 1, resolve::find_package_json, None, true),
        Method("flushCompileCache", 0, flush_compile_cache, None, false),
        Method("getCompileCacheDir", 0, get_compile_cache_dir, None, true),
        Method(
            "stripTypeScriptTypes",
            1,
            strip_typescript_types,
            None,
            true,
        ),
        Method("findSourceMap", 1, find_source_map, None, true),
        Item("SourceMap", ModuleItem::SourceMap),
        Method(
            "getSourceMapsSupport",
            0,
            get_source_maps_support,
            None,
            true,
        ),
        Method(
            "setSourceMapsSupport",
            1,
            set_source_maps_support,
            None,
            true,
        ),
    ];
    for entry in ENTRIES {
        match entry {
            Method(prop, len, f, named, constructs) => {
                let mut m = t.method(prop, len, f).enumerable();
                if let Some(n) = named {
                    m = m.named(n);
                }
                if constructs {
                    m.constructs();
                }
            }
            Item(prop, item) => {
                t.item(prop, item as u32).enumerable();
            }
        }
    }
}

// ---- initial static objects ---------------------------------------------------------------------

#[inline(never)]
pub(super) fn freeze_object<'s>(cx: &mut Cx<'s>, obj: Local<'s, JsObject>) -> JsResult<()> {
    if cx.set_own_integrity(obj, true)? {
        return Ok(());
    }
    cx.prevent_extensions(obj)?;
    let keys = cx.own_property_keys(obj)?;
    let len = cx.array_length(keys).unwrap_or(0);
    let frozen = PropertyDescriptor {
        writable: Some(false),
        configurable: Some(false),
        ..PropertyDescriptor::default()
    };
    for i in 0..len {
        let k = cx.get_index(keys, i)?;
        let key = cx.to_property_key(k)?;
        cx.define_property_or_throw(obj, key, frozen)?;
    }
    Ok(())
}

#[inline(never)]
pub(super) fn freeze_array<'s>(cx: &mut Cx<'s>, arr: Local<'s, JsArray>) -> JsResult<()> {
    cx.prevent_extensions(arr)?;
    cx.set_elements_integrity(arr, true);
    let non_writable = PropertyDescriptor {
        writable: Some(false),
        ..PropertyDescriptor::default()
    };
    cx.define_property_or_throw(arr, "length", non_writable)?;
    Ok(())
}

#[inline(never)]
fn make_builtin_modules<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsArray>> {
    let list = cx.new_array();
    let mut i = 0u64;
    for name in builtin::BARE {
        let s = js_str(cx, name)?;
        cx.create_data_property_index_or_throw(list, i, s)?;
        i += 1;
    }
    let mut buf = String::with_capacity(32);
    for name in builtin::PREFIXED {
        buf.clear();
        buf.push_str("node:");
        buf.push_str(name);
        let s = js_str(cx, &buf)?;
        cx.create_data_property_index_or_throw(list, i, s)?;
        i += 1;
    }
    freeze_array(cx, list)?;
    Ok(list)
}

#[inline(never)]
fn make_constants<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let status = cx.new_object_with_proto(Local::null());
    for (name, val) in [
        ("FAILED", 0),
        ("ENABLED", 1),
        ("ALREADY_ENABLED", 2),
        ("DISABLED", 3),
    ] {
        cx.create_data_property_or_throw(status, name, Local::int32(val))?;
    }
    freeze_object(cx, status)?;
    let constants = cx.new_object_with_proto(Local::null());
    set_own_property(cx, constants, "compileCacheStatus", status.into())?;
    freeze_object(cx, constants)?;
    Ok(constants)
}

#[inline(never)]
fn make_cjs_conditions<'s>(cx: &mut Cx<'s>) -> JsResult<(Local<'s, JsArray>, Local<'s, JsObject>)> {
    let addons = shared(cx)?.addons.allowed();
    let arr = cx.new_array();
    let set_proto = cx.intrinsic(IntrinsicId::SetPrototype);
    let set = cx.new_collection(set_proto, ObjectClass::Set);
    let items: &[&str] = if addons {
        &["require", "node", "node-addons", "module-sync"]
    } else {
        &["require", "node", "module-sync"]
    };
    let node = std::sync::Arc::clone(&shared(cx)?.node);
    let more = node.list("--conditions").iter().map(String::as_str);
    for (i, item) in items.iter().copied().chain(more).enumerate() {
        let s = js_str(cx, item)?;
        cx.create_data_property_index_or_throw(arr, i as u64, s)?;
        cx.collection_set(set, ObjectClass::Set, s, Local::undefined())?;
    }
    freeze_array(cx, arr)?;
    Ok((arr, set))
}

// ---- `Module.prototype` accessors ---------------------------------------------------------------

old_kind! {
    proto_constructor => proto_constructor_steps;
    proto_get_parent => proto_get_parent_steps;
    proto_set_parent => proto_set_parent_steps;
    default_stat => default_stat_steps;
    default_wrap => default_wrap_steps;
    debug_noop => debug_noop_steps;
    create_require => create_require_steps;
    init_paths_method => init_paths_steps;
    preload_modules => preload_modules_steps;
    sync_builtin_esm_exports => sync_builtin_esm_exports_steps;
    register_hooks => register_hooks_steps;
    run_main => run_main_steps;
    register_method => register_method_steps;
    enable_compile_cache => enable_compile_cache_steps;
    get_compile_cache_dir => get_compile_cache_dir_steps;
    strip_typescript_types => strip_typescript_types_steps;
    find_source_map => find_source_map_steps;
    get_source_maps_support => get_source_maps_support_steps;
    set_source_maps_support => set_source_maps_support_steps;
}

fn proto_constructor_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    Ok(data.item(cx, ModuleItem::Module))
}

fn proto_is_preloading<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let is = has_flag(cx, data, FLAG_IS_PRELOADING) || shared(cx)?.preloading.get();
    Ok(Local::boolean(is))
}

fn proto_get_parent_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    if !cx.can_be_held_weakly(this) {
        return Ok(Local::undefined());
    }
    let parents = data.item(cx, ModuleItem::Parents);
    Ok(cx
        .collection_get(parents, ObjectClass::WeakMap, this)?
        .unwrap_or(Local::undefined()))
}

fn proto_set_parent_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    if !cx.can_be_held_weakly(this) {
        return Err(cx.throw_type_error("Invalid value used as weak map key"));
    }
    let parents = data.item(cx, ModuleItem::Parents);
    cx.collection_set(parents, ObjectClass::WeakMap, this, args.get(0))?;
    Ok(Local::undefined())
}

// ---- `Module` accessors (`_stat`, `_readPackage`, `wrap`, `wrapper`) ----------------------------

pub(super) fn stat_path(path: &str) -> i32 {
    match std::fs::metadata(path) {
        Ok(meta) => i32::from(meta.is_dir()),
        Err(_) => -2,
    }
}

pub(super) fn realpath_str(path: &str) -> String {
    match std::fs::canonicalize(path).map(plain) {
        Ok(real) => real.display().to_string(),
        Err(_) => path.to_owned(),
    }
}

fn default_stat_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let path = string_arg(cx, args.get(0), "path")?;
    Ok(Local::int32(stat_path(&path)))
}

fn default_read_package<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let json_path = path_resolve_with_tail(cx, data, args.get(0), "package.json")?;
    resolve::read_package(cx, data, &json_path).map(Into::into)
}

pub(super) fn get_idx<'s>(cx: &mut Cx<'s>, v: Local<'s>, i: u64) -> JsResult<Local<'s>> {
    let o = cx.to_object(v)?;
    cx.get_index(o, i)
}

fn default_wrap_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let wrapper = get_prop(cx, module_ctor.into(), "wrapper")?;
    let w0 = get_idx(cx, wrapper, 0)?;
    let w0 = cx.to_string(w0)?;
    let script = cx.to_string(args.get(0))?;
    let w1 = get_idx(cx, wrapper, 1)?;
    let w1 = cx.to_string(w1)?;
    Ok(cx.concat_all(&[w0, script, w1])?.into())
}

fn get_stat<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    Ok(data.item(cx, ModuleItem::StatFn))
}

fn set_stat<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    emit_experimental_warning(cx, data, "Module._stat")?;
    data.put(cx, ModuleItem::StatFn, args.get(0))?;
    Ok(Local::boolean(true))
}

fn get_read_package<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    Ok(data.item(cx, ModuleItem::ReadPackageFn))
}

fn set_read_package<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    emit_experimental_warning(cx, data, "Module._readPackage")?;
    data.put(cx, ModuleItem::ReadPackageFn, args.get(0))?;
    Ok(Local::boolean(true))
}

fn get_wrap<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    Ok(data.item(cx, ModuleItem::WrapFn))
}

fn set_wrap<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    set_flag(cx, data, FLAG_PATCHED, true)?;
    data.put(cx, ModuleItem::WrapFn, args.get(0))?;
    Ok(Local::undefined())
}

fn get_wrapper<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    Ok(data.item(cx, ModuleItem::WrapperProxy))
}

fn set_wrapper<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    set_flag(cx, data, FLAG_PATCHED, true)?;
    data.put(cx, ModuleItem::WrapperProxy, args.get(0))?;
    Ok(Local::undefined())
}

fn wrapper_proxy_set<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    set_flag(cx, data, FLAG_PATCHED, true)?;
    let Some(target) = args.get(0).as_object() else {
        return Err(cx.throw_type_error("Reflect.set called on non-object"));
    };
    let key = cx.to_property_key(args.get(1))?;
    let ok = cx.set_with_receiver(target, key, args.get(2), args.get(3))?;
    Ok(Local::boolean(ok))
}

fn wrapper_proxy_define_property<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    set_flag(cx, data, FLAG_PATCHED, true)?;
    let Some(target) = args.get(0).as_object() else {
        return Err(cx.throw_type_error("Object.defineProperty called on non-object"));
    };
    let key = cx.to_property_key(args.get(1))?;
    let desc = cx.to_property_descriptor(args.get(2))?;
    cx.define_property_or_throw(target, key, desc)?;
    Ok(Local::boolean(true))
}

// ---- static methods -----------------------------------------------------------------------------

fn debug_noop_steps<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

fn is_builtin<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = args.get(0).as_string() else {
        return Ok(Local::boolean(false));
    };
    let id = cx.to_rust_string(s)?;
    Ok(Local::boolean(normalize_requirable_id(&id).is_some()))
}

// ---- `createRequire` ----------------------------------------------------------------------------

const CREATE_REQUIRE_ERROR: &str =
    "must be a file URL object, file URL string, or absolute path string";

/// `Module.createRequire(filenameOrURL)`.
fn create_require_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let given = args.get(0);
    // Fast path: plain path/file: URL string with untouched `Module._nodeModulePaths`.
    if let Some(s) = given.as_string() {
        let module_ctor = data.object(cx, ModuleItem::Module)?;
        let key_nmp = data.key(cx, ModuleItem::KeyNodeModulePaths)?;
        let first_nmp = data.item(cx, ModuleItem::FirstNodeModulePaths);
        if cx.own_is_as(module_ctor, key_nmp, first_nmp, false)
            && let Some(req) = try_fast_create_require(cx, data, s)?
        {
            return Ok(req.into());
        }
    }
    create_require_slow(cx, data, given)
}

fn try_fast_create_require<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    given: Local<'s, JsString>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let rt = shared(cx)?;
    let flat = cx.flatten(given)?;
    let id = match cx.json_units(flat) {
        JsStr::Latin1(bytes) if bytes.is_ascii() => {
            let Ok(text) = std::str::from_utf8(bytes) else {
                return Ok(None);
            };
            let Some(path) = plain_file(text) else {
                return Ok(None);
            };
            rt.loader.borrow_mut().file_node(Path::new(&*path))
        }
        _ => {
            let name = cx.to_rust_string(given)?;
            let Some(path) = plain_file(&name) else {
                return Ok(None);
            };
            rt.loader.borrow_mut().file_node(Path::new(&*path))
        }
    };
    let k = k_of(cx, data)?;
    let class = class_of_data(cx, data)?;
    Ok(Some(cjs::make_late_require(
        cx,
        k,
        &class,
        id,
        given.into(),
    )?))
}

#[cold]
#[inline(never)]
fn create_require_slow<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    given: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut is_url_arg = is_url_like(cx, given)?;
    if !is_url_arg && let Some(s) = given.as_string() {
        let text = rust_str(cx, s.into())?;
        if !path_is_absolute(cx, data, &text)? {
            is_url_arg = true;
        }
    }

    let (filepath, file_url_obj) = if is_url_arg {
        let k = k_of(cx, data)?;
        let url_mod = super::get(cx, k, "node:url")?;
        let url_ctor = get_prop(cx, url_mod, "URL")?;
        let file_url_to_path = get_prop(cx, url_mod, "fileURLToPath")?;
        let parsed = match cx.construct(url_ctor, &[given], url_ctor) {
            Ok(u) => u,
            Err(t) => {
                cx.catch_exception(t)?;
                return Err(errors::invalid_arg_value(
                    cx,
                    &"filename".into(),
                    given,
                    &CREATE_REQUIRE_ERROR.into(),
                ));
            }
        };
        let path_val = match call_js(cx, file_url_to_path, Local::undefined(), &[parsed.into()]) {
            Ok(p) => p,
            Err(t) => {
                cx.catch_exception(t)?;
                return Err(errors::invalid_arg_value(
                    cx,
                    &"filename".into(),
                    given,
                    &CREATE_REQUIRE_ERROR.into(),
                ));
            }
        };
        (rust_str(cx, path_val)?, Some(parsed))
    } else if let Some(s) = given.as_string() {
        (rust_str(cx, s.into())?, None)
    } else {
        return Err(errors::invalid_arg_value(
            cx,
            &"filename".into(),
            given,
            &CREATE_REQUIRE_ERROR.into(),
        ));
    };

    create_require_from_path(cx, data, &filepath, file_url_obj)
}

fn create_require_from_path<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    filename: &str,
    file_url_obj: Option<Local<'s, JsObject>>,
) -> JsResult<Local<'s>> {
    let trailing_slash = filename.ends_with('/') || (cfg!(windows) && filename.ends_with('\\'));
    let proxy_path = if trailing_slash {
        path_join(cx, data, &[filename, "noop.js"])?
    } else {
        filename.to_owned()
    };
    let proxy_path_js = js_str(cx, &proxy_path)?;
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let m = cx.construct(module_ctor, &[proxy_path_js.into()], module_ctor)?;
    put_prop(cx, m.into(), "filename", proxy_path_js.into())?;
    if let Some(u) = file_url_obj {
        let href = get_prop(cx, u.into(), "href")?;
        let k_url = data.key(cx, ModuleItem::SymUrl)?;
        cx.put(m, k_url, href)?;
    }
    let m_path = get_prop(cx, m.into(), "path")?;
    let nmp = get_prop(cx, module_ctor.into(), "_nodeModulePaths")?;
    let paths = call_js(cx, nmp, module_ctor.into(), &[m_path])?;
    put_prop(cx, m.into(), "paths", paths)?;
    make_require_function(cx, data, m, &proxy_path).map(Into::into)
}

/// The path that `name`, an absolute path or a `file:` URL, gives. `None`: another value, or `path.dirname`,
/// `path.resolve` or `new URL` can write a part of it in another way.
pub(super) fn plain_file(name: &str) -> Option<Cow<'_, str>> {
    let path = match name.strip_prefix("file://") {
        Some(path) => {
            let same = |b: u8| b.is_ascii_alphanumeric() || b"/._-~@+=,:".contains(&b);
            if !path.bytes().all(same) {
                return None;
            }
            if cfg!(windows) {
                Cow::Owned(path.strip_prefix('/')?.replace('/', "\\"))
            } else {
                Cow::Borrowed(path)
            }
        }
        // (A text that is no Unicode came here with this character.)
        None if !name.is_ascii() && name.contains('\u{FFFD}') => return None,
        None => Cow::Borrowed(name),
    };
    let rest = if cfg!(windows) {
        let (drive, rest) = path.split_at_checked(2)?;
        let is_drive = drive.ends_with(':') && drive.starts_with(|c: char| c.is_ascii_alphabetic());
        if !is_drive || path.contains('/') {
            return None;
        }
        rest
    } else {
        &path
    };
    let mut parts = rest
        .strip_prefix(std::path::MAIN_SEPARATOR)?
        .as_bytes()
        .split(|b| *b == std::path::MAIN_SEPARATOR as u8);
    let is_plain = parts.all(|part| !matches!(part, b"" | b"." | b".."));
    is_plain.then_some(path)
}

pub(super) fn make_require_function<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    module: Local<'s, JsObject>,
    filename: &str,
) -> JsResult<Local<'s, JsObject>> {
    let k = k_of(cx, data)?;
    let rt = shared(cx)?;
    let mut path = PathBuf::from(filename);
    if !path.is_absolute() {
        path = rt.proc.cwd.join(path);
    }
    let id = rt.loader.borrow_mut().file_node(&path);
    let class = class_of_data(cx, data)?;
    let folders = match get_prop(cx, module.into(), "paths")?.as_array() {
        Some(paths) => class::copy_of(cx, paths)?.into(),
        None => Local::undefined(),
    };
    cjs::make_require(cx, k, &class, id, module, folders)
}

// ---- `_initPaths` and `_preloadModules` ---------------------------------------------------------

fn compute_init_paths<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    home_dir: Option<&str>,
    node_path: Option<&str>,
    exec_path: &str,
) -> JsResult<(Local<'s, JsArray>, Local<'s, JsArray>)> {
    let prefix_dir = if cfg!(windows) {
        path_resolve(cx, data, &[exec_path, ".."])?
    } else {
        path_resolve(cx, data, &[exec_path, "..", ".."])?
    };
    let mut list: Vec<String> = Vec::<String>::new();
    if let Some(np) = node_path.filter(|s| !s.is_empty()) {
        for part in np.split(path_delimiter()) {
            if !part.is_empty() {
                list.push(part.to_owned());
            }
        }
    }
    if let Some(home) = home_dir.filter(|s| !s.is_empty()) {
        list.push(path_resolve(cx, data, &[home, ".node_modules"])?);
        list.push(path_resolve(cx, data, &[home, ".node_libraries"])?);
    }
    list.push(path_resolve(cx, data, &[&prefix_dir, "lib", "node"])?);

    let module_paths = cx.new_array();
    let global_paths = cx.new_array();
    for (i, p) in list.iter().enumerate() {
        let s = js_str(cx, p)?;
        cx.create_data_property_index_or_throw(module_paths, i as u64, s)?;
        cx.create_data_property_index_or_throw(global_paths, i as u64, s)?;
    }
    Ok((module_paths, global_paths))
}

fn init_paths_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let process = lazy_process(cx, data)?;
    let env = get_prop(cx, process, "env")?;
    let exec_path_v = get_prop(cx, process, "execPath")?;
    let exec_path = rust_str(cx, exec_path_v)?;
    let home_key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home_v = cx.get_v(env, home_key)?;
    let home = if cx.to_boolean(home_v) {
        Some(rust_str(cx, home_v)?)
    } else {
        None
    };
    let np_v = get_prop(cx, env, "NODE_PATH")?;
    let np = if cx.to_boolean(np_v) {
        Some(rust_str(cx, np_v)?)
    } else {
        None
    };
    let (module_paths, global_paths) =
        compute_init_paths(cx, data, home.as_deref(), np.as_deref(), &exec_path)?;
    data.put(cx, ModuleItem::ModulePaths, module_paths)?;
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    put_prop(cx, module_ctor.into(), "globalPaths", global_paths.into())?;
    Ok(Local::undefined())
}

fn preload_modules_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let requests = args.get(0);
    if !requests.is_object() || !cx.is_array_or_throw(requests)? {
        return Ok(Local::undefined());
    }
    let Some(requests_obj) = requests.as_object() else {
        return Ok(Local::undefined());
    };
    set_flag(cx, data, FLAG_IS_PRELOADING, true)?;

    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let id = js_str(cx, "internal/preload")?;
    let parent = cx.construct(module_ctor, &[id.into(), Local::null()], module_ctor)?;
    let paths_res: JsResult<()> = (|| {
        let nmp = get_prop(cx, module_ctor.into(), "_nodeModulePaths")?;
        let process = lazy_process(cx, data)?;
        let cwd_fn = get_prop(cx, process, "cwd")?;
        let cwd = call_js(cx, cwd_fn, process, &[])?;
        let paths = call_js(cx, nmp, module_ctor.into(), &[cwd])?;
        put_prop(cx, parent.into(), "paths", paths)
    })();
    if let Err(t) = paths_res {
        let e = cx.catch_exception(t)?;
        let is_enoent = load::error_code_is(cx, e, "ENOENT")?;
        if !is_enoent {
            set_flag(cx, data, FLAG_IS_PRELOADING, false)?;
            return Err(cx.throw(e));
        }
    }
    let mut i = 0u64;
    loop {
        let len_v = get_prop(cx, requests_obj.into(), "length")?;
        let keep_going = if let Some(n) = len_v.as_number() {
            (i as f64) < n
        } else {
            let num = cx.to_numeric(len_v)?;
            if let Some(n) = num.as_number() {
                (i as f64) < n
            } else if cx.is_bigint(num) {
                match cx.bigint_to_i128(num) {
                    Some(n) => i128::from(i) < n,
                    None => !cx.bigint_words(num, &mut []).0,
                }
            } else {
                false
            }
        };
        if !keep_going {
            break;
        }
        cx.poll_interrupt()?;
        let req_fn = get_prop(cx, parent.into(), "require")?;
        let req_id = cx.get_index(requests_obj, i)?;
        call_js(cx, req_fn, parent.into(), &[req_id])?;
        i += 1;
    }
    set_flag(cx, data, FLAG_IS_PRELOADING, false)?;
    Ok(Local::undefined())
}

// ---- `syncBuiltinESMExports`, `registerHooks`, `runMain`, `register`, `stripTypeScriptTypes` ----

fn sync_builtin_esm_exports_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let k = k_of(cx, data)?;
    let rt = shared(cx)?;
    let names = rt.loader.borrow().builtins();
    for name in names {
        let Some(exports) = keep::mods_get(cx, k, &name)?.and_then(|v| v.as_object()) else {
            continue;
        };
        for export in super::exports(&name).unwrap_or_default() {
            let value = if cx.has_own_property(exports, *export)? {
                cx.get(exports, *export)?
            } else {
                Local::undefined()
            };
            cx.set_module_export(&name, export, value);
        }
    }
    Ok(Local::undefined())
}

fn register_hooks_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    hooks::register_hooks(cx, data, args.get(0))
}

/// `Module.runMain(main)`, if the program has put another function there before its entry runs (with `-r`): true.
pub(crate) fn run_patched_main<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    main: &str,
) -> JsResult<bool> {
    let module = super::get(cx, k, "node:module")?;
    let run = get_prop(cx, module, "runMain")?;
    let (own, data) = (cx.closure_data(run), get_prop(cx, module, "_load")?);
    let data = cx.closure_data(data);
    if !run.is_callable() || own.is_object() && cx.is_strictly_equal(own, data) {
        return Ok(false);
    }
    let main = js_str(cx, main)?;
    call_js(cx, run, module, &[main.into()])?;
    Ok(true)
}

fn run_main_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let main_v = if args.get(0).is_undefined() {
        let process = lazy_process(cx, data)?;
        let argv = get_prop(cx, process, "argv")?;
        get_idx(cx, argv, 1)?
    } else {
        args.get(0)
    };
    let main_str = string_arg(cx, main_v, "paths[0]")?;
    let resolved = path_resolve(cx, data, &[&main_str])?;
    let resolved_js = js_str(cx, &resolved)?;
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let fp = get_prop(cx, module_ctor.into(), "_findPath")?;
    let found = call_js(
        cx,
        fp,
        module_ctor.into(),
        &[resolved_js.into(), Local::null(), Local::boolean(true)],
    )?;
    if cx.to_boolean(found) {
        let k = k_of(cx, data)?;
        let fs_mod = super::get(cx, k, "node:fs")?;
        let realpath_fn = get_prop(cx, fs_mod, "realpathSync")?;
        let real_v = call_js(cx, realpath_fn, fs_mod, &[found])?;
        let real = rust_str(cx, real_v)?;
        if load::should_use_esm_loader(cx, data, &real)? {
            load::boot_esm_file(cx, data, &real)?;
            return Ok(Local::undefined());
        }
    }
    let load_fn = get_prop(cx, module_ctor.into(), "_load")?;
    call_js(
        cx,
        load_fn,
        module_ctor.into(),
        &[resolved_js.into(), Local::null(), Local::boolean(true)],
    )?;
    Ok(Local::undefined())
}

fn register_method_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Err(throw_method_not_implemented(
        cx,
        "module.register() (ep9 has module.registerHooks())",
    ))
}

fn strip_typescript_types_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Err(throw_method_not_implemented(
        cx,
        "module.stripTypeScriptTypes()",
    ))
}

// ---- compile cache ------------------------------------------------------------------------------

#[cold]
#[inline(never)]
fn wrong_type(cx: &mut Cx<'_>, message: &str) -> ep9_vm::Throw {
    errors::throw_code(cx, ErrorKind::TypeError, message, "ERR_INVALID_ARG_TYPE")
}

fn enable_compile_cache_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let options = args.get(0);
    let process = lazy_process(cx, data)?;
    let env = get_prop(cx, process, "env")?;

    let mut directory = if is_non_callable_object(options)
        && let Some(obj) = options.as_object()
    {
        let dir = get_prop(cx, obj.into(), "directory")?;
        // Preserve getter side-effect of `void options.portable`.
        let _ = get_prop(cx, obj.into(), "portable")?;
        dir
    } else {
        options
    };

    if directory.is_undefined() {
        let from_env = get_prop(cx, env, "NODE_COMPILE_CACHE")?;
        if cx.to_boolean(from_env) {
            directory = from_env;
        } else {
            let k = k_of(cx, data)?;
            let os_mod = super::get(cx, k, "node:os")?;
            let tmpdir_fn = get_prop(cx, os_mod, "tmpdir")?;
            let tmp = call_js(cx, tmpdir_fn, os_mod, &[])?;
            let tmp_str = rust_str(cx, tmp)?;
            let joined = path_join(cx, data, &[&tmp_str, "node-compile-cache"])?;
            directory = js_str(cx, &joined)?.into();
        }
    }

    let Some(dir_s) = directory.as_string() else {
        return Err(wrong_type(cx, "cacheDir should be a string"));
    };
    let disabled_env = get_prop(cx, env, "NODE_DISABLE_COMPILE_CACHE")?;
    let (status, message, used) = if !disabled_env.is_undefined() {
        (
            3i32,
            Some("Disabled by NODE_DISABLE_COMPILE_CACHE".to_owned()),
            None,
        )
    } else {
        let dir_str = rust_str(cx, dir_s.into())?;
        let resolved = path_resolve(cx, data, &[&dir_str])?;
        enable_code_cache_native(&resolved)
    };

    let result = cx.new_object();
    set_own_property(cx, result, "status", Local::int32(status))?;
    if let Some(msg) = message.filter(|m| !m.is_empty()) {
        let s = js_str(cx, &msg)?;
        set_own_property(cx, result, "message", s.into())?;
    }
    if let Some(dir) = used.filter(|d| !d.is_empty()) {
        let s = js_str(cx, &dir)?;
        set_own_property(cx, result, "directory", s.into())?;
    }
    Ok(result.into())
}

fn enable_code_cache_native(directory: &str) -> (i32, Option<String>, Option<String>) {
    let cache = code_load::code_cache();
    let folder = || {
        cache
            .and_then(|c| c.folder())
            .map(|f| f.display().to_string())
    };
    let enabled = match cache {
        Some(cache) => cache.enable(Path::new(directory)),
        None => Enabled::Disabled("ep9 has no compile cache on disk"),
    };
    match enabled {
        Enabled::Failed(EnableError::Io(e)) => {
            let text = fs::text_of(&e);
            (
                0,
                Some(format!("Cannot create cache directory: {text}")),
                None,
            )
        }
        Enabled::Failed(EnableError::Unsafe(why)) => {
            (0, Some(format!("Cannot use cache directory: {why}")), None)
        }
        Enabled::Now => (1, None, Some(directory.to_owned())),
        Enabled::Already => (2, None, folder()),
        Enabled::Disabled(why) => (3, Some(why.to_owned()), None),
    }
}

fn flush_compile_cache<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let opt = args.get(0);
    if !opt.is_undefined() && opt.as_bool().is_none() {
        return Err(wrong_type(cx, "keepDeserializedCache should be a boolean"));
    }
    if let Some(cache) = code_load::code_cache() {
        cache.flush();
    }
    Ok(Local::undefined())
}

fn get_compile_cache_dir_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let folder = code_load::code_cache()
        .and_then(|c| c.folder())
        .map(|f| f.display().to_string());
    match folder {
        Some(folder) => Ok(js_str(cx, &folder)?.into()),
        None => Ok(Local::undefined()),
    }
}

// ---- source maps support ------------------------------------------------------------------------

/// `findSourceMap(sourceURL)`: the map of a file or a URL, or undefined.
fn find_source_map_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let rt = shared(cx)?;
    if !args.get(0).is_string() {
        return Ok(Local::undefined());
    }
    let k = k_of(cx, data)?;
    let name = cx.to_rust_string(args.get(0))?;
    source_map::find(cx, k, &rt, &name)
}

fn get_source_maps_support_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let k = k_of(cx, data)?;
    source_map::support(cx, k)
}

fn set_source_maps_support_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let enabled_v = args.get(0);
    validate::boolean(cx, enabled_v, "enabled".into())?;
    let enabled = enabled_v.as_bool().unwrap_or(false);
    let options = if args.get(1).is_undefined() {
        data.item(cx, ModuleItem::EmptyObject)
    } else {
        args.get(1)
    };
    validate::object(cx, options, "options".into(), 0)?;
    let nm_v = get_prop(cx, options, "nodeModules")?;
    let nm_v = if nm_v.is_undefined() {
        Local::boolean(false)
    } else {
        nm_v
    };
    let gc_v = get_prop(cx, options, "generatedCode")?;
    let gc_v = if gc_v.is_undefined() {
        Local::boolean(false)
    } else {
        gc_v
    };
    validate::boolean(cx, nm_v, "options.nodeModules".into())?;
    validate::boolean(cx, gc_v, "options.generatedCode".into())?;
    let k = k_of(cx, data)?;
    let support = source_map::Support {
        enabled,
        node_modules: nm_v.as_bool().unwrap_or(false),
        generated_code: gc_v.as_bool().unwrap_or(false),
    };
    source_map::set_support(cx, k, support)?;
    Ok(Local::undefined())
}

// ---- fast-path guard (`is_plain` / `is_unchanged`) ----------------------------------------------

pub(super) fn class_of_data<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Class<'s>> {
    if let Some(list) = data.item(cx, ModuleItem::ClassList).as_array() {
        return Class::read(cx, list);
    }
    let k = k_of(cx, data)?;
    class::of(cx, k)
}

pub(super) fn data_of_class<'s>(cx: &mut Cx<'s>, class: &Class<'s>) -> JsResult<Data<'s>> {
    let v = class.module_data(cx)?;
    match Data::from(v) {
        Some(data) => Ok(data),
        None => Err(cx.throw_type_error("ep9_rt: K.loader has no module data")),
    }
}

/// State of the fast-path `Module` surface for one lookup.
/// `Clean` stays on the Rust fast path; `Recoverable` falls back to JS for this single call
/// without latching `FLAG_CHANGED_ONCE`; `Changed` latches `FLAG_CHANGED_ONCE`.
enum PlainState {
    Clean,
    Recoverable,
    Changed,
}

/// Target key context for `is_unchanged_for`: either a CJS `(module, request)` pair or an
/// ESM-imported CJS `filename`.
enum PlainTarget<'s, 'a> {
    Cjs(Local<'s, JsObject>, Local<'s>),
    Import(&'a str),
}

/// Checks all `Module` methods, `Module.prototype` members, `_stat`/`_readPackage`, hooks,
/// and `Module._pathCache` strictly in O(1) time (bounded to <= 16 entries or single-key
/// lookup above 16 so alternating `require.resolve` and cold `require` never scans O(N²)).
fn is_unchanged_for<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    target: PlainTarget<'s, '_>,
) -> JsResult<PlainState> {
    if has_flag(cx, data, FLAG_PATCHED) {
        return Ok(PlainState::Changed);
    }
    if !data
        .item(cx, ModuleItem::StatFn)
        .is_same_bits(&data.item(cx, ModuleItem::DefaultStatFn))
    {
        return Ok(PlainState::Changed);
    }
    if !data
        .item(cx, ModuleItem::ReadPackageFn)
        .is_same_bits(&data.item(cx, ModuleItem::DefaultReadPackageFn))
    {
        return Ok(PlainState::Changed);
    }
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let proto = data.object(cx, ModuleItem::Proto)?;
    let check_data = |cx: &mut Cx<'s>,
                      target: Local<'s, JsObject>,
                      key: ModuleItem,
                      expected: ModuleItem|
     -> JsResult<bool> {
        let k = data.key(cx, key)?;
        let f = data.item(cx, expected);
        Ok(cx.own_is_as(target, k, f, false))
    };
    if !(check_data(cx, module_ctor, ModuleItem::KeyLoad, ModuleItem::FirstLoad)?
        && check_data(
            cx,
            module_ctor,
            ModuleItem::KeyResolveFilename,
            ModuleItem::FirstResolveFilename,
        )?
        && check_data(
            cx,
            module_ctor,
            ModuleItem::KeyFindPath,
            ModuleItem::FirstFindPath,
        )?
        && check_data(
            cx,
            module_ctor,
            ModuleItem::KeyResolveLookupPaths,
            ModuleItem::FirstResolveLookupPaths,
        )?
        && check_data(
            cx,
            module_ctor,
            ModuleItem::KeyNodeModulePaths,
            ModuleItem::FirstNodeModulePaths,
        )?
        && check_data(cx, module_ctor, ModuleItem::KeyCache, ModuleItem::Cache)?
        && check_data(
            cx,
            module_ctor,
            ModuleItem::KeyExtensions,
            ModuleItem::Extensions,
        )?
        && check_data(
            cx,
            module_ctor,
            ModuleItem::KeyPathCache,
            ModuleItem::PathCache,
        )?
        && check_data(
            cx,
            proto,
            ModuleItem::KeyProtoLoad,
            ModuleItem::FirstProtoLoad,
        )?
        && check_data(
            cx,
            proto,
            ModuleItem::KeyProtoRequire,
            ModuleItem::FirstProtoRequire,
        )?
        && check_data(
            cx,
            proto,
            ModuleItem::KeyProtoCompile,
            ModuleItem::FirstProtoCompile,
        )?)
    {
        return Ok(PlainState::Changed);
    }
    // Also ensure `_stat` / `_readPackage` descriptors were not redefined with `Object.defineProperty`.
    let key_stat = data.key(cx, ModuleItem::KeyStat)?;
    let get_stat = data.item(cx, ModuleItem::GetStatFn);
    if !cx.own_is_as(module_ctor, key_stat, get_stat, true) {
        return Ok(PlainState::Changed);
    }
    let key_rp = data.key(cx, ModuleItem::KeyReadPackage)?;
    let get_rp = data.item(cx, ModuleItem::GetReadPackageFn);
    if !cx.own_is_as(module_ctor, key_rp, get_rp, true) {
        return Ok(PlainState::Changed);
    }
    if hooks::has_resolve_hooks(cx, data) || hooks::has_load_hooks(cx, data) {
        return Ok(PlainState::Changed);
    }
    // Check if user code mutated `Module._pathCache` (added foreign keys, altered values,
    // defined getters, froze, or changed prototype). Entries written by ep9's own
    // `store_path_cache` are mirrored in `PathCacheOwned`.
    let path_cache = data.object(cx, ModuleItem::PathCache)?;
    if !cx.is_extensible(path_cache)? || !cx.get_prototype_of(path_cache)?.is_null() {
        return Ok(PlainState::Changed);
    }
    let owned = data.item(cx, ModuleItem::PathCacheOwned);
    if owned.is_undefined() {
        if cx.own_data_fields(path_cache, &mut []) == Some(0) {
            return Ok(PlainState::Clean);
        }
        let keys = cx.own_property_keys(path_cache)?;
        return Ok(if cx.array_length(keys) == Some(0) {
            PlainState::Clean
        } else {
            PlainState::Changed
        });
    }
    let owned_obj = owned.as_object();
    if owned_obj.is_none() && owned.as_bool() != Some(true) {
        return Ok(PlainState::Changed);
    }
    // Whenever `Module._pathCache` has entries, any patched `node:path.{dirname,isAbsolute,
    // resolve,normalize}` or falsy `module.id` can select a different lookup key or redirect a
    // cold miss, and any live cache hit for `target` must flow through `load.rs` (e.g. symlink
    // replacement or unlink between `require.resolve` and cold `require`) without latching
    // `FLAG_CHANGED_ONCE`.
    if !path_is_native_for_miss(cx, data)? {
        return Ok(PlainState::Recoverable);
    }
    let mut target_absent = false;
    match target {
        PlainTarget::Cjs(module, req_v) => {
            let id_key = cx.key("id");
            if !cx
                .stored_prop(module.into(), id_key)
                .is_some_and(|v| cx.to_boolean(v))
            {
                return Ok(PlainState::Recoverable);
            }
            if let Some(req_s) = req_v.as_string() {
                let spec = cx.to_rust_string(req_s)?;
                let fn_key = cx.key("filename");
                let parent_file = cx
                    .stored_prop(module.into(), fn_key)
                    .unwrap_or(Local::undefined());
                if let Some(cache_key) = resolve_cache_key(cx, req_s, &spec, parent_file)? {
                    match cx.stored_prop(path_cache.into(), cache_key) {
                        Some(v) if !cx.to_boolean(v) => target_absent = true,
                        Some(_) | None => return Ok(PlainState::Recoverable),
                    }
                }
            }
        }
        PlainTarget::Import(filename) => {
            let f_js = cx.new_string(filename)?;
            let nul = cx.string_of_unit(0);
            let key_js = cx.concat_all(&[f_js, nul])?;
            let cache_key = cx.to_property_key(key_js)?;
            match cx.stored_prop(path_cache.into(), cache_key) {
                Some(v) if !cx.to_boolean(v) => target_absent = true,
                Some(_) | None => return Ok(PlainState::Recoverable),
            }
        }
    }
    if let Some(owned_obj) = owned_obj {
        let empty_key = cx.key("");
        let mut fields = [(empty_key, Local::undefined()); 16];
        if let Some(n) = cx.own_data_fields(path_cache, &mut fields) {
            return Ok(
                if fields
                    .iter()
                    .take(n)
                    .all(|(k, v)| cx.own_is_as(owned_obj, *k, *v, false))
                {
                    PlainState::Clean
                } else {
                    PlainState::Changed
                },
            );
        }
    }
    // Above 16 entries (or dictionary mode / bounded provenance marker): never scan all N keys;
    // O(1) `target_absent` already proved the requested key is absent under the verified native
    // lookup key.
    Ok(if target_absent {
        PlainState::Clean
    } else {
        PlainState::Recoverable
    })
}

/// True if `node:path` is not loaded yet, or its `isAbsolute` and `dirname` properties are still
/// the untouched native platform host functions.
fn path_is_native<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<bool> {
    let Some(path_mod) = loaded_path_module(cx, data)? else {
        return Ok(true);
    };
    let k_abs = data.key(cx, ModuleItem::KeyIsAbsolute)?;
    let Some(f_abs) = cx.stored_prop(path_mod.into(), k_abs) else {
        return Ok(false);
    };
    if !node_path::is_native_is_absolute(cx, f_abs) {
        return Ok(false);
    }
    let k_dir = data.key(cx, ModuleItem::KeyDirname)?;
    let Some(f_dir) = cx.stored_prop(path_mod.into(), k_dir) else {
        return Ok(false);
    };
    Ok(node_path::is_native_dirname(cx, f_dir))
}

/// Stricter check used on `require.resolve` cache misses: also verifies `path.resolve` and
/// `path.normalize` are untouched native host functions.
fn path_is_native_for_miss<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<bool> {
    if !path_is_native(cx, data)? {
        return Ok(false);
    }
    let Some(path_mod) = loaded_path_module(cx, data)? else {
        return Ok(true);
    };
    let k_res = cx.key("resolve");
    let Some(f_res) = cx.stored_prop(path_mod.into(), k_res) else {
        return Ok(false);
    };
    if !node_path::is_native_resolve(cx, f_res) {
        return Ok(false);
    }
    let k_norm = cx.key("normalize");
    let Some(f_norm) = cx.stored_prop(path_mod.into(), k_norm) else {
        return Ok(false);
    };
    Ok(node_path::is_native_normalize(cx, f_norm))
}

/// Pre-open check (before `node:module` opens): true if `node:path` is not loaded yet or its
/// `isAbsolute`, `dirname`, `resolve`, and `normalize` properties are untouched native functions.
pub(crate) fn path_hooks_clean_preopen<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<bool> {
    let Some(path_mod) = keep::mods_get(cx, k, "node:path")?.and_then(|v| v.as_object()) else {
        return Ok(true);
    };
    let k_abs = cx.key("isAbsolute");
    let Some(f_abs) = cx.stored_prop(path_mod.into(), k_abs) else {
        return Ok(false);
    };
    if !node_path::is_native_is_absolute(cx, f_abs) {
        return Ok(false);
    }
    let k_dir = cx.key("dirname");
    let Some(f_dir) = cx.stored_prop(path_mod.into(), k_dir) else {
        return Ok(false);
    };
    if !node_path::is_native_dirname(cx, f_dir) {
        return Ok(false);
    }
    let k_res = cx.key("resolve");
    let Some(f_res) = cx.stored_prop(path_mod.into(), k_res) else {
        return Ok(false);
    };
    if !node_path::is_native_resolve(cx, f_res) {
        return Ok(false);
    }
    let k_norm = cx.key("normalize");
    let Some(f_norm) = cx.stored_prop(path_mod.into(), k_norm) else {
        return Ok(false);
    };
    Ok(node_path::is_native_normalize(cx, f_norm))
}

/// Checks only the `Module` surface relevant to `require.resolve` (when `FLAG_CHANGED_ONCE` has
/// not been latched), returning `Ok(Some(path_cache))` if `Module._pathCache` can be queried
/// directly without calling into JS.
fn is_plain_resolve<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Option<Local<'s, JsObject>>> {
    if has_flag(cx, data, FLAG_CHANGED_ONCE) {
        return Ok(None);
    }
    if !path_is_native(cx, data)? {
        return Ok(None);
    }
    if !data
        .item(cx, ModuleItem::StatFn)
        .is_same_bits(&data.item(cx, ModuleItem::DefaultStatFn))
        || !data
            .item(cx, ModuleItem::ReadPackageFn)
            .is_same_bits(&data.item(cx, ModuleItem::DefaultReadPackageFn))
    {
        return Ok(None);
    }
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let check_data = |cx: &mut Cx<'s>, key: ModuleItem, expected: ModuleItem| -> JsResult<bool> {
        let k = data.key(cx, key)?;
        let f = data.item(cx, expected);
        Ok(cx.own_is_as(module_ctor, k, f, false))
    };
    if !(check_data(
        cx,
        ModuleItem::KeyResolveFilename,
        ModuleItem::FirstResolveFilename,
    )? && check_data(cx, ModuleItem::KeyFindPath, ModuleItem::FirstFindPath)?
        && check_data(
            cx,
            ModuleItem::KeyResolveLookupPaths,
            ModuleItem::FirstResolveLookupPaths,
        )?
        && check_data(cx, ModuleItem::KeyExtensions, ModuleItem::Extensions)?
        && check_data(cx, ModuleItem::KeyPathCache, ModuleItem::PathCache)?)
    {
        return Ok(None);
    }
    let key_stat = data.key(cx, ModuleItem::KeyStat)?;
    if !cx.own_is_as(
        module_ctor,
        key_stat,
        data.item(cx, ModuleItem::GetStatFn),
        true,
    ) {
        return Ok(None);
    }
    let key_rp = data.key(cx, ModuleItem::KeyReadPackage)?;
    if !cx.own_is_as(
        module_ctor,
        key_rp,
        data.item(cx, ModuleItem::GetReadPackageFn),
        true,
    ) {
        return Ok(None);
    }
    if hooks::has_resolve_hooks(cx, data) {
        return Ok(None);
    }
    let path_cache = data.object(cx, ModuleItem::PathCache)?;
    if !cx.is_extensible(path_cache)? || !cx.get_prototype_of(path_cache)?.is_null() {
        return Ok(None);
    }
    Ok(Some(path_cache))
}

/// Outcome of a direct `Module._pathCache` lookup for unpatched `require.resolve`.
pub(crate) enum ResolveHit<'s> {
    /// Non-empty cached string found in `Module._pathCache`.
    Hit(Local<'s>),
    /// `Module` is unpatched and `cache_key` is absent or falsy in `Module._pathCache`.
    Miss,
    /// `Module` or `Module._pathCache` was modified, or the cached entry needs JS conversion.
    Fallback,
}

/// True if `spec` is an absolute path according to the platform's `path.isAbsolute`.
fn is_abs_request(spec: &str) -> bool {
    if cfg!(windows) {
        path_win32::is_absolute(spec)
    } else {
        spec.starts_with('/')
    }
}

/// True if `spec` is a relative dot path (`.`, `..`, `./...`, `../...`, or Windows `.\...`, `..\...`).
fn is_rel_request(spec: &str) -> bool {
    let b = spec.as_bytes();
    b.first() == Some(&b'.')
        && (b.len() == 1
            || matches!(b.get(1), Some(b'.' | b'/'))
            || (cfg!(windows) && b.get(1) == Some(&b'\\')))
}

/// True if `s` contains any unpaired UTF-16 surrogate code unit.
fn has_lone_surrogate<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<bool> {
    let flat = cx.flatten(s)?;
    if let ep9_vm::JsStr::Utf16(units) = cx.string_units(flat) {
        let mut i = 0usize;
        while let Some(&u) = units.get(i) {
            if (0xD800..=0xDBFF).contains(&u) {
                if !matches!(units.get(i + 1).copied(), Some(0xDC00..=0xDFFF)) {
                    return Ok(true);
                }
                i += 2;
            } else if (0xDC00..=0xDFFF).contains(&u) {
                return Ok(true);
            } else {
                i += 1;
            }
        }
    }
    Ok(false)
}

/// Builds Node's `Module._pathCache` property key for an absolute or relative path specifier
/// (`request + "\0"` for absolute, `request + "\0" + dirname(parent_filename)` for relative).
/// Returns `Ok(None)` for bare specifiers or parent filenames containing lone surrogates.
pub(crate) fn resolve_cache_key<'s>(
    cx: &mut Cx<'s>,
    req_s: Local<'s, JsString>,
    spec: &str,
    parent_filename: Local<'s>,
) -> JsResult<Option<Local<'s, ep9_vm::JsKey>>> {
    if is_abs_request(spec) {
        let nul = cx.string_of_unit(0);
        let key_js = cx.concat_all(&[req_s, nul])?;
        return cx.to_property_key(key_js).map(Some);
    }
    if is_rel_request(spec)
        && let Some(parent_file) = parent_filename.as_string()
    {
        if has_lone_surrogate(cx, parent_file)? {
            return Ok(None);
        }
        let parent_str = cx.to_rust_string(parent_file)?;
        let dir = if cfg!(windows) {
            path_win32::dirname(&parent_str)
        } else {
            node_path::dirname_str(&parent_str)
        };
        let nul = cx.string_of_unit(0);
        let dir_js = cx.new_string(&dir)?;
        let key_js = cx.concat_all(&[req_s, nul, dir_js])?;
        return cx.to_property_key(key_js).map(Some);
    }
    Ok(None)
}

/// Builds the exact UTF-8 Node `_pathCache` key string for pre-open caching (migrated into
/// `Module._pathCache` if `node:module` later opens). Returns `Ok(None)` for bare specifiers or
/// strings containing lone surrogates (or, when `throw_on_overflow` is `false`, when the exact
/// `_pathCache` key would exceed `MAX_STRING`). When `throw_on_overflow` is `true`, throws
/// `RangeError` (`"Invalid string length"`) before allocating if the key exceeds `MAX_STRING`.
pub(crate) fn resolve_cache_key_str<'s>(
    cx: &mut Cx<'s>,
    req_s: Local<'s, JsString>,
    spec: &str,
    parent_filename: Local<'s>,
    throw_on_overflow: bool,
) -> JsResult<Option<String>> {
    let req_len = cx.string_len(req_s);
    if is_abs_request(spec) {
        if req_len.saturating_add(1) > super::buffer::MAX_STRING {
            return if throw_on_overflow {
                Err(cx.throw_range_error("Invalid string length"))
            } else {
                Ok(None)
            };
        }
        if has_lone_surrogate(cx, req_s)? {
            return Ok(None);
        }
        return Ok(Some(format!("{spec}\0")));
    }
    if is_rel_request(spec)
        && let Some(parent_file) = parent_filename.as_string()
    {
        let parent_str = cx.to_rust_string(parent_file)?;
        let dir = if cfg!(windows) {
            path_win32::dirname(&parent_str)
        } else {
            node_path::dirname_str(&parent_str)
        };
        if req_len
            .saturating_add(1)
            .saturating_add(dir.encode_utf16().count())
            > super::buffer::MAX_STRING
        {
            return if throw_on_overflow {
                Err(cx.throw_range_error("Invalid string length"))
            } else {
                Ok(None)
            };
        }
        if has_lone_surrogate(cx, req_s)? || has_lone_surrogate(cx, parent_file)? {
            return Ok(None);
        }
        return Ok(Some(format!("{spec}\0{dir}")));
    }
    Ok(None)
}

/// Validates the caller's nearest `package.json` (matching Node's `trySelf` step before
/// `_findPath`) so a malformed `package.json` in a caller's scope still throws
/// `ERR_INVALID_PACKAGE_CONFIG` even on a warm shared `Module._pathCache` entry.
/// Returns `Ok(false)` when `try_self` can match `request` against the caller's package `name`
/// and `exports` (e.g. `name: ""` for `/abs` or `name: "."` for `./rel`), signalling the caller
/// to flow through the full resolver instead of short-circuiting via `_pathCache`.
pub(crate) fn validate_parent_package<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    parent_filename: Local<'s>,
    request: &str,
) -> JsResult<bool> {
    let Some(s) = parent_filename.as_string() else {
        return Ok(true);
    };
    if cx.string_len(s) == 0 {
        return Ok(true);
    }
    let data = data_of_class(cx, class)?;
    let parent_str = cx.to_rust_string(s)?;
    let pkg = resolve::get_nearest_parent_package_json(cx, data, &parent_str)?;
    if let Some(pkg_data) = get_prop(cx, pkg.into(), "data")?.as_object()
        && !get_prop(cx, pkg_data.into(), "exports")?.is_undefined()
    {
        let pkg_name_v = get_prop(cx, pkg_data.into(), "name")?;
        if !pkg_name_v.is_undefined() {
            let pkg_name = rust_str(cx, pkg_name_v)?;
            if request == pkg_name
                || (request.starts_with(&pkg_name)
                    && request.as_bytes().get(pkg_name.len()) == Some(&b'/'))
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// True if `spec` is eligible for the `Module._pathCache` direct lookup (absolute or relative).
pub(crate) fn is_path_cache_request(spec: &str) -> bool {
    is_abs_request(spec) || is_rel_request(spec)
}

/// Returns `Module._pathCache` when `Module`'s resolution surface is unpatched, or `None` when
/// any `Module` hook, `node:path` hook, or `_pathCache` invariant has been modified.
pub(crate) fn plain_path_cache<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let data = data_of_class(cx, class)?;
    is_plain_resolve(cx, data)
}

/// Reads an entry from an already-verified plain `Module._pathCache` object.
pub(crate) fn read_path_cache<'s>(
    cx: &Cx<'s>,
    path_cache: Local<'s, JsObject>,
    cache_key: Local<'s, ep9_vm::JsKey>,
) -> ResolveHit<'s> {
    match cx.stored_prop(path_cache.into(), cache_key) {
        Some(v) if !cx.to_boolean(v) => ResolveHit::Miss,
        Some(v) if v.is_string() => ResolveHit::Hit(v),
        Some(_) | None => ResolveHit::Fallback,
    }
}

/// Queries `Module._pathCache[cache_key]` directly when `Module`'s resolution surface is
/// unpatched. Respects user deletions (`Miss`), user injections (`Hit` or `Fallback`), getters,
/// prototypes, freezing, and `Module.registerHooks`.
pub(crate) fn lookup_path_cache<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    cache_key: Local<'s, ep9_vm::JsKey>,
) -> JsResult<ResolveHit<'s>> {
    let Some(path_cache) = plain_path_cache(cx, class)? else {
        return Ok(ResolveHit::Fallback);
    };
    Ok(read_path_cache(cx, path_cache, cache_key))
}

/// Stores `resolved` into `Module._pathCache[cache_key]` and keeps `PathCacheOwned` strictly
/// bounded (at most 16 entries while `path_cache` stays in fast-shape mode; once `path_cache`
/// exceeds 16 entries or enters dictionary mode via eviction, switches `PathCacheOwned` to the
/// scalar `true` marker so evicted keys and strings are never retained).
pub(crate) fn store_path_cache<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    cache_key: Local<'s, ep9_vm::JsKey>,
    resolved: Local<'s, JsString>,
) -> JsResult<()> {
    let data = data_of_class(cx, class)?;
    let Some(path_cache) = is_plain_resolve(cx, data)? else {
        return Ok(());
    };
    cx.put(path_cache, cache_key, resolved)?;
    let empty_key = cx.key("");
    let mut fields = [(empty_key, Local::undefined()); 16];
    if cx.own_data_fields(path_cache, &mut fields).is_some() {
        let owned = data.item(cx, ModuleItem::PathCacheOwned);
        if owned.as_bool() == Some(true) {
            return Ok(());
        }
        let owned_obj = match owned.as_object() {
            Some(o) => o,
            None => {
                let o = cx.new_object_with_proto(Local::null());
                data.put(cx, ModuleItem::PathCacheOwned, o)?;
                o
            }
        };
        if matches!(cx.own_data_fields(owned_obj, &mut fields), Some(n) if n < 16) {
            cx.put(owned_obj, cache_key, resolved)?;
            return Ok(());
        }
    }
    // Past 16 entries or in dictionary mode (e.g. after delete): release the shadow object so
    // evicted keys/values are never retained in memory.
    if data.item(cx, ModuleItem::PathCacheOwned).as_bool() != Some(true) {
        data.put(cx, ModuleItem::PathCacheOwned, Local::boolean(true))?;
    }
    Ok(())
}

/// Latches `FLAG_CHANGED_ONCE` only on confirmed mutation (`PlainState::Changed`); returns true
/// while unchanged (`PlainState::Clean`).
fn is_plain_for<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    target: PlainTarget<'s, '_>,
) -> JsResult<bool> {
    if has_flag(cx, data, FLAG_CHANGED_ONCE) {
        return Ok(false);
    }
    match is_unchanged_for(cx, data, target)? {
        PlainState::Clean => Ok(true),
        PlainState::Recoverable => Ok(false),
        PlainState::Changed => {
            set_flag(cx, data, FLAG_CHANGED_ONCE, true)?;
            Ok(false)
        }
    }
}

/// Latches `FLAG_CHANGED_ONCE` on confirmed mutation; used by `load::imported`. Checks
/// `Module._pathCache[filename + "\0"]` consistently across all cache sizes so ESM->CJS imports
/// match Node v24.22.1 regardless of cache size.
pub(super) fn is_plain_for_import<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    filename: &str,
) -> JsResult<bool> {
    is_plain_for(cx, data, PlainTarget::Import(filename))
}

// ---- entry points called directly from `module/{class,cjs}.rs` ----------------------------------

/// `require(request)` in `module`: `Ok(None)` keeps `cjs.rs`'s unchanged fast path.
#[inline(never)]
pub(crate) fn enter<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    module: Local<'s, JsObject>,
    request: Local<'s>,
    changed: bool,
) -> JsResult<Option<Local<'s>>> {
    let data = data_of_class(cx, class)?;
    if changed {
        set_flag(cx, data, FLAG_CHANGED_ONCE, true)?;
    }
    if is_plain_for(cx, data, PlainTarget::Cjs(module, request))? {
        let key_req = data.key(cx, ModuleItem::KeyProtoRequire)?;
        let proto = data.object(cx, ModuleItem::Proto)?;
        let same_require = if !cx.has_own_property(module, key_req)?
            && cx.get_prototype_of(module)?.is_same_bits(&proto)
        {
            true
        } else {
            cx.get(module, key_req)?
                .is_same_bits(&data.item(cx, ModuleItem::FirstProtoRequire))
        };
        if same_require {
            return Ok(None);
        }
    }
    let req_fn = cx.get(module, "require")?;
    cx.call(req_fn, module, &[request]).map(Some)
}

/// `require.resolve(request, options)`: `Ok(None)` keeps `cjs.rs`'s unchanged fast path.
#[inline(never)]
pub(crate) fn resolve_require<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    module: Local<'s, JsObject>,
    request: Local<'s>,
    options: Local<'s>,
    changed: bool,
) -> JsResult<Option<Local<'s>>> {
    let data = data_of_class(cx, class)?;
    if !changed
        && options.is_undefined_or_null()
        && is_plain_for(cx, data, PlainTarget::Cjs(module, request))?
        && path_is_native_for_miss(cx, data)?
    {
        return Ok(None);
    }
    validate::string(cx, request, "request".into())?;
    // Node `helpers.js`: `options ?? {}` makes omitted/undefined/null truthy (goes through
    // `wrapResolveFilename`), while explicit falsy values (`false`, `0`, `""`) stay falsy.
    let eff_opts = if options.is_undefined_or_null() {
        cx.new_object().into()
    } else {
        options
    };
    let res =
        load::resolve_for_cjs_with_hooks(cx, data, request, module.into(), false, eff_opts, false)?;
    if res.url.is_string()
        && cx.is_strictly_equal(res.url, request)
        && cx.to_rust_string(request)?.starts_with("node:")
    {
        return Ok(Some(request));
    }
    Ok(Some(res.filename_js.into()))
}

/// `require.resolve.paths(request)`.
#[inline(never)]
pub(crate) fn resolve_paths<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    module: Local<'s, JsObject>,
    request: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of_class(cx, class)?;
    validate::string(cx, request, "request".into())?;
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let f = get_prop(cx, module_ctor.into(), "_resolveLookupPaths")?;
    call_js(cx, f, module_ctor.into(), &[request, module.into()])
}

/// Exports of a CommonJS file under `import`: `Ok(None)` keeps `cjs.rs`'s unchanged fast path.
#[inline(never)]
pub(crate) fn imported<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    name: &str,
    filename: &str,
    changed: bool,
) -> JsResult<Option<Local<'s>>> {
    let data = data_of_class(cx, class)?;
    load::imported(cx, data, name, filename, changed)
}

/// `import()` hook when `registerHooks` is active (called from `module/custom.rs::import_hook`).
#[inline(never)]
pub(crate) fn link_import<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    referrer: &str,
    specifier: &str,
    attributes: &[(String, String)],
) -> JsResult<crate::module::custom::LinkOutcome> {
    let data = data_of_class(cx, class)?;
    hooks::link_import(cx, data, referrer, specifier, attributes)
}

/// `import.meta.resolve(specifier)` when `registerHooks` has resolve hooks: `Ok(None)` for Rust.
#[inline(never)]
pub(crate) fn meta_resolve<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    referrer: Local<'s>,
    specifier: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let data = data_of_class(cx, class)?;
    hooks::meta_resolve(cx, data, referrer, specifier)
}

/// Extension handlers called directly from `class.rs`'s `Module._extensions`.
pub(crate) fn load_js<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    module: Local<'s>,
    filename: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of_class(cx, class)?;
    load::load_js(cx, data, module, filename)
}

pub(crate) fn load_json<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    module: Local<'s>,
    filename: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of_class(cx, class)?;
    load::load_json(cx, data, module, filename)
}

pub(crate) fn load_addon<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    module: Local<'s>,
    filename: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of_class(cx, class)?;
    load::load_addon(cx, data, module, filename)
}

#[cfg(test)]
mod tests {
    use super::plain_file;

    #[test]
    fn a_plain_file_name_has_one_form() {
        let plain: &[(&str, &str)] = if cfg!(windows) {
            &[
                (r"C:\a\b.js", r"C:\a\b.js"),
                (r"c:\ä b.js", r"c:\ä b.js"),
                ("file:///C:/a/b-c_d.js", r"C:\a\b-c_d.js"),
            ]
        } else {
            &[
                ("/a/b.js", "/a/b.js"),
                ("/a b/c?d#e%20.js", "/a b/c?d#e%20.js"),
                (r"/a\b.js", r"/a\b.js"),
                ("file:///a/.b/c-d.js", "/a/.b/c-d.js"),
            ]
        };
        for (name, path) in plain {
            assert_eq!(plain_file(name).as_deref(), Some(*path), "{name}");
        }
        for name in [
            "",
            "a.js",
            "./a.js",
            "/",
            "//a.js",
            "/a/",
            "/a//b.js",
            "/a/./b.js",
            "/a/../b.js",
            "/a/..",
            "/a\u{FFFD}/b.js",
            "file:",
            "file://",
            "file:///",
            "file:/a.js",
            "file://host/a.js",
            "file:///C:/",
            "file:///a//b.js",
            "file:///a/../b.js",
            "file:///a%20b.js",
            "file:///a.js?b",
            "file:///a.js#b",
            "file:///a b.js",
            "file:///ä.js",
            "file:///a|b.js",
            "FILE:///a.js",
            "https://a.b/c.js",
            r"\a.js",
            r"C:a.js",
            r"C:\a\",
            r"C:\a\\b.js",
            r"C:\a\..\b.js",
            r"C:/a.js",
            r"\\server\a.js",
        ] {
            assert_eq!(plain_file(name), None, "{name}");
        }
    }

    /// FASTDIFF: `node:module` gives identical output with the engine fast paths
    /// (`Cx::set_human_fast_paths`) on or off.
    #[test]
    fn fast_paths_off_gives_the_same_results() {
        use std::sync::{Arc, Mutex, PoisonError};

        use crate::{ClockKind, Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

        let code = r#"
const M = require('node:module');
const out = [];
out.push(
  Object.isFrozen(M.builtinModules),
  Object.isFrozen(M.constants),
  Object.isFrozen(M.constants.compileCacheStatus),
  Object.isFrozen(M.getSourceMapsSupport()),
  M.isBuiltin('fs'),
  M.isBuiltin('node:test'),
  M.isBuiltin('nope'),
);
class Sub extends M {}
const s = new Sub('/x/y.js');
const o = {};
const r = M.call(o, '/p/q.js');
let noThis = '';
try { M('/p/q.js'); } catch (e) { noThis = e.name; }
out.push(s instanceof M, s instanceof Sub, s.id, s.path, r === undefined, o.id, o.path, noThis);
out.push(M.wrap('1').length, M.wrapper.length);
const req = M.createRequire('/a/b/c.js');
out.push(req('node:path') === require('path'), req.resolve('fs'), req.resolve.paths('fs'));
const origLoad = M._load;
M._load = (id, parent, isMain) => (id === 'fake-mod' ? { ok: 42 } : origLoad(id, parent, isMain));
out.push(req('fake-mod').ok);
M._load = origLoad;
const origPC = M._pathCache;
M._pathCache = Object.freeze(Object.create(null));
let frozenErr = '';
try { M._findPath('./x', ['/']); } catch (e) { frozenErr = e.name; }
M._pathCache = origPC;
M.setSourceMapsSupport(false, { nodeModules: true, generatedCode: false });
out.push(frozenErr, JSON.stringify(M.getSourceMapsSupport()));
print(out.join('|'));
"#;
        let run = |on: bool| -> (u8, String) {
            let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::<u8>::new()));
            let opts = RuntimeOptions {
                entry: Entry::Eval {
                    code: code.to_string(),
                    kind: EntryKind::Auto,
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
            out_on.starts_with("true|true|true|true|true|true|false|"),
            "{out_on}"
        );
    }

    /// FASTDIFF + semantics: `require.resolve` `_pathCache` population, repeat hits, user
    /// deletion + unlink, direct injection, getters, frozen/prototype-mutated `_pathCache`,
    /// `Module.registerHooks`, replaced `_findPath`/`_resolveLookupPaths`/`_resolveFilename`,
    /// and `options.paths` match with `Cx::set_human_fast_paths(true)` and `(false)`.
    #[test]
    fn require_resolve_path_cache_and_fast_paths_parity() {
        use std::sync::{Arc, Mutex, PoisonError};

        use crate::{ClockKind, Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

        let code = r#"
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { EventEmitter } = require('node:events');
new EventEmitter().on('warm', () => 0);
const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-res-')));
const f1 = path.join(dir, 'one.cjs');
const f2 = path.join(dir, 'two.cjs');
const f3 = path.join(dir, 'three.cjs');
fs.writeFileSync(f1, 'module.exports = 1;\n');
fs.writeFileSync(f2, 'module.exports = 2;\n');
fs.writeFileSync(f3, 'module.exports = 3;\n');
__setFast();
const out = [];

// Pre-open (before require('node:module')): repeat hits, fresh string hits, symlink replacement
// before cold require (still pre-open!), AND unlinking across `require('node:module')`.
const fPre = path.join(dir, 'preopen.cjs');
fs.writeFileSync(fPre, 'module.exports = 99;\n');
const p1a = require.resolve(f1);
const p1b = require.resolve(f1);
const p1c = require.resolve(f1.slice(0));
const pre1 = require.resolve(fPre);
fs.unlinkSync(fPre);
const pre2 = require.resolve(fPre);
out.push(p1a === f1, p1b === f1, p1c === f1, pre1 === fPre, pre2 === fPre);

// Open node:module and verify pre-open entry migrated into _pathCache!
const M = require('node:module');
const pre3 = require.resolve(fPre);
out.push(pre3 === fPre, M._pathCache[fPre + '\0'] === fPre);
delete M._pathCache[fPre + '\0'];
let preErr = '';
try { require.resolve(fPre); } catch (e) { preErr = e.code; }
out.push(preErr);

// Throwing `module.paths` getter must still propagate on an absolute cache hit (both repeat and
// fresh-string lookups), matching Node `_resolveLookupPaths` before `_findPath`.
const origPathsDesc = Object.getOwnPropertyDescriptor(module, 'paths');
require.resolve(f1); // warm repeat cache for `module`
Object.defineProperty(module, 'paths', {
  configurable: true,
  get() { throw new Error('paths-getter-boom'); },
});
let pathsErr1 = '', pathsErr2 = '';
try { require.resolve(f1); } catch (e) { pathsErr1 = e.message; }
try { require.resolve(f1.slice(0)); } catch (e) { pathsErr2 = e.message; }
Object.defineProperty(module, 'paths', origPathsDesc);
out.push(pathsErr1 === 'paths-getter-boom', pathsErr2 === 'paths-getter-boom');

// Warm shared absolute `_pathCache` key (while FLAG_CHANGED_ONCE is still 0) must still validate
// a second caller's malformed `package.json` and throw `ERR_INVALID_PACKAGE_CONFIG`.
const badDir = path.join(dir, 'bad-pkg');
fs.mkdirSync(badDir);
fs.writeFileSync(path.join(badDir, 'package.json'), '{ invalid json');
const reqBad = M.createRequire(path.join(badDir, 'entry.js'));
let badPkgErr = '';
try { reqBad.resolve(f1); } catch (e) { badPkgErr = e.code; }
out.push(badPkgErr);

// Patched `path.join` mutating `Module._pathCache` during caller package validation on a warm
// absolute key must be observed on that very call (not return the stale pre-validation value).
const joinDir = path.join(dir, 'join-mut');
fs.mkdirSync(joinDir);
const reqJoin = M.createRequire(path.join(joinDir, 'entry.js'));
const origJoin = path.join;
path.join = function (...a) {
  M._pathCache[f1 + '\0'] = f2;
  return origJoin.apply(this, a);
};
const afterJoinMut = reqJoin.resolve(f1);
path.join = origJoin;
M._pathCache[f1 + '\0'] = f1;
out.push(afterJoinMut === f2);

// Repeated insertion and eviction into `_pathCache` stays consistent and bounded.
const req = M.createRequire(f1);
let evictOk = true;
for (let i = 0; i < 24; i++) {
  const fe = path.join(dir, `evict-${i}.cjs`);
  fs.writeFileSync(fe, `module.exports = ${i};\n`);
  if (req.resolve(fe) !== fe) evictOk = false;
  delete M._pathCache[fe + '\0'];
}
out.push(evictOk);

// Small-cache (<= 16 entries) symlink replacement between require.resolve and cold require must
// load the cached target (Unix symlinks; Windows skips symlink creation if unprivileged).
const symOld = path.join(dir, 'sym-old.cjs');
const symLink = path.join(dir, 'sym-link.cjs');
fs.writeFileSync(symOld, 'module.exports = "old";\n');
let symOk = true;
try {
  fs.symlinkSync(symOld, symLink);
  const resSym = req.resolve(symLink);
  fs.unlinkSync(symLink);
  fs.writeFileSync(symLink, 'module.exports = "replaced";\n');
  symOk = resSym === symOld && req.resolve(symLink) === symOld && req(symLink) === 'old';
} catch (e) {
  if (process.platform !== 'win32') throw e;
}
out.push(symOk);

// More than 16 distinct alternating resolve + cold require calls must stay healthy and O(1).
let manyOk = true;
for (let i = 0; i < 20; i++) {
  const fm = path.join(dir, `many-${i}.cjs`);
  const fc = path.join(dir, `cold-${i}.cjs`);
  fs.writeFileSync(fm, `module.exports = ${i};\n`);
  fs.writeFileSync(fc, `module.exports = ${i + 100};\n`);
  if (req.resolve(fm) !== fm || req.resolve(fm) !== fm || req(fc) !== i + 100) manyOk = false;
}
const fUncached = path.join(dir, 'uncached.cjs');
fs.writeFileSync(fUncached, 'module.exports = 777;\n');
out.push(manyOk, req(fUncached) === 777);

// Seeded _pathCache + patched path.resolve on an uncached absolute request must honor path.resolve
// for BOTH require.resolve AND cold require (including when >16 entries and falsy target key).
const fMissTarget = path.join(dir, 'miss-target.cjs');
const fMissRedir = path.join(dir, 'miss-redir.cjs');
const fColdOrig = path.join(dir, 'cold-orig.cjs');
const fColdRedir = path.join(dir, 'cold-redir.cjs');
fs.writeFileSync(fMissTarget, 'module.exports = "orig";\n');
fs.writeFileSync(fMissRedir, 'module.exports = "redir";\n');
fs.writeFileSync(fColdOrig, 'module.exports = "cold-orig";\n');
fs.writeFileSync(fColdRedir, 'module.exports = "cold-redir";\n');
M._pathCache[fColdOrig + '\0'] = '';
const origResolve = path.resolve;
path.resolve = (...a) => (a[a.length - 1] === fMissTarget ? fMissRedir : origResolve(...a));
const missRedirRes = req.resolve(fMissTarget);
path.resolve = (...a) => (a[a.length - 1] === fColdOrig ? fColdRedir : origResolve(...a));
const coldRedirVal = req(fColdOrig);
path.resolve = origResolve;
out.push(missRedirRes === fMissRedir, coldRedirVal === 'cold-redir');
delete M._pathCache[fMissTarget + '\0'];
delete M._pathCache[fColdOrig + '\0'];

// Warming a fresh createRequire caller on a cold miss populates nearest-package cache so later
// patching path.join matches Node v24.22.1 & fast=off on both repeated and fresh strings.
const warmDir = path.join(dir, 'warm-pkg');
fs.mkdirSync(warmDir);
const reqWarm = M.createRequire(path.join(warmDir, 'entry.js'));
const fWarm = path.join(dir, 'warm-target.cjs');
fs.writeFileSync(fWarm, 'module.exports = 42;\n');
const w1 = reqWarm.resolve(fWarm);
let warmJoinCalls = 0;
path.join = function (...a) {
  warmJoinCalls++;
  M._pathCache[fWarm + '\0'] = f2;
  return origJoin.apply(this, a);
};
const w2 = reqWarm.resolve(fWarm);
const w3 = reqWarm.resolve(fWarm.slice(0));
path.join = origJoin;
out.push(w1 === fWarm && w2 === fWarm && w3 === fWarm && warmJoinCalls === 0);

// A second caller whose package.json defines `name: ""` with `exports` must still run `trySelf`
// even when another caller already primed the shared absolute `_pathCache` entry (Unix `/` path).
const emptyNameDir = path.join(dir, 'empty-pkg');
fs.mkdirSync(emptyNameDir);
fs.writeFileSync(
  path.join(emptyNameDir, 'package.json'),
  JSON.stringify({ name: '', exports: { '.': './x.cjs' } }),
);
fs.writeFileSync(path.join(emptyNameDir, 'x.cjs'), 'module.exports = 2;\n');
const reqEmpty = M.createRequire(path.join(emptyNameDir, 'entry.js'));
let emptyPkgOk = true;
if (process.platform !== 'win32') {
  let emptyCode = '';
  try { reqEmpty.resolve(f1); } catch (e) { emptyCode = e.code; }
  emptyPkgOk = emptyCode === 'ERR_PACKAGE_PATH_NOT_EXPORTED';
}
out.push(emptyPkgOk);

// Patched node:path.dirname & path.isAbsolute must be respected even with warm _pathCache (>16
// entries) for BOTH require.resolve AND cold relative require.
const d1 = path.join(dir, 'd1');
const d2 = path.join(dir, 'd2');
fs.mkdirSync(d1);
fs.mkdirSync(d2);
const plug1 = path.join(d1, 'plug.cjs');
const plug2 = path.join(d2, 'plug.cjs');
fs.writeFileSync(plug1, 'module.exports = "d1";\n');
fs.writeFileSync(plug2, 'module.exports = "d2";\n');
const reqD1 = M.createRequire(path.join(d1, 'entry.js'));
const reqD2 = M.createRequire(path.join(d2, 'entry.js'));
out.push(reqD1.resolve('./plug.cjs') === plug1, reqD2.resolve('./plug.cjs') === plug2);
const origDirname = path.dirname;
path.dirname = () => d2;
out.push(reqD1.resolve('./plug.cjs') === plug2, reqD1('./plug.cjs') === 'd2');
path.dirname = origDirname;
out.push(reqD1.resolve('./plug.cjs') === plug1);

const origIsAbs = path.isAbsolute;
let absCalls = 0;
path.isAbsolute = (p) => { absCalls++; return origIsAbs(p); };
out.push(req.resolve(f1) === f1, absCalls > 0);
path.isAbsolute = origIsAbs;

// Open node:module and verify _pathCache population + repeat hit + unlink-while-cached + delete.
const r2a = req.resolve(f2);
const r2b = req.resolve(f2);
const r2rel1 = req.resolve('./two.cjs');
const r2rel2 = req.resolve('./two.cjs');
const cacheKey2 = f2 + '\0';
out.push(r2a === f2, r2b === f2, r2rel1 === f2, r2rel2 === f2, M._pathCache[cacheKey2] === f2);

// Unlinking while cached still hits _pathCache (Node v24.22.1 behavior), deleting re-resolves.
fs.unlinkSync(f2);
out.push(req.resolve(f2) === f2);
delete M._pathCache[cacheKey2];
let errAfterDel = '';
try { req.resolve(f2); } catch (e) { errAfterDel = e.code; }
out.push(errAfterDel);

// Direct user injection into _pathCache works for both require.resolve and require.
const injKey = f3 + '\0';
M._pathCache[injKey] = f1;
out.push(req.resolve(f3) === f1, req(f3));
delete M._pathCache[injKey];
out.push(req.resolve(f3) === f3);

// Getter on _pathCache runs on lookup.
let getCount = 0;
Object.defineProperty(M._pathCache, injKey, {
  configurable: true,
  enumerable: true,
  get() { getCount++; return f1; },
});
out.push(req.resolve(f3) === f1, getCount > 0);
delete M._pathCache[injKey];

// Module.registerHooks intercepts even after warm cache.
const hook = M.registerHooks({
  resolve(spec, ctx, next) {
    if (spec === f3) return { url: pathToFileURL(f1).href, shortCircuit: true };
    return next(spec, ctx);
  },
});
out.push(req.resolve(f3) === f1);
hook.deregister();
out.push(req.resolve(f3) === f3);

// Replaced _findPath and options.paths work cleanly.
const origFP = M._findPath;
let fpCalls = 0;
M._findPath = function (...a) { fpCalls++; return origFP.apply(this, a); };
out.push(req.resolve(f3) === f3, fpCalls > 0);
M._findPath = origFP;

const rOpt = req.resolve('./three.cjs', { paths: [dir] });
out.push(rOpt === f3);

fs.rmSync(dir, { recursive: true, force: true });
print(out.join('|'));
"#;
        struct ResetFastPaths(Runtime);
        impl Drop for ResetFastPaths {
            fn drop(&mut self) {
                let _ = self.0.isolate().with_cx(|cx| {
                    cx.set_human_fast_paths(true);
                    Ok(())
                });
            }
        }
        let run = |on: bool| -> (u8, String) {
            let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::<u8>::new()));
            let opts = RuntimeOptions {
                entry: Entry::Eval {
                    code: code.to_string(),
                    kind: EntryKind::Auto,
                },
                stdio: Stdio::Capture(Arc::clone(&buf)),
                clock: ClockKind::Test,
                ..RuntimeOptions::default()
            };
            let status = std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn(move || {
                    let mut rt = ResetFastPaths(Runtime::new(opts).ok()?);
                    let toggle: ep9_vm::HostFn = if on {
                        |cx, _, _, _| {
                            cx.set_human_fast_paths(true);
                            Ok(ep9_vm::Local::undefined())
                        }
                    } else {
                        |cx, _, _, _| {
                            cx.set_human_fast_paths(false);
                            Ok(ep9_vm::Local::undefined())
                        }
                    };
                    rt.0.isolate()
                        .register_host_function("__setFast", 0, toggle);
                    Some(rt.0.run_main())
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
        assert_eq!(s_on, 0, "fast=on failed: {out_on}");
        assert_eq!(s_off, 0, "fast=off failed: {out_off}");
        assert_eq!(out_on, out_off);
        assert_eq!(
            out_on.trim(),
            "true|true|true|true|true|true|true|MODULE_NOT_FOUND|true|true|ERR_INVALID_PACKAGE_CONFIG|true|true|true|true|true|true|true|true|true|true|true|true|true|true|true|true|true|true|true|true|true|true|MODULE_NOT_FOUND|true|1|true|true|true|true|true|true|true|true",
            "{out_on}"
        );
    }

    /// Pre-open symlink replacement & multi-caller shared cache: both run in fresh isolates while
    /// `node:module` is still closed (`class::is_open == false`), matching Node v24.22.1 and
    /// `human_fast_paths(false)`.
    #[test]
    fn preopen_resolve_then_symlink_replace_cold_require_parity() {
        use std::sync::{Arc, Mutex, PoisonError};

        use crate::{ClockKind, Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

        let code_symlink = r#"
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { EventEmitter } = require('node:events');
new EventEmitter().on('warm', () => 0);
const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-pre-sym-')));
const symOld = path.join(dir, 'old.cjs');
const symLink = path.join(dir, 'link.cjs');
fs.writeFileSync(symOld, 'module.exports = "old";\n');
__setFast();
let ok = true;
try {
  fs.symlinkSync(symOld, symLink);
  const res1 = require.resolve(symLink);
  fs.unlinkSync(symLink);
  fs.writeFileSync(symLink, 'module.exports = "replaced";\n');
  const res2 = require.resolve(symLink);
  const loaded = require(symLink);
  ok = res1 === symOld && res2 === symOld && loaded === 'old';
} catch (e) {
  if (process.platform !== 'win32') throw e;
}
fs.rmSync(dir, { recursive: true, force: true });
print(String(ok));
"#;
        let code_two_callers = r#"
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { EventEmitter } = require('node:events');
new EventEmitter().on('warm', () => 0);
const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-pre-two-')));
const removed = path.join(dir, 'removed.cjs');
const caller2 = path.join(dir, 'caller2.cjs');
const badDir = path.join(dir, 'bad-pkg');
fs.mkdirSync(badDir);
const badCaller = path.join(badDir, 'caller.cjs');
fs.writeFileSync(removed, 'module.exports = "rem";\n');
fs.writeFileSync(caller2, 'module.exports = (p) => require.resolve(p);\n');
fs.writeFileSync(badCaller, 'module.exports = (p) => require.resolve(p);\n');
const resolve2 = require(caller2);
const resolveBad = require(badCaller);
fs.writeFileSync(path.join(badDir, 'package.json'), '{ invalid json');
__setFast();
// Two CJS callers pre-open: second caller with valid package sees first caller's cached path
// even after unlink; second caller in a malformed package.json dir still throws.
const rem1 = require.resolve(removed);
fs.unlinkSync(removed);
let badCode = '';
try { resolveBad(removed); } catch (e) { badCode = e.code; }
const rem2 = resolve2(removed);
const ok = rem1 === removed
  && badCode === 'ERR_INVALID_PACKAGE_CONFIG'
  && rem2 === removed
  && require.resolve(removed) === removed;
fs.rmSync(dir, { recursive: true, force: true });
print(String(ok));
"#;
        struct ResetFastPaths(Runtime);
        impl Drop for ResetFastPaths {
            fn drop(&mut self) {
                let _ = self.0.isolate().with_cx(|cx| {
                    cx.set_human_fast_paths(true);
                    Ok(())
                });
            }
        }
        let run = |code: &str, on: bool| -> (u8, String) {
            let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::<u8>::new()));
            let opts = RuntimeOptions {
                entry: Entry::Eval {
                    code: code.to_string(),
                    kind: EntryKind::Auto,
                },
                stdio: Stdio::Capture(Arc::clone(&buf)),
                clock: ClockKind::Test,
                ..RuntimeOptions::default()
            };
            let status = std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn(move || {
                    let mut rt = ResetFastPaths(Runtime::new(opts).ok()?);
                    let toggle: ep9_vm::HostFn = if on {
                        |cx, _, _, _| {
                            cx.set_human_fast_paths(true);
                            Ok(ep9_vm::Local::undefined())
                        }
                    } else {
                        |cx, _, _, _| {
                            cx.set_human_fast_paths(false);
                            Ok(ep9_vm::Local::undefined())
                        }
                    };
                    rt.0.isolate()
                        .register_host_function("__setFast", 0, toggle);
                    Some(rt.0.run_main())
                })
                .ok()
                .and_then(|t| t.join().ok())
                .flatten()
                .unwrap_or(u8::MAX);
            let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
                .into_owned();
            (status, out)
        };
        for code in [code_symlink, code_two_callers] {
            let (s_on, out_on) = run(code, true);
            let (s_off, out_off) = run(code, false);
            assert_eq!(s_on, 0, "fast=on failed: {out_on}");
            assert_eq!(s_off, 0, "fast=off failed: {out_off}");
            assert_eq!(out_on, out_off);
            assert_eq!(out_on.trim(), "true");
        }
    }

    /// Unix non-UTF-8 symlink target: pre-open `require.resolve(utf8_link)` must not publish a
    /// lossy display string into the path cache that would break a subsequent `require(utf8_link)`.
    #[cfg(target_os = "linux")]
    #[test]
    fn preopen_non_utf8_symlink_target_not_cached_lossily() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::sync::{Arc, Mutex, PoisonError};

        use crate::{ClockKind, Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

        let dir = std::env::temp_dir().join(format!(
            "ep9-nonutf8-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let raw_target = dir.join(OsStr::from_bytes(b"real-\xff.cjs"));
        let fake_target = dir.join("real-\u{FFFD}.cjs");
        let link = dir.join("utf8-link.cjs");
        assert!(std::fs::write(&raw_target, b"module.exports = 'real-raw';\n").is_ok());
        assert!(std::fs::write(&fake_target, b"module.exports = 'wrong-fffd';\n").is_ok());
        assert!(std::os::unix::fs::symlink(&raw_target, &link).is_ok());
        assert!(link.to_str().is_some(), "utf8 link path");
        let link_str = link.to_str().unwrap_or("");

        let code = format!(
            "const r = require.resolve({link_str:?}); const v = require({link_str:?}); print(String(v));"
        );
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::<u8>::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code,
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        };
        let status = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || Some(Runtime::new(opts).ok()?.run_main()))
            .ok()
            .and_then(|t| t.join().ok())
            .flatten()
            .unwrap_or(u8::MAX);
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(out.trim(), "real-raw");
    }
}

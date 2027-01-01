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

//! Node's CommonJS loader chain in Rust: `Module`, `Module._load`, `Module._resolveFilename`,
//! `Module._findPath`, `Module._resolveLookupPaths`, `Module._nodeModulePaths`,
//! `Module.prototype.{load,require,_compile}`, and the `.js` / `.json` / `.node` extension
//! handlers.
//!
//! Every step that Node's `lib/internal/modules/cjs/loader.js` reaches through a public name
//! (`Module._load`, `Module._resolveFilename`, `Module._findPath`, `Module._resolveLookupPaths`,
//! `Module._nodeModulePaths`, `Module._extensions`, `Module._cache`, `Module._pathCache`,
//! `Module.wrap`, `Module.wrapper`, `Module._stat`, `Module._readPackage`,
//! `module.load`, `module.require`, `module._compile`, `fs.readFileSync`, `process.dlopen`) is
//! read from the live object so monkey-patching works identically to Node 24.22.1.

use std::path::Path;

use ep9_frontend::Strictness;
use ep9_vm::{
    Args, Cx, ErrorKind, IntrinsicId, JsObject, JsResult, JsStr, JsString, Local, ObjectClass,
};

use super::{
    FLAG_CHANGED_ONCE, FLAG_PATCHED, ModuleItem, can_be_required_by_users,
    can_be_required_without_scheme, emit_warning, has_flag, hooks, is_non_callable_object,
    is_plain_for_import, is_relative, k_of, lazy_process, make_require_function,
    normalize_requirable_id, path_basename, path_basename_val, path_dirname, path_dirname_val,
    path_is_absolute, path_is_absolute_val, path_normalize, path_resolve, path_resolve_val,
    path_sep, path_to_namespaced, realpath_str, resolve, set_flag, set_own_property, stat_path,
    throw_invalid_module_specifier, throw_unknown_builtin_module, throw_unknown_module_format,
};
use super::{call_js, get_prop, js_str, put_prop, rust_str};
use crate::keep;
use crate::load::{self, Compile};
use crate::module::class;
use crate::module::{ModuleId, cjs, custom, error};
use crate::node::buffer::check::old_kind;
use crate::node::crypto::data::Data;
use crate::node::errors::{self, Code, Text, validate};
use crate::node::{self, run_lib_ts, shared};

// ---- `fieldsOf` WeakMap -------------------------------------------------------------------------

/// Per-module hidden state `{ lastParent, source, exported, visited }`, shared with `hooks.rs`.
pub(super) fn fields_of<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    module: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    if !cx.can_be_held_weakly(module) {
        return Err(cx.throw_type_error("Invalid value used as weak map key"));
    }
    let map = data.item(cx, ModuleItem::Fields);
    if let Some(found) = cx.collection_get(map, ObjectClass::WeakMap, module)?
        && let Some(obj) = found.as_object()
    {
        return Ok(obj);
    }
    let f = cx.new_object();
    set_own_property(cx, f, "lastParent", Local::undefined())?;
    set_own_property(cx, f, "source", Local::undefined())?;
    set_own_property(cx, f, "exported", Local::undefined())?;
    set_own_property(cx, f, "visited", Local::boolean(false))?;
    cx.collection_set(map, ObjectClass::WeakMap, module, f)?;
    Ok(f)
}

fn fields_get<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    module: Local<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    if !cx.can_be_held_weakly(module) {
        return Ok(None);
    }
    let map = data.item(cx, ModuleItem::Fields);
    Ok(cx
        .collection_get(map, ObjectClass::WeakMap, module)?
        .and_then(|v| v.as_object()))
}

// ---- `updateChildren` ---------------------------------------------------------------------------

fn update_children<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    parent: Local<'s>,
    child: Local<'s>,
    scan: bool,
) -> JsResult<()> {
    if parent.is_undefined_or_null() {
        return Ok(());
    }
    let children = get_prop(cx, parent, "children")?;
    if !cx.to_boolean(children) {
        return Ok(());
    }
    if scan {
        let includes = data.item(cx, ModuleItem::ArrayIncludes);
        let found = call_js(cx, includes, children, &[child])?;
        if cx.to_boolean(found) {
            return Ok(());
        }
    }
    let push = data.item(cx, ModuleItem::ArrayPush);
    call_js(cx, push, children, &[child])?;
    Ok(())
}

// ---- `Module` constructor (`function_class`) ----------------------------------------------------

/// Returns `true` if `s` contains any unpaired UTF-16 surrogate code unit.
pub(super) fn has_lone_surrogate<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<bool> {
    let flat = cx.flatten(s)?;
    let JsStr::Utf16(units) = cx.string_units(flat) else {
        return Ok(false);
    };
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
    Ok(false)
}

/// Verifies that `proto -> Object.prototype -> null` has no own `id`, `path`, `filename`,
/// `loaded`, or `children` properties (which could intercept `this.X = ...` via setters or
/// read-only data properties) and returns the current `prototype_changes()` epoch.
fn clean_module_proto_epoch<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    proto: Local<'s, JsObject>,
) -> JsResult<Option<u32>> {
    let Some(epoch) = cx.prototype_changes() else {
        return Ok(None);
    };
    if data.item(cx, ModuleItem::NewModuleProtoEpoch).as_number() == Some(f64::from(epoch))
        && data
            .item(cx, ModuleItem::NewModuleLike)
            .as_object()
            .is_some()
    {
        return Ok(Some(epoch));
    }
    // Ensure `proto` has at least one child object so `prototype_changes()` tracks mutations to it.
    if data
        .item(cx, ModuleItem::NewModuleLike)
        .as_object()
        .is_none()
    {
        let u = Local::undefined();
        let fields = [
            (cx.key("id"), u),
            (cx.key("path"), u),
            (cx.key("exports"), u),
            (cx.key("filename"), u),
            (cx.key("loaded"), u),
            (cx.key("children"), u),
        ];
        let like = cx.new_template(proto, &fields);
        data.put(cx, ModuleItem::NewModuleLike, like)?;
    }
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    if !cx.get_prototype_of(proto)?.is_same_bits(&obj_proto)
        || !cx.get_prototype_of(obj_proto)?.is_null()
    {
        return Ok(None);
    }
    for key in ["id", "path", "filename", "loaded", "children"] {
        if cx.has_own_property(proto, key)? || cx.has_own_property(obj_proto, key)? {
            return Ok(None);
        }
    }
    let Some(epoch) = cx.prototype_changes() else {
        return Ok(None);
    };
    data.put(
        cx,
        ModuleItem::NewModuleProtoEpoch,
        Local::number(f64::from(epoch)),
    )?;
    Ok(Some(epoch))
}

#[cold]
#[inline(never)]
fn finish_module_ctor_slow<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    target: Local<'s>,
    id: Local<'s>,
    dir_already: Option<Local<'s>>,
    parent: Local<'s>,
    constructed: bool,
) -> JsResult<Local<'s>> {
    let dir = match dir_already {
        Some(dir) => {
            let target_obj = cx.to_object(target)?;
            set_own_property(cx, target_obj, "id", id)?;
            dir
        }
        None => {
            put_prop(cx, target, "id", id)?;
            path_dirname_val(cx, data, id)?
        }
    };
    put_prop(cx, target, "path", dir)?;
    let target_obj = cx.to_object(target)?;
    let exports = cx.new_object();
    set_own_property(cx, target_obj, "exports", exports.into())?;
    let parents = data.item(cx, ModuleItem::Parents);
    cx.collection_set(parents, ObjectClass::WeakMap, target_obj, parent)?;
    if cx.to_boolean(parent) {
        let f = fields_of(cx, data, target_obj.into())?;
        put_prop(cx, f.into(), "lastParent", parent)?;
    }
    update_children(cx, data, parent, target_obj.into(), false)?;
    put_prop(cx, target_obj.into(), "filename", Local::null())?;
    put_prop(cx, target_obj.into(), "loaded", Local::boolean(false))?;
    let children = cx.new_array();
    put_prop(cx, target_obj.into(), "children", children.into())?;

    Ok(if constructed {
        target_obj.into()
    } else {
        Local::undefined()
    })
}

/// `new Module(id = '', parent)` / `Module.call(this, id = '', parent)`.
pub(super) fn module_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let id = if args.get(0).is_undefined() {
        cx.new_string("")?.into()
    } else {
        args.get(0)
    };
    let parent = args.get(1);

    let default_proto = data.item(cx, ModuleItem::Proto);
    let constructed_proto: Option<Local<'s, JsObject>> = if let Some(nt) = new_target.as_object() {
        Some(cx.get_prototype_from_constructor(nt, IntrinsicId::ObjectPrototype)?)
    } else {
        None
    };

    // Fast path: `new Module(id)` with default prototype, no parent, and an unmodified prototype
    // chain (verified before and after `path.dirname(id)` via `prototype_changes()`).
    if parent.is_undefined_or_null()
        && let Some(proto_obj) = constructed_proto
        && proto_obj.is_same_bits(&default_proto)
        && let Some(clean_epoch) = clean_module_proto_epoch(cx, data, proto_obj)?
    {
        let dir = path_dirname_val(cx, data, id)?;
        if cx.prototype_changes() == Some(clean_epoch)
            && let Some(like) = data.item(cx, ModuleItem::NewModuleLike).as_object()
        {
            let exports = cx.new_object().into();
            let children = cx.new_array().into();
            let own = [
                id,
                dir,
                exports,
                Local::null(),
                Local::boolean(false),
                children,
            ];
            if let Some(obj) = cx.new_object_from(like, &own) {
                if !parent.is_undefined() {
                    let parents = data.item(cx, ModuleItem::Parents);
                    cx.collection_set(parents, ObjectClass::WeakMap, obj, parent)?;
                }
                return Ok(obj.into());
            }
        }
        // A prototype changed during `path.dirname(id)`: `this.id = id` logically completed before
        // `path.dirname(id)` while the chain was clean; remaining writes observe the new chain.
        let target_obj = cx.new_object_with_proto(default_proto);
        return finish_module_ctor_slow(cx, data, target_obj.into(), id, Some(dir), parent, true);
    }

    let (target, constructed) = match constructed_proto {
        Some(proto) => (cx.new_object_with_proto(proto).into(), true),
        None => (this, false),
    };
    finish_module_ctor_slow(cx, data, target, id, None, parent, constructed)
}

// ---- plain scanners (no regex) ------------------------------------------------------------------

/// Plain scanner equivalent to Node's `EXPORTS_PATTERN = /^((?:@[^/\\%]+\/)?[^./\\%][^/\\%]*)(\/.*)?$/`.
/// Returns `(package_name, expansion)` where `expansion` is `""` or starts with `'/'`.
pub(super) fn parse_exports_request(request: &str) -> Option<(&str, &str)> {
    let bytes = request.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let bad_pkg_byte = |b: u8| matches!(b, b'/' | b'\\' | b'%');
    let match_tail = |start: usize| -> Option<usize> {
        let first = *bytes.get(start)?;
        if first == b'.' || bad_pkg_byte(first) {
            return None;
        }
        let mut p = start + 1;
        while let Some(&b) = bytes.get(p) {
            if b == b'/' {
                break;
            }
            if bad_pkg_byte(b) {
                return None;
            }
            p += 1;
        }
        Some(p)
    };

    // Match optional scoped prefix `@[^/\\%]+/` followed by `[^./\\%][^/\\%]*`; if that fails,
    // backtrack and match unscoped `[^./\\%][^/\\%]*` from index 0 (matching Node's regex).
    let end = (|| -> Option<usize> {
        if bytes.first() != Some(&b'@') {
            return None;
        }
        let mut p = 1usize;
        while let Some(&b) = bytes.get(p) {
            if b == b'/' {
                break;
            }
            if bad_pkg_byte(b) {
                return None;
            }
            p += 1;
        }
        if p == 1 || bytes.get(p) != Some(&b'/') {
            return None;
        }
        match_tail(p + 1)
    })()
    .or_else(|| match_tail(0))?;

    let name = request.get(..end)?;
    let expansion = request.get(end..).unwrap_or("");
    // In JS, `.` in `(\/.*)?$` does not match line terminators (\n, \r, \u2028, \u2029).
    if expansion
        .chars()
        .any(|c| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
    {
        return None;
    }
    Some((name, expansion))
}

/// Plain scanner equivalent to `/%2F|%5C/i`.
pub(super) fn has_encoded_sep(s: &str) -> bool {
    let bytes = s.as_bytes();
    for i in 0..bytes.len().saturating_sub(2) {
        if bytes.get(i) == Some(&b'%') {
            match (bytes.get(i + 1), bytes.get(i + 2)) {
                (Some(b'2'), Some(b'f' | b'F')) | (Some(b'5'), Some(b'c' | b'C')) => return true,
                _ => {}
            }
        }
    }
    false
}

/// Plain scanner equivalent to `/[\\/]node_modules[\\/]/`.
pub(super) fn has_node_modules_segment(s: &str) -> bool {
    let needle = "node_modules";
    let bytes = s.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = s.get(start..).and_then(|rest| rest.find(needle)) {
        let at = start + rel;
        let before = at.checked_sub(1).and_then(|i| bytes.get(i));
        let after = bytes.get(at + needle.len());
        if matches!(before, Some(b'/' | b'\\')) && matches!(after, Some(b'/' | b'\\')) {
            return true;
        }
        start = at + needle.len();
    }
    false
}

/// Trailing slash or `.` / `..` check from Node's `Module._findPath`.
fn has_trailing_slash(request: &str) -> bool {
    let b = request.as_bytes();
    let len = b.len();
    if len == 0 {
        return false;
    }
    if b.last() == Some(&b'/') {
        return true;
    }
    if b.last() == Some(&b'.') {
        if len == 1 {
            return true;
        }
        let prev = b.get(len - 2);
        if prev == Some(&b'/') {
            return true;
        }
        if prev == Some(&b'.') && (len == 2 || b.get(len - 3) == Some(&b'/')) {
            return true;
        }
    }
    false
}

// ---- file search helpers ------------------------------------------------------------------------

fn call_stat<'s>(cx: &mut Cx<'s>, data: Data<'s>, path: &str) -> JsResult<Local<'s>> {
    let stat_fn = data.item(cx, ModuleItem::StatFn);
    let default_stat = data.item(cx, ModuleItem::DefaultStatFn);
    if stat_fn.is_same_bits(&default_stat) {
        return Ok(Local::int32(stat_path(path)));
    }
    let arg = js_str(cx, path)?;
    call_js(cx, stat_fn, Local::undefined(), &[arg.into()])
}

fn is_stat_file(rc: Local<'_>) -> bool {
    rc.as_number() == Some(0.0)
}

fn is_stat_dir(rc: Local<'_>) -> bool {
    rc.as_number() == Some(1.0)
}

fn stat_lt_one<'s>(cx: &mut Cx<'s>, rc: Local<'s>) -> JsResult<bool> {
    if let Some(n) = rc.as_number() {
        return Ok(n < 1.0);
    }
    let num = cx.to_numeric(rc)?;
    if let Some(n) = num.as_number() {
        return Ok(n < 1.0);
    }
    if cx.is_bigint(num) {
        let (neg, len) = cx.bigint_words(num, &mut []);
        return Ok(neg || len == 0);
    }
    Ok(false)
}

fn call_read_package<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    request_path: &str,
) -> JsResult<Local<'s, JsObject>> {
    let rp_fn = data.item(cx, ModuleItem::ReadPackageFn);
    let default_rp = data.item(cx, ModuleItem::DefaultReadPackageFn);
    if rp_fn.is_same_bits(&default_rp) {
        let json_path = path_resolve(cx, data, &[request_path, "package.json"])?;
        return resolve::read_package(cx, data, &json_path);
    }
    let arg = js_str(cx, request_path)?;
    let out = call_js(cx, rp_fn, Local::undefined(), &[arg.into()])?;
    cx.to_object(out)
}

fn try_file<'s>(cx: &mut Cx<'s>, data: Data<'s>, request_path: &str) -> JsResult<Option<String>> {
    let rc = call_stat(cx, data, request_path)?;
    if !is_stat_file(rc) {
        return Ok(None);
    }
    Ok(Some(realpath_str(request_path)))
}

fn try_extensions<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    base_path: &str,
    exts: &[String],
) -> JsResult<Option<String>> {
    for ext in exts {
        cx.poll_interrupt()?;
        let candidate = format!("{base_path}{ext}");
        if let Some(filename) = try_file(cx, data, &candidate)? {
            return Ok(Some(filename));
        }
    }
    Ok(None)
}

#[cold]
#[inline(never)]
fn try_package<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    request_path: &str,
    exts: &[String],
    original_path: &str,
) -> JsResult<Option<String>> {
    let pkg_obj = call_read_package(cx, data, request_path)?;
    let main_v = get_prop(cx, pkg_obj.into(), "main")?;
    let pjson_v = get_prop(cx, pkg_obj.into(), "pjsonPath")?;

    if !cx.to_boolean(main_v) {
        let idx = path_resolve(cx, data, &[request_path, "index"])?;
        return try_extensions(cx, data, &idx, exts);
    }
    let pkg_main = rust_str(cx, main_v)?;
    let filename = path_resolve(cx, data, &[request_path, &pkg_main])?;
    let mut actual = try_file(cx, data, &filename)?;
    if actual.is_none() {
        actual = try_extensions(cx, data, &filename, exts)?;
    }
    if actual.is_none() {
        let idx = path_resolve(cx, data, &[&filename, "index"])?;
        actual = try_extensions(cx, data, &idx, exts)?;
    }
    if actual.is_none() {
        let idx = path_resolve(cx, data, &[request_path, "index"])?;
        actual = try_extensions(cx, data, &idx, exts)?;
        if actual.is_none() {
            let msg = format!(
                "Cannot find module '{filename}'. Please verify that the package.json has a valid \"main\" entry"
            );
            let t = cx.throw_error(ErrorKind::Error, &msg);
            let err = cx.catch_exception(t)?;
            if let Some(o) = err.as_object() {
                let code = js_str(cx, "MODULE_NOT_FOUND")?;
                put_prop(cx, o.into(), "code", code.into())?;
                put_prop(cx, o.into(), "path", pjson_v)?;
                let req = js_str(cx, original_path)?;
                put_prop(cx, o.into(), "requestPath", req.into())?;
            }
            return Err(cx.throw(err));
        } else {
            let pjson_str = rust_str(cx, pjson_v)?;
            let warn = format!(
                "Invalid 'main' field in '{pjson_str}' of '{pkg_main}'. Please either fix that or report it to the module author"
            );
            emit_warning(cx, data, &warn, "DeprecationWarning", Some("DEP0128"))?;
        }
    }
    Ok(actual)
}

pub(super) fn find_longest_registered_extension<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    filename: &str,
) -> JsResult<String> {
    let name = path_basename(cx, data, filename)?;
    longest_registered_extension_of_name(cx, data, &name)
}

fn find_longest_registered_extension_val<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    filename_v: Local<'s>,
) -> JsResult<String> {
    let name = path_basename_val(cx, data, filename_v)?;
    longest_registered_extension_of_name(cx, data, &name)
}

#[inline(never)]
fn longest_registered_extension_of_name<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    name: &str,
) -> JsResult<String> {
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let mut start = 0usize;
    while let Some(rel) = name.get(start..).and_then(|rest| rest.find('.')) {
        let index = start + rel;
        start = index + 1;
        if index == 0 {
            continue;
        }
        let ext = name.get(index..).unwrap_or("");
        let exts = get_prop(cx, module_ctor.into(), "_extensions")?;
        let handler = cx.get_v(exts, ext)?;
        if cx.to_boolean(handler) {
            return Ok(ext.to_owned());
        }
    }
    Ok(".js".to_owned())
}

fn try_self_parent_path<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    parent: Local<'s>,
) -> JsResult<Option<String>> {
    if !cx.to_boolean(parent) {
        return Ok(None);
    }
    let filename = get_prop(cx, parent, "filename")?;
    if cx.to_boolean(filename) {
        return Ok(Some(rust_str(cx, filename)?));
    }
    let id = get_prop(cx, parent, "id")?;
    let is_repl = match id.as_string() {
        Some(s) => {
            let s = rust_str(cx, s.into())?;
            s == "<repl>" || s == "internal/preload"
        }
        None => false,
    };
    if is_repl {
        let cwd_res: JsResult<String> = (|| {
            let process = lazy_process(cx, data)?;
            let cwd_fn = get_prop(cx, process, "cwd")?;
            let cwd = call_js(cx, cwd_fn, process, &[])?;
            rust_str(cx, cwd)
        })();
        match cwd_res {
            Ok(cwd_str) => return Ok(Some(format!("{cwd_str}{}", path_sep()))),
            Err(t) => {
                // Must clear caught exception before returning fallback (propagates termination).
                cx.catch_exception(t)?;
                return Ok(None);
            }
        }
    }
    Ok(None)
}

#[cold]
#[inline(never)]
fn create_esm_not_found_err<'s>(
    cx: &mut Cx<'s>,
    request: &str,
    pkg_path: Option<&str>,
) -> ep9_vm::Throw {
    let msg = format!("Cannot find module '{request}'");
    let t = cx.throw_error(ErrorKind::Error, &msg);
    let err = match cx.catch_exception(t) {
        Ok(e) => e,
        Err(t) => return t,
    };
    if let Some(o) = err.as_object() {
        let attach: JsResult<()> = (|| {
            let code = js_str(cx, "MODULE_NOT_FOUND")?;
            put_prop(cx, o.into(), "code", code.into())?;
            if let Some(p) = pkg_path.filter(|p| !p.is_empty()) {
                let ps = js_str(cx, p)?;
                put_prop(cx, o.into(), "path", ps.into())?;
            }
            Ok(())
        })();
        if let Err(t) = attach {
            return t;
        }
    }
    cx.throw(err)
}

fn finalize_esm_resolution<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    resolved_url: Local<'s>,
    parent_path: Option<&str>,
    pkg_path: Option<&str>,
) -> JsResult<String> {
    let resolved_str = rust_str(cx, resolved_url)?;
    if has_encoded_sep(&resolved_str) {
        return Err(throw_invalid_module_specifier(
            cx,
            &resolved_str,
            "must not include encoded \"/\" or \"\\\" characters",
            parent_path,
        ));
    }
    let k = k_of(cx, data)?;
    let url_mod = node::get(cx, k, "node:url")?;
    let f2p = get_prop(cx, url_mod, "fileURLToPath")?;
    let file_v = call_js(cx, f2p, Local::undefined(), &[resolved_url])?;
    let filename = rust_str(cx, file_v)?;
    if let Some(actual) = try_file(cx, data, &filename)? {
        return Ok(actual);
    }
    Err(create_esm_not_found_err(cx, &filename, pkg_path))
}

fn try_self<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    parent_path: Option<&str>,
    request: &str,
    conditions: Local<'s>,
) -> JsResult<Option<String>> {
    let Some(parent_path) = parent_path else {
        return Ok(None);
    };
    let pkg = resolve::get_nearest_parent_package_json(cx, data, parent_path)?;
    let pkg_data = get_prop(cx, pkg.into(), "data")?.as_object();
    let Some(pkg_data) = pkg_data else {
        return Ok(None);
    };
    if get_prop(cx, pkg_data.into(), "exports")?.is_undefined() {
        return Ok(None);
    }
    let pkg_name_v = get_prop(cx, pkg_data.into(), "name")?;
    if pkg_name_v.is_undefined() {
        return Ok(None);
    }
    let pkg_name = rust_str(cx, pkg_name_v)?;
    let expansion = if request == pkg_name {
        ".".to_owned()
    } else if request.starts_with(&pkg_name)
        && request.as_bytes().get(pkg_name.len()) == Some(&b'/')
    {
        format!(".{}", request.get(pkg_name.len()..).unwrap_or(""))
    } else {
        return Ok(None);
    };

    let pjson_path_v = get_prop(cx, pkg.into(), "path")?;
    let pjson_path = rust_str(cx, pjson_path_v)?;
    let pkg_dir = path_dirname(cx, data, &pjson_path)?;
    let pjson_url = resolve::path_to_file_url_obj(cx, data, &pjson_path)?;
    let parent_url = resolve::path_to_file_url_obj(cx, data, parent_path)?;
    match resolve::package_exports_resolve(
        cx,
        data,
        pjson_url,
        &expansion,
        pkg_data,
        Some(parent_url),
        conditions,
    ) {
        Ok(resolved) => {
            finalize_esm_resolution(cx, data, resolved, Some(parent_path), Some(&pkg_dir)).map(Some)
        }
        Err(t) => {
            let e = cx.catch_exception(t)?;
            if error_code_is(cx, e, "ERR_MODULE_NOT_FOUND")? {
                return Err(create_esm_not_found_err(cx, &expansion, Some(&pkg_dir)));
            }
            Err(cx.throw(e))
        }
    }
}

#[cold]
#[inline(never)]
fn resolve_exports<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    nm_path: &str,
    request: &str,
    conditions: Local<'s>,
) -> JsResult<Option<String>> {
    let Some((name, expansion)) = parse_exports_request(request) else {
        return Ok(None);
    };
    let pkg_path = path_resolve(cx, data, &[nm_path, name])?;
    let pkg = call_read_package(cx, data, &pkg_path)?;
    let exists_v = get_prop(cx, pkg.into(), "exists")?;
    if !cx.to_boolean(exists_v) {
        return Ok(None);
    }
    let exports_v = get_prop(cx, pkg.into(), "exports")?;
    if exports_v.is_undefined_or_null() {
        return Ok(None);
    }
    let pjson_path = format!("{pkg_path}/package.json");
    let pjson_url = resolve::path_to_file_url_obj(cx, data, &pjson_path)?;
    let subpath = format!(".{expansion}");
    match resolve::package_exports_resolve(cx, data, pjson_url, &subpath, pkg, None, conditions) {
        Ok(resolved) => {
            finalize_esm_resolution(cx, data, resolved, None, Some(&pkg_path)).map(Some)
        }
        Err(t) => {
            let e = cx.catch_exception(t)?;
            if error_code_is(cx, e, "ERR_MODULE_NOT_FOUND")? {
                return Err(create_esm_not_found_err(cx, request, Some(&pjson_path)));
            }
            Err(cx.throw(e))
        }
    }
}

pub(super) fn error_code_is<'s>(cx: &mut Cx<'s>, err: Local<'s>, want: &str) -> JsResult<bool> {
    let Some(o) = err.as_object() else {
        return Ok(false);
    };
    let code = get_prop(cx, o.into(), "code")?;
    let Some(s) = code.as_string() else {
        return Ok(false);
    };
    Ok(rust_str(cx, s.into())? == want)
}

// ---- `Module._findPath`, `_nodeModulePaths`, `_resolveLookupPaths` ------------------------------

old_kind! {
    find_path => find_path_steps;
    node_module_paths => node_module_paths_steps;
    resolve_lookup_paths => resolve_lookup_paths_steps;
    module_load => module_load_steps;
    resolve_filename => resolve_filename_steps;
    proto_load => proto_load_steps;
    proto_require => proto_require_steps;
    proto_compile => proto_compile_steps;
}

/// Builds `request + '\0' + Array.prototype.join.call(paths, '\0')` (or the `len === 1` shortcut
/// used by `trySelf` when `singleton_shortcut` is true), matching Node 24.22.1 without allocating
/// native vectors proportional to user-controlled `length`.
fn make_path_cache_key<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    request_js: Local<'s, ep9_vm::JsString>,
    paths_arg: Local<'s>,
    singleton_shortcut: bool,
) -> JsResult<Local<'s, ep9_vm::JsString>> {
    let nul = cx.string_of_unit(0);
    let tail = if singleton_shortcut {
        let p0 = super::get_idx(cx, paths_arg, 0)?;
        cx.to_string(p0)?
    } else {
        let join_fn = data.item(cx, ModuleItem::ArrayJoin);
        let joined = call_js(cx, join_fn, paths_arg, &[nul.into()])?;
        cx.to_string(joined)?
    };
    cx.concat_all(&[request_js, nul, tail])
}

fn find_path_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let conditions = if args.get(3).is_undefined() {
        data.item(cx, ModuleItem::CjsConditionsSet)
    } else {
        args.get(3)
    };
    find_path_direct(cx, data, args.get(0), args.get(1), conditions)
}

fn find_path_direct<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    req_v: Local<'s>,
    paths_arg: Local<'s>,
    conditions: Local<'s>,
) -> JsResult<Local<'s>> {
    let absolute_request = path_is_absolute_val(cx, data, req_v)?;
    let req_js = cx.to_string(req_v)?;
    let cache_key_js = if !absolute_request {
        if !cx.to_boolean(paths_arg) {
            return Ok(Local::boolean(false));
        }
        let len = cx
            .get_v(paths_arg, "length")
            .and_then(|v| cx.to_length(v))?;
        if len == 0 {
            return Ok(Local::boolean(false));
        }
        make_path_cache_key(cx, data, req_js, paths_arg, false)?
    } else {
        let nul = cx.string_of_unit(0);
        cx.concat_all(&[req_js, nul])?
    };

    let cache_key = cx.to_property_key(cache_key_js)?;
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let key_pc = data.key(cx, ModuleItem::KeyPathCache)?;
    let path_cache = cx.get(module_ctor, key_pc)?;
    let entry = cx.get_v(path_cache, cache_key)?;
    if cx.to_boolean(entry) {
        return Ok(entry);
    }

    let request = cx.to_rust_string(req_js)?;
    find_path_search(
        cx,
        data,
        &request,
        paths_arg,
        absolute_request,
        cache_key,
        conditions,
    )
}

fn find_path_search<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    request: &str,
    paths_arg: Local<'s>,
    absolute_request: bool,
    cache_key: Local<'s, ep9_vm::JsKey>,
    conditions: Local<'s>,
) -> JsResult<Local<'s>> {
    let trailing_slash = has_trailing_slash(request);
    let mut inside_path = true;
    if is_relative(request) {
        let norm = path_normalize(cx, data, request)?;
        if norm.starts_with("..") {
            inside_path = false;
        }
    }

    let mut exts: Option<Vec<String>> = None;
    let mut i = 0u64;
    loop {
        cx.poll_interrupt()?;
        let cur_path_owned: String;
        let cur_path: &str = if absolute_request {
            if i > 0 {
                break;
            }
            ""
        } else {
            let cur_len = cx
                .get_v(paths_arg, "length")
                .and_then(|v| cx.to_length(v))?;
            if i >= cur_len {
                break;
            }
            let cur_v = super::get_idx(cx, paths_arg, i)?;
            let Some(cur_s) = cur_v.as_string() else {
                return Err(errors::invalid_arg_type(
                    cx,
                    &"paths".into(),
                    &["array of strings".into()],
                    paths_arg,
                ));
            };
            cur_path_owned = rust_str(cx, cur_s.into())?;
            &cur_path_owned
        };
        i += 1;

        if inside_path && !cur_path.is_empty() {
            let dir_rc = call_stat(cx, data, cur_path)?;
            if stat_lt_one(cx, dir_rc)? {
                continue;
            }
        }
        if !absolute_request
            && let Some(resolved) = resolve_exports(cx, data, cur_path, request, conditions)?
        {
            return Ok(js_str(cx, &resolved)?.into());
        }
        let base_path = path_resolve(cx, data, &[cur_path, request])?;
        let mut filename: Option<String> = None;
        let rc = call_stat(cx, data, &base_path)?;
        if !trailing_slash {
            if is_stat_file(rc) {
                filename = Some(realpath_str(&base_path));
            }
            if filename.is_none() {
                let ext_list = get_extensions_keys(cx, data, &mut exts)?;
                filename = try_extensions(cx, data, &base_path, ext_list)?;
            }
        }
        if filename.is_none() && is_stat_dir(rc) {
            let ext_list = get_extensions_keys(cx, data, &mut exts)?;
            filename = try_package(cx, data, &base_path, ext_list, request)?;
        }
        if let Some(found) = filename {
            let found_js = js_str(cx, &found)?;
            let module_ctor = data.object(cx, ModuleItem::Module)?;
            let path_cache = get_prop(cx, module_ctor.into(), "_pathCache")?;
            cx.put(path_cache, cache_key, found_js)?;
            return Ok(found_js.into());
        }
    }
    Ok(Local::boolean(false))
}

fn get_extensions_keys<'a, 's>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    cache: &'a mut Option<Vec<String>>,
) -> JsResult<&'a [String]> {
    if cache.is_none() {
        let module_ctor = data.object(cx, ModuleItem::Module)?;
        let exts_v = get_prop(cx, module_ctor.into(), "_extensions")?;
        let exts_obj = cx.to_object(exts_v)?;
        let keys = cx.own_property_keys(exts_obj)?;
        let len = cx.array_length(keys).unwrap_or(0);
        let mut list: Vec<String> = Vec::<String>::with_capacity((len as usize).min(64));
        for i in 0..len {
            cx.poll_interrupt()?;
            let k = cx.get_index(keys, i)?;
            if let Some(ks) = k.as_string() {
                let prop_key = cx.to_property_key(ks)?;
                if let Some(desc) = cx.get_own_property(exts_obj, prop_key)?
                    && desc.enumerable == Some(true)
                {
                    list.push(rust_str(cx, ks.into())?);
                }
            }
        }
        *cache = Some(list);
    }
    Ok(cache.as_deref().unwrap_or(&[]))
}

fn node_module_paths_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let abs = path_resolve_val(cx, data, args.get(0))?;
    Ok(class::paths_of(cx, &abs)?.into())
}

fn resolve_lookup_paths_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let req_v = args.get(0);
    if req_v.is_undefined_or_null() {
        return Err(cx.throw_type_error("String.prototype.startsWith called on null or undefined"));
    }
    let request = rust_str(cx, req_v)?;
    resolve_lookup_paths_direct(cx, data, &request, args.get(1))
}

fn resolve_lookup_paths_direct<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    request: &str,
    parent: Local<'s>,
) -> JsResult<Local<'s>> {
    if normalize_requirable_id(request).is_some() {
        return Ok(Local::null());
    }
    let bytes = request.as_bytes();
    let is_rel_dot = bytes.first() == Some(&b'.')
        && (bytes.len() == 1
            || matches!(bytes.get(1), Some(b'.' | b'/'))
            || (cfg!(windows) && bytes.get(1) == Some(&b'\\')));

    if !is_rel_dot {
        let module_paths = data.item(cx, ModuleItem::ModulePaths);
        let mp_arr = module_paths.as_array();
        let mp_len = mp_arr.and_then(|a| cx.array_length(a)).unwrap_or(0);
        let parent_paths = if !parent.is_undefined_or_null() {
            let pp = get_prop(cx, parent, "paths")?;
            if !pp.is_undefined_or_null() {
                let len = get_prop(cx, pp, "length").and_then(|v| cx.to_length(v))?;
                if len > 0 { Some((pp, len)) } else { None }
            } else {
                None
            }
        } else {
            None
        };
        if let Some((pp, pp_len)) = parent_paths {
            let out = cx.new_array();
            let mut at = 0u64;
            for i in 0..pp_len {
                cx.poll_interrupt()?;
                let v = super::get_idx(cx, pp, i)?;
                cx.create_data_property_index_or_throw(out, at, v)?;
                at += 1;
            }
            if let Some(mp) = mp_arr {
                for i in 0..mp_len {
                    cx.poll_interrupt()?;
                    let v = cx.get_index(mp, i)?;
                    cx.create_data_property_index_or_throw(out, at, v)?;
                    at += 1;
                }
            }
            return Ok(if at > 0 { out.into() } else { Local::null() });
        }
        return Ok(if mp_len > 0 {
            module_paths
        } else {
            Local::null()
        });
    }

    let has_parent_file = if cx.to_boolean(parent) {
        let p_id = get_prop(cx, parent, "id")?;
        if cx.to_boolean(p_id) {
            let p_file = get_prop(cx, parent, "filename")?;
            cx.to_boolean(p_file)
        } else {
            false
        }
    } else {
        false
    };
    if !has_parent_file {
        let dot = js_str(cx, ".")?;
        return Ok(cx.create_array_from_list(&[dot.into()])?.into());
    }
    let parent_file = get_prop(cx, parent, "filename")?;
    let dir = path_dirname_val(cx, data, parent_file)?;
    Ok(cx.create_array_from_list(&[dir])?.into())
}

/// Calls `Module._resolveLookupPaths(request, parent)`, bypassing the JS call hop when
/// `Module._resolveLookupPaths` is still the untouched native host function.
#[inline]
fn call_resolve_lookup_paths<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    module_ctor: Local<'s, JsObject>,
    request_v: Local<'s>,
    request: &str,
    parent: Local<'s>,
) -> JsResult<Local<'s>> {
    let key_rlp = data.key(cx, ModuleItem::KeyResolveLookupPaths)?;
    let first_rlp = data.item(cx, ModuleItem::FirstResolveLookupPaths);
    if cx.own_is_as(module_ctor, key_rlp, first_rlp, false) {
        return resolve_lookup_paths_direct(cx, data, request, parent);
    }
    let rlp = cx.get(module_ctor, key_rlp)?;
    call_js(cx, rlp, module_ctor.into(), &[request_v, parent])
}

// ---- `resolveForCJSWithHooks`, `defaultLoadImpl`, `loadBuiltinWithHooks`, `loadSource` ----------

pub(super) struct CjsResolveResult<'s> {
    pub(super) url: Local<'s>,
    pub(super) format: Local<'s>,
    pub(super) filename: String,
    pub(super) filename_js: Local<'s, JsString>,
}

fn wrap_resolve_filename<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    specifier: Local<'s>,
    parent: Local<'s>,
    is_main: bool,
    options: Local<'s>,
) -> JsResult<CjsResolveResult<'s>> {
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let rf = get_prop(cx, module_ctor.into(), "_resolveFilename")?;
    let res = call_js(
        cx,
        rf,
        module_ctor.into(),
        &[specifier, parent, Local::boolean(is_main), options],
    )?;
    let res_obj = cx.to_object(res)?;
    let to_str = get_prop(cx, res_obj.into(), "toString")?;
    let s = call_js(cx, to_str, res, &[])?;
    let filename_js = cx.to_string(s)?;
    let filename = rust_str(cx, filename_js.into())?;
    Ok(CjsResolveResult {
        url: Local::undefined(),
        format: Local::undefined(),
        filename,
        filename_js,
    })
}

fn default_resolve_impl_for_cjs_loading<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    specifier: Local<'s>,
    parent: Local<'s>,
    is_main: bool,
    options: Local<'s>,
) -> JsResult<CjsResolveResult<'s>> {
    if specifier.is_string() {
        let spec_str = rust_str(cx, specifier)?;
        if spec_str.starts_with("node:") {
            let Some(normalized) = normalize_requirable_id(&spec_str) else {
                return Err(throw_unknown_builtin_module(cx, &spec_str));
            };
            let filename = normalized.to_owned();
            let filename_js = js_str(cx, normalized)?;
            let builtin_fmt = js_str(cx, "builtin")?;
            return Ok(CjsResolveResult {
                url: specifier,
                format: builtin_fmt.into(),
                filename,
                filename_js,
            });
        }
    }
    wrap_resolve_filename(cx, data, specifier, parent, is_main, options)
}

pub(super) fn resolve_for_cjs_with_hooks<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    specifier: Local<'s>,
    parent: Local<'s>,
    is_main: bool,
    require_resolve_options: Local<'s>,
    should_skip_module_hooks: bool,
) -> JsResult<CjsResolveResult<'s>> {
    let has_hooks = !should_skip_module_hooks && hooks::has_resolve_hooks(cx, data);
    if !has_hooks {
        return if cx.to_boolean(require_resolve_options) {
            wrap_resolve_filename(
                cx,
                data,
                specifier,
                parent,
                is_main,
                require_resolve_options,
            )
        } else {
            default_resolve_impl_for_cjs_loading(
                cx,
                data,
                specifier,
                parent,
                is_main,
                require_resolve_options,
            )
        };
    }
    hooks::resolve_for_cjs_with_hooks(
        cx,
        data,
        specifier,
        parent,
        is_main,
        require_resolve_options,
    )
}

/// Used by `hooks.rs` for the `defaultResolve` step of CJS `resolveWithHooks`.
pub(super) fn default_resolve_step<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    specifier: Local<'s>,
    parent: Local<'s>,
    is_main: bool,
    use_wrap_only: bool,
    options: Local<'s>,
) -> JsResult<CjsResolveResult<'s>> {
    if use_wrap_only {
        wrap_resolve_filename(cx, data, specifier, parent, is_main, options)
    } else {
        default_resolve_impl_for_cjs_loading(cx, data, specifier, parent, is_main, options)
    }
}

pub(super) fn convert_cjs_filename_to_url<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    filename: &str,
) -> JsResult<String> {
    if filename.is_empty() {
        return Ok(String::new());
    }
    let normalized = filename.strip_prefix("node:").unwrap_or(filename);
    if can_be_required_by_users(normalized) {
        return Ok(format!("node:{normalized}"));
    }
    if path_is_absolute(cx, data, filename)? {
        let u = resolve::path_to_file_url_obj(cx, data, filename)?;
        let href = get_prop(cx, u.into(), "href")?;
        return rust_str(cx, href);
    }
    Ok(filename.to_owned())
}

pub(super) fn default_load_impl_val<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    filename_v: Local<'s>,
    format: Option<&str>,
) -> JsResult<Local<'s>> {
    match format {
        None
        | Some(
            "module"
            | "commonjs"
            | "json"
            | "module-typescript"
            | "commonjs-typescript"
            | "typescript",
        ) => {
            let k = k_of(cx, data)?;
            let fs_mod = node::get(cx, k, "node:fs")?;
            let read_fn = get_prop(cx, fs_mod, "readFileSync")?;
            let utf8 = js_str(cx, "utf8")?;
            call_js(cx, read_fn, fs_mod, &[filename_v, utf8.into()])
        }
        Some("builtin") => Ok(Local::null()),
        Some(other) => {
            let filename = rust_str(cx, filename_v)?;
            let url = convert_cjs_filename_to_url(cx, data, &filename)?;
            Err(throw_unknown_module_format(cx, other, &url))
        }
    }
}

pub(super) fn default_load_impl<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    filename: &str,
    format: Option<&str>,
) -> JsResult<Local<'s>> {
    let f_js = js_str(cx, filename)?;
    default_load_impl_val(cx, data, f_js.into(), format)
}

fn load_builtin_with_hooks<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    id: &str,
    url: Local<'s>,
    format: Local<'s>,
) -> JsResult<(Option<Local<'s>>, Option<Local<'s, JsObject>>)> {
    if hooks::has_load_hooks(cx, data) {
        let url_js = if url.is_string() {
            url
        } else {
            let mut s = String::with_capacity(5 + id.len());
            s.push_str("node:");
            s.push_str(id);
            js_str(cx, &s)?.into()
        };
        let fmt_owned: String;
        let fmt: &str = if cx.to_boolean(format) {
            fmt_owned = rust_str(cx, format)?;
            &fmt_owned
        } else {
            "builtin"
        };
        let result = hooks::load_builtin_with_hooks(cx, data, id, url_js, fmt)?;
        let res_fmt = get_prop(cx, result.into(), "format")?;
        if cx.to_boolean(res_fmt) {
            let res_fmt_str = rust_str(cx, res_fmt)?;
            if res_fmt_str != "builtin" {
                return Ok((None, Some(result)));
            }
        }
    }
    let k = k_of(cx, data)?;
    let mut name = String::with_capacity(5 + id.len());
    name.push_str("node:");
    name.push_str(id);
    let exports = node::get(cx, k, &name)?;
    Ok((Some(exports), None))
}

// ---- `Module._load` -----------------------------------------------------------------------------

fn get_exports_for_circular_require<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    module: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let last_parent = match fields_get(cx, data, module.into())? {
        Some(f) => get_prop(cx, f.into(), "lastParent")?,
        None => Local::undefined(),
    };
    check_cycle_modules(cx, module.into(), last_parent)?;
    get_prop(cx, module.into(), "exports")
}

fn optional_filename<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<String>> {
    let Some(obj) = v.as_object() else {
        return Ok(None);
    };
    let name = get_prop(cx, obj.into(), "filename")?;
    match name.as_string() {
        Some(s) => Ok(Some(rust_str(cx, s.into())?)),
        None => Ok(None),
    }
}

fn node_of_name(cx: &mut Cx<'_>, name: Option<String>) -> JsResult<Option<ModuleId>> {
    let Some(name) = name else {
        return Ok(None);
    };
    let rt = shared(cx)?;
    let id = rt.loader.borrow_mut().file_node(Path::new(&name));
    Ok(Some(id))
}

fn check_cycle_modules<'s>(cx: &mut Cx<'s>, module: Local<'s>, parent: Local<'s>) -> JsResult<()> {
    let name = optional_filename(cx, module)?;
    let parent_name = optional_filename(cx, parent)?;
    if let Some(name) = name {
        let from = node_of_name(cx, parent_name)?;
        let rt = shared(cx)?;
        cjs::check_cycle(cx, &rt, &name, from)?;
    }
    Ok(())
}

fn module_load_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    cx.check_native_stack()?;
    let data = Data::of(cx, &args)?;
    let request_v = args.get(0);
    let parent = args.get(1);
    let is_main = cx.to_boolean(args.get(2));
    let internal_options = if args.get(3).is_undefined() {
        data.item(cx, ModuleItem::EmptyObject)
    } else {
        args.get(3)
    };
    let module_ctor = data.object(cx, ModuleItem::Module)?;

    let mut rel_key: Option<Local<'s, JsString>> = None;
    if cx.to_boolean(parent) {
        let parent_path_v = get_prop(cx, parent, "path")?;
        let parent_path_js = cx.to_string(parent_path_v)?;
        let req_js = cx.to_string(request_v)?;
        let nul = js_str(cx, "\0")?;
        let key_js = cx.concat_all(&[parent_path_js, nul, req_js])?;
        let rel_cache = data.object(cx, ModuleItem::RelResolveCache)?;
        let cached_name = cx.get(rel_cache, key_js)?;
        let found_name_js: Option<Local<'s, JsString>> = if !cached_name.is_undefined() {
            Some(cx.to_string(cached_name)?)
        } else if !has_lone_surrogate(cx, parent_path_js)? && !has_lone_surrogate(cx, req_js)? {
            let parent_path = rust_str(cx, parent_path_js.into())?;
            let req_str = rust_str(cx, req_js.into())?;
            let found = {
                let rt = shared(cx)?;
                rt.loader.borrow_mut().found(&parent_path, &req_str)
            };
            match found {
                Some(name) => Some(js_str(cx, &name)?),
                None => None,
            }
        } else {
            None
        };
        if let Some(filename_js) = found_name_js {
            let cache = get_prop(cx, module_ctor.into(), "_cache")?;
            let cached_mod = cx.get_v(cache, filename_js)?;
            if !cached_mod.is_undefined() {
                update_children(cx, data, parent, cached_mod, true)?;
                let loaded_v = get_prop(cx, cached_mod, "loaded")?;
                if !cx.to_boolean(loaded_v) {
                    let cached_obj = cx.to_object(cached_mod)?;
                    return get_exports_for_circular_require(cx, data, cached_obj);
                }
                return get_prop(cx, cached_mod, "exports");
            }
            let _ = cx.delete(rel_cache, key_js)?;
        }
        rel_key = Some(key_js);
    }

    let resolved_opt = get_prop(cx, internal_options, "resolved")?;
    let resolve_res = if !resolved_opt.is_undefined_or_null() {
        let url_v = get_prop(cx, resolved_opt, "url")?;
        let fmt_v = get_prop(cx, resolved_opt, "format")?;
        let file_v = get_prop(cx, resolved_opt, "filename")?;
        let filename_js = cx.to_string(file_v)?;
        CjsResolveResult {
            url: url_v,
            format: fmt_v,
            filename: rust_str(cx, filename_js.into())?,
            filename_js,
        }
    } else {
        let req_res_opts = get_prop(cx, internal_options, "requireResolveOptions")?;
        let skip_hooks_v = get_prop(cx, internal_options, "shouldSkipModuleHooks")?;
        let skip_hooks = cx.to_boolean(skip_hooks_v);
        resolve_for_cjs_with_hooks(
            cx,
            data,
            request_v,
            parent,
            is_main,
            req_res_opts,
            skip_hooks,
        )?
    };

    let mut format: Local<'s> = resolve_res.format;
    let url = resolve_res.url;
    let filename = resolve_res.filename;
    let filename_js = resolve_res.filename_js;

    let mut result_from_load_hook: Option<Local<'s, JsObject>> = None;
    if url.is_string() && request_v.is_string() && cx.is_strictly_equal(url, request_v) {
        let req_js = cx.to_string(request_v)?;
        if !has_lone_surrogate(cx, req_js)? {
            let req_str = rust_str(cx, req_js.into())?;
            if req_str.starts_with("node:")
                && let Some(normalized) = normalize_requirable_id(&req_str)
            {
                let (exports, hook_res) =
                    load_builtin_with_hooks(cx, data, normalized, url, format)?;
                if let Some(exports) = exports {
                    return Ok(exports);
                }
                if let Some(res) = hook_res {
                    format = get_prop(cx, res.into(), "format")?;
                    result_from_load_hook = Some(res);
                }
            }
        }
    }

    let k_is_main = data.key(cx, ModuleItem::SymIsMain)?;
    let k_cached_esm = data.key(cx, ModuleItem::SymIsCachedByEsm)?;
    let k_url = data.key(cx, ModuleItem::SymUrl)?;
    let k_format = data.key(cx, ModuleItem::SymFormat)?;
    let k_is_exec = data.key(cx, ModuleItem::SymIsExecuting)?;

    let mut cached_module: Option<Local<'s, JsObject>> = None;
    if result_from_load_hook.is_none() {
        let cache = get_prop(cx, module_ctor.into(), "_cache")?;
        let cm = cx.get_v(cache, filename_js)?;
        if !cm.is_undefined() {
            update_children(cx, data, parent, cm, true)?;
            let cm_loaded = get_prop(cx, cm, "loaded")?;
            if cx.to_boolean(cm_loaded) {
                return get_prop(cx, cm, "exports");
            }
            let cm_obj = cx.to_object(cm)?;
            let cached_esm_v = cx.get(cm_obj, k_cached_esm)?;
            if !cx.to_boolean(cached_esm_v) {
                return get_exports_for_circular_require(cx, data, cm_obj);
            }
            let own = fields_of(cx, data, cm_obj.into())?;
            let visited_v = get_prop(cx, own.into(), "visited")?;
            let is_exec_v = cx.get(cm_obj, k_is_exec)?;
            if cx.to_boolean(visited_v) || cx.to_boolean(is_exec_v) {
                return get_exports_for_circular_require(cx, data, cm_obj);
            }
            put_prop(cx, own.into(), "visited", Local::boolean(true))?;
            cached_module = Some(cm_obj);
        }
    }

    if result_from_load_hook.is_none()
        && !has_lone_surrogate(cx, filename_js)?
        && can_be_required_without_scheme(&filename)
    {
        let (exports, hook_res) = load_builtin_with_hooks(cx, data, &filename, url, format)?;
        if let Some(exports) = exports {
            return Ok(exports);
        }
        if let Some(res) = hook_res {
            format = get_prop(cx, res.into(), "format")?;
            result_from_load_hook = Some(res);
        }
    }

    let module = if let Some(cm) = cached_module {
        let own = fields_of(cx, data, cm.into())?;
        put_prop(cx, own.into(), "lastParent", parent)?;
        cm
    } else {
        let m = cx.construct(module_ctor, &[filename_js.into(), parent], module_ctor)?;
        if is_main {
            let k = k_of(cx, data)?;
            keep::put_main_module(cx, k, m.into())?;
            let req_v = get_prop(cx, m.into(), "require")?;
            let Some(req_obj) = req_v.as_object() else {
                return Err(cx.throw_type_error("Object.defineProperty called on non-object"));
            };
            set_own_property(cx, req_obj, "main", m.into())?;
            let dot = js_str(cx, ".")?;
            put_prop(cx, m.into(), "id", dot.into())?;
            cx.put(m, k_is_main, Local::boolean(true))?;
        } else {
            cx.put(m, k_is_main, Local::boolean(false))?;
        }
        if let Some(res) = result_from_load_hook {
            let src = get_prop(cx, res.into(), "source")?;
            let own = fields_of(cx, data, m.into())?;
            put_prop(cx, own.into(), "source", src)?;
        }
        let cache = get_prop(cx, module_ctor.into(), "_cache")?;
        cx.put(cache, filename_js, m)?;
        cx.put(m, k_cached_esm, Local::boolean(false))?;
        cx.put(m, k_url, url)?;
        cx.put(m, k_format, format)?;
        m
    };

    let opt_source = get_prop(cx, internal_options, "source")?;
    if !opt_source.is_undefined() {
        let own = fields_of(cx, data, module.into())?;
        if get_prop(cx, own.into(), "source")?.is_undefined_or_null() {
            put_prop(cx, own.into(), "source", opt_source)?;
        }
        if cx.get(module, k_url)?.is_undefined_or_null() && !url.is_undefined() {
            cx.put(module, k_url, url)?;
        }
        if cx.get(module, k_format)?.is_undefined_or_null() && !format.is_undefined() {
            cx.put(module, k_format, format)?;
        }
    }

    if !parent.is_undefined()
        && let Some(rk) = rel_key
    {
        let rel_cache = data.object(cx, ModuleItem::RelResolveCache)?;
        cx.put(rel_cache, rk, filename_js)?;
    }

    let load_res = (|| {
        let load_fn = get_prop(cx, module.into(), "load")?;
        call_js(cx, load_fn, module.into(), &[filename_js.into()])?;
        Ok(())
    })();

    if let Err(t) = load_res {
        let e = cx.catch_exception(t)?;
        let cache = get_prop(cx, module_ctor.into(), "_cache")?;
        let cache_obj = cx.to_object(cache)?;
        cx.delete_property_or_throw(cache_obj, filename_js)?;
        if !parent.is_undefined() {
            if let Some(rk) = rel_key {
                let rel_cache = data.object(cx, ModuleItem::RelResolveCache)?;
                let _ = cx.delete(rel_cache, rk)?;
            }
            if !parent.is_undefined_or_null() {
                let children = get_prop(cx, parent, "children")?;
                if children.is_object()
                    && cx.is_array_or_throw(children)?
                    && let Some(arr) = children.as_object()
                {
                    let idx_fn = get_prop(cx, arr.into(), "indexOf")?;
                    let idx_v = call_js(cx, idx_fn, arr.into(), &[module.into()])?;
                    if let Some(idx) = idx_v.as_number()
                        && idx != -1.0
                    {
                        let splice_fn = get_prop(cx, arr.into(), "splice")?;
                        call_js(cx, splice_fn, arr.into(), &[idx_v, Local::int32(1)])?;
                    }
                }
            }
        }
        return Err(cx.throw(e));
    }

    get_prop(cx, module.into(), "exports")
}

// ---- `Module._resolveFilename` ------------------------------------------------------------------

fn resolve_filename_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    cx.check_native_stack()?;
    let data = Data::of(cx, &args)?;
    let request_v = args.get(0);
    let parent = args.get(1);
    let is_main = args.get(2);
    let options = args.get(3);

    // Match Node: `normalizeRequirableId` calls `request.startsWith('node:')`, so non-string throws TypeError.
    let Some(req_s) = request_v.as_string() else {
        return Err(cx.throw_type_error("request.startsWith is not a function"));
    };
    let request = rust_str(cx, req_s.into())?;
    if normalize_requirable_id(&request).is_some() {
        return Ok(request_v);
    }

    let conditions = if !options.is_undefined_or_null() {
        let c = get_prop(cx, options, "conditions")?;
        if cx.to_boolean(c) {
            c
        } else {
            data.item(cx, ModuleItem::CjsConditionsSet)
        }
    } else {
        data.item(cx, ModuleItem::CjsConditionsSet)
    };

    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let paths = if is_non_callable_object(options) {
        let opt_paths = get_prop(cx, options, "paths")?;
        if opt_paths.is_object() && cx.is_array_or_throw(opt_paths)? {
            if is_relative(&request) {
                opt_paths
            } else {
                let empty = js_str(cx, "")?;
                let fake_parent =
                    cx.construct(module_ctor, &[empty.into(), Local::null()], module_ctor)?;
                let out_paths = cx.new_array();
                let set_proto = cx.intrinsic(IntrinsicId::SetPrototype);
                let seen = cx.new_collection(set_proto, ObjectClass::Set);
                let mut out_len = 0u64;
                let mut i = 0u64;
                loop {
                    let cur_opt_paths = get_prop(cx, options, "paths")?;
                    let opt_len = cx
                        .get_v(cur_opt_paths, "length")
                        .and_then(|v| cx.to_length(v))?;
                    if i >= opt_len {
                        break;
                    }
                    cx.poll_interrupt()?;
                    let p = super::get_idx(cx, cur_opt_paths, i)?;
                    let nmp = get_prop(cx, module_ctor.into(), "_nodeModulePaths")?;
                    let fp = call_js(cx, nmp, module_ctor.into(), &[p])?;
                    put_prop(cx, fake_parent.into(), "paths", fp)?;
                    let lookup = call_resolve_lookup_paths(
                        cx,
                        data,
                        module_ctor,
                        request_v,
                        &request,
                        fake_parent.into(),
                    )?;
                    let mut j = 0u64;
                    loop {
                        let l_len = get_prop(cx, lookup, "length").and_then(|v| cx.to_length(v))?;
                        if j >= l_len {
                            break;
                        }
                        cx.poll_interrupt()?;
                        let item = super::get_idx(cx, lookup, j)?;
                        if !cx.collection_has(seen, ObjectClass::Set, item)? {
                            cx.collection_set(seen, ObjectClass::Set, item, Local::undefined())?;
                            cx.create_data_property_index_or_throw(out_paths, out_len, item)?;
                            out_len += 1;
                        }
                        j += 1;
                    }
                    i += 1;
                }
                out_paths.into()
            }
        } else if opt_paths.is_undefined() {
            call_resolve_lookup_paths(cx, data, module_ctor, request_v, &request, parent)?
        } else {
            return Err(errors::invalid_arg_value(
                cx,
                &"options.paths".into(),
                opt_paths,
                &"is invalid".into(),
            ));
        }
    } else {
        call_resolve_lookup_paths(cx, data, module_ctor, request_v, &request, parent)?
    };

    let parent_path = try_self_parent_path(cx, data, parent)?;

    if request.starts_with('#') {
        let parent_file = get_prop(cx, parent, "filename")?;
        let is_repl = if cx.to_boolean(parent_file) {
            true
        } else {
            let pid = get_prop(cx, parent, "id")?;
            match pid.as_string() {
                Some(s) => rust_str(cx, s.into())? == "<repl>",
                None => false,
            }
        };
        if is_repl && let Some(pp) = parent_path.as_deref() {
            let pkg = resolve::get_nearest_parent_package_json(cx, data, pp)?;
            if let Some(pkg_data) = get_prop(cx, pkg.into(), "data")?.as_object()
                && !get_prop(cx, pkg_data.into(), "imports")?.is_undefined_or_null()
            {
                let pjson_path_v = get_prop(cx, pkg.into(), "path")?;
                let pjson_path = rust_str(cx, pjson_path_v)?;
                let parent_url = resolve::path_to_file_url_obj(cx, data, pp)?;
                match resolve::package_imports_resolve(cx, data, &request, parent_url, conditions) {
                    Ok(resolved) => {
                        let actual = finalize_esm_resolution(
                            cx,
                            data,
                            resolved,
                            Some(pp),
                            Some(&pjson_path),
                        )?;
                        return Ok(js_str(cx, &actual)?.into());
                    }
                    Err(t) => {
                        let e = cx.catch_exception(t)?;
                        if error_code_is(cx, e, "ERR_MODULE_NOT_FOUND")? {
                            return Err(create_esm_not_found_err(cx, &request, None));
                        }
                        return Err(cx.throw(e));
                    }
                }
            }
        }
    }

    if let Some(self_resolved) = try_self(cx, data, parent_path.as_deref(), &request, conditions)? {
        let val = js_str(cx, &self_resolved)?;
        if cx.to_boolean(paths) {
            let p_len = get_prop(cx, paths, "length").and_then(|v| cx.to_length(v))?;
            let cache_key_js = make_path_cache_key(cx, data, req_s, paths, p_len == 1)?;
            let cache_key = cx.to_property_key(cache_key_js)?;
            let path_cache = get_prop(cx, module_ctor.into(), "_pathCache")?;
            cx.put(path_cache, cache_key, val)?;
        }
        return Ok(val.into());
    }

    let key_fp = data.key(cx, ModuleItem::KeyFindPath)?;
    let first_fp = data.item(cx, ModuleItem::FirstFindPath);
    let filename = if cx.own_is_as(module_ctor, key_fp, first_fp, false) {
        find_path_direct(cx, data, request_v, paths, conditions)?
    } else {
        let fp = cx.get(module_ctor, key_fp)?;
        call_js(
            cx,
            fp,
            module_ctor.into(),
            &[request_v, paths, is_main, conditions],
        )?
    };
    if cx.to_boolean(filename) {
        return Ok(filename);
    }

    let (stack_arr, stack_len) = get_require_stack(cx, data, parent)?;
    let prefix = js_str(cx, "Cannot find module '")?;
    let msg_js = if stack_len > 0 {
        let join_fn = data.item(cx, ModuleItem::ArrayJoin);
        let sep = js_str(cx, "\n- ")?;
        let joined = call_js(cx, join_fn, stack_arr.into(), &[sep.into()])?;
        let joined_s = cx.to_string(joined)?;
        let header = js_str(cx, "'\nRequire stack:\n- ")?;
        cx.concat_all(&[prefix, req_s, header, joined_s])?
    } else {
        let quote = js_str(cx, "'")?;
        cx.concat_all(&[prefix, req_s, quote])?
    };
    let err_proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    let err = cx.new_thrown_error(err_proto, Some(msg_js));
    let code = js_str(cx, "MODULE_NOT_FOUND")?;
    set_own_property(cx, err, "code", code.into())?;
    set_own_property(cx, err, "requireStack", stack_arr.into())?;
    Err(cx.throw(err))
}

#[cold]
#[inline(never)]
fn get_require_stack<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    parent: Local<'s>,
) -> JsResult<(Local<'s, ep9_vm::JsArray>, u64)> {
    let parents = data.item(cx, ModuleItem::Parents);
    let stack = cx.new_array();
    let mut idx = 0u64;
    let mut cursor = parent;
    while cx.to_boolean(cursor) {
        cx.poll_interrupt()?;
        let filename = get_prop(cx, cursor, "filename")?;
        let entry = if cx.to_boolean(filename) {
            filename
        } else {
            get_prop(cx, cursor, "id")?
        };
        cx.create_data_property_index_or_throw(stack, idx, entry)?;
        idx += 1;
        if !cx.can_be_held_weakly(cursor) {
            break;
        }
        cursor = cx
            .collection_get(parents, ObjectClass::WeakMap, cursor)?
            .unwrap_or(Local::undefined());
    }
    Ok((stack, idx))
}

// ---- `Module.prototype.{load, require, _compile}` -----------------------------------------------

fn get_extension_for_format(format: &str) -> &'static str {
    match format {
        "addon" => ".node",
        "json" => ".json",
        _ => ".js",
    }
}

fn proto_load_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let filename_v = args.get(0);
    let loaded_v = get_prop(cx, this, "loaded")?;
    if cx.to_boolean(loaded_v) {
        let id_v = get_prop(cx, this, "id")?;
        let id = rust_str(cx, id_v)?;
        let mut text = Text::new();
        text.push("The module ");
        text.push(&id);
        text.push(" is loaded");
        return Err(errors::throw(cx, Code::InternalAssertion, text));
    }
    if get_prop(cx, this, "filename")?.is_undefined_or_null() {
        put_prop(cx, this, "filename", filename_v)?;
    }
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    if get_prop(cx, this, "paths")?.is_undefined_or_null() {
        let dir_v = path_dirname_val(cx, data, filename_v)?;
        let nmp = get_prop(cx, module_ctor.into(), "_nodeModulePaths")?;
        let paths = call_js(cx, nmp, module_ctor.into(), &[dir_v])?;
        put_prop(cx, this, "paths", paths)?;
    }
    let k_format = data.key(cx, ModuleItem::SymFormat)?;
    let fmt_v = cx.get_v(this, k_format)?;
    let extension = if !fmt_v.is_undefined() {
        let fmt_s = match fmt_v.as_string() {
            Some(s) => rust_str(cx, s.into())?,
            None => String::new(),
        };
        get_extension_for_format(&fmt_s).to_owned()
    } else {
        find_longest_registered_extension_val(cx, data, filename_v)?
    };

    let exts = get_prop(cx, module_ctor.into(), "_extensions")?;
    let handler = get_prop(cx, exts, extension.as_str())?;
    call_js(cx, handler, exts, &[this, filename_v])?;
    put_prop(cx, this, "loaded", Local::boolean(true))?;

    let exports = get_prop(cx, this, "exports")?;
    let own = fields_of(cx, data, this)?;
    put_prop(cx, own.into(), "exported", exports)?;
    Ok(Local::undefined())
}

fn proto_require_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let id = args.get(0);
    validate::string(cx, id, "id".into())?;
    if let Some(id_s) = id.as_string() {
        let len = cx.string_len(id_s);
        if len == 0 {
            return Err(errors::invalid_arg_value(
                cx,
                &"id".into(),
                id,
                &"must be a non-empty string".into(),
            ));
        }
        // Match Node's `wrapModuleLoad` trace label length check for requests near MAX_STRING.
        if len > (1 << 28) {
            let id_v = get_prop(cx, this, "id")?;
            let this_id = cx.to_string(id_v)?;
            let b0 = js_str(cx, "[")?;
            let b1 = js_str(cx, "] [")?;
            let b2 = js_str(cx, "]")?;
            let _ = cx.concat_all(&[b0, this_id, b1, id_s, b2])?;
        }
    }
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let load_fn = get_prop(cx, module_ctor.into(), "_load")?;
    call_js(
        cx,
        load_fn,
        module_ctor.into(),
        &[id, this, Local::boolean(false)],
    )
}

#[cold]
#[inline(never)]
pub(super) fn should_use_esm_loader<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    filename: &str,
) -> JsResult<bool> {
    if filename.ends_with(".mjs") || filename.ends_with(".mts") {
        return Ok(true);
    }
    if filename.ends_with(".cjs") || filename.ends_with(".cts") || filename.ends_with(".node") {
        return Ok(false);
    }
    let url = resolve::path_to_file_url_obj(cx, data, filename)?;
    let pkg = resolve::get_package_scope_config(cx, data, url.into())?;
    let ty = get_prop(cx, pkg.into(), "type")?;
    Ok(ty
        .as_string()
        .map(|s| rust_str(cx, s.into()))
        .transpose()?
        .as_deref()
        == Some("module"))
}

#[cold]
#[inline(never)]
pub(super) fn boot_esm_file<'s>(cx: &mut Cx<'s>, data: Data<'s>, filename: &str) -> JsResult<()> {
    let url_obj = resolve::path_to_file_url_obj(cx, data, filename)?;
    let href = get_prop(cx, url_obj.into(), "href")?;
    let boot = run_lib_ts(cx, "node:module", crate::runtime::BOOT_SOURCE)?;
    call_js(cx, boot, Local::undefined(), &[href])?;
    Ok(())
}

#[cold]
#[inline(never)]
fn load_esm_from_cjs<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    module: Local<'s>,
    filename: &str,
    source: &str,
    typescript: bool,
) -> JsResult<()> {
    let k_is_main = data.key(cx, ModuleItem::SymIsMain)?;
    let is_main_v = cx.get_v(module, k_is_main)?;
    if cx.to_boolean(is_main_v) {
        let k = k_of(cx, data)?;
        keep::put_main_module(cx, k, Local::undefined())?;
        return boot_esm_file(cx, data, filename);
    }
    let parent = match fields_get(cx, data, module)? {
        Some(f) => get_prop(cx, f.into(), "lastParent")?,
        None => Local::undefined(),
    };
    if hooks::has_resolve_hooks(cx, data) || hooks::has_load_hooks(cx, data) {
        hooks::link_required(cx, data, filename, source, typescript)?;
    }
    let mod_obj = cx.to_object(module)?;
    let parent_name = optional_filename(cx, parent)?;
    let parent_id = node_of_name(cx, parent_name)?;
    let rt = shared(cx)?;
    custom::give_text_of_file(cx, &rt, filename, source, typescript)?;
    let id = rt.loader.borrow_mut().file_node(Path::new(filename));
    rt.loader.borrow_mut().starts(id, parent_id);
    let r = cjs::load_esm(cx, &rt, mod_obj, filename, parent_id);
    rt.loader.borrow_mut().ends(id);
    r
}

fn proto_compile_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let content_v = args.get(0);
    let filename_v = args.get(1);
    let format_v = args.get(2);
    let filename = rust_str(cx, filename_v)?;
    let format_opt = if format_v.is_undefined() || format_v.is_null() {
        None
    } else {
        Some(rust_str(cx, format_v)?)
    };
    let typescript = matches!(
        format_opt.as_deref(),
        Some("commonjs-typescript" | "module-typescript" | "typescript")
    );
    if typescript && has_node_modules_segment(&filename) {
        let url = convert_cjs_filename_to_url(cx, data, &filename)?;
        return Err(errors::throw_with(
            cx,
            Code::UnsupportedNodeModulesTypeStripping,
            &[&url],
        ));
    }

    if !matches!(format_opt.as_deref(), Some("module" | "module-typescript")) {
        let detect = format_v.is_undefined()
            || format_v.is_null()
            || format_opt.as_deref() == Some("typescript");
        let compiled_wrapper = if has_flag(cx, data, FLAG_PATCHED) {
            let module_ctor = data.object(cx, ModuleItem::Module)?;
            let wrap_fn = get_prop(cx, module_ctor.into(), "wrap")?;
            let wrapped = call_js(cx, wrap_fn, module_ctor.into(), &[content_v])?;
            let wrapped_str = rust_str(cx, wrapped)?;
            load::count(Compile::File);
            match ep9_frontend::compile_script_with_completion(&wrapped_str, Strictness::Sloppy) {
                Ok(unit) => cx.run_script(unit, &filename)?,
                Err(e) => return Err(error::BadText::new(&filename, &wrapped_str, &e, 0).throw(cx)),
            }
        } else {
            let content_str = rust_str(cx, content_v)?;
            let rt = shared(cx)?;
            if rt.source_maps.is_on()
                && let Some(module) = this.as_object()
            {
                let k = k_of(cx, data)?;
                let text = [filename.as_str(), content_str.as_str()];
                super::super::source_map::cache::loaded_module(cx, k, &rt, module, text)?;
            }
            cjs::compile_text(cx, &filename, &content_str, typescript, detect)?
        };
        if !compiled_wrapper.is_undefined() {
            let this_obj = cx.to_object(this)?;
            let dirname = path_dirname(cx, data, &filename)?;
            let dirname_js = js_str(cx, &dirname)?;
            let require = make_require_function(cx, data, this_obj, &filename)?;
            let exports = get_prop(cx, this_obj.into(), "exports")?;
            let k_exec = data.key(cx, ModuleItem::SymIsExecuting)?;
            cx.put(this_obj, k_exec, Local::boolean(true))?;
            let parent = match fields_get(cx, data, this_obj.into())? {
                Some(f) => get_prop(cx, f.into(), "lastParent")?,
                None => Local::undefined(),
            };
            let parent_name = optional_filename(cx, parent)?;
            let parent_id = node_of_name(cx, parent_name)?;
            let this_id = node_of_name(cx, Some(filename.clone()))?;
            if let Some(id) = this_id {
                shared(cx)?.loader.borrow_mut().starts(id, parent_id);
            }
            let call_res = call_js(
                cx,
                compiled_wrapper,
                exports,
                &[
                    exports,
                    require.into(),
                    this_obj.into(),
                    filename_v,
                    dirname_js.into(),
                ],
            );
            if let Some(id) = this_id {
                shared(cx)?.loader.borrow_mut().ends(id);
            }
            let result = call_res?;
            cx.put(this_obj, k_exec, Local::boolean(false))?;
            return Ok(result);
        }
    }

    let content_str = rust_str(cx, content_v)?;
    load_esm_from_cjs(cx, data, this, &filename, &content_str, typescript)?;
    Ok(Local::undefined())
}

// ---- `loadSource`, `loadJS`, `loadJSON`, `loadAddon` --------------------------------------------

pub(super) fn load_source<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    module: Local<'s>,
    filename: &str,
    format_v: Local<'s>,
) -> JsResult<(Local<'s>, Local<'s>)> {
    let k_format = data.key(cx, ModuleItem::SymFormat)?;
    if cx.get_v(module, k_format)?.is_undefined() {
        cx.put(module, k_format, format_v)?;
    }
    let own = fields_of(cx, data, module)?;
    let existing = get_prop(cx, own.into(), "source")?;
    if !existing.is_undefined() {
        let cur_fmt = cx.get_v(module, k_format)?;
        return Ok((existing, cur_fmt));
    }
    if !hooks::has_load_hooks(cx, data) {
        let fmt_opt = if format_v.is_undefined_or_null() {
            None
        } else {
            Some(rust_str(cx, format_v)?)
        };
        let source = default_load_impl(cx, data, filename, fmt_opt.as_deref())?;
        return Ok((source, format_v));
    }
    hooks::load_source_with_hooks(cx, data, module, own, filename)
}

fn package_type<'s>(cx: &mut Cx<'s>, data: Data<'s>, filename: &str) -> JsResult<Option<String>> {
    let pkg = resolve::get_nearest_parent_package_json(cx, data, filename)?;
    let Some(pkg_data) = get_prop(cx, pkg.into(), "data")?.as_object() else {
        return Ok(None);
    };
    let t = get_prop(cx, pkg_data.into(), "type")?;
    match t.as_string() {
        Some(s) => Ok(Some(rust_str(cx, s.into())?)),
        None => Ok(None),
    }
}

pub(super) fn load_js<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    module: Local<'s>,
    filename_v: Local<'s>,
) -> JsResult<Local<'s>> {
    let filename = rust_str(cx, filename_v)?;
    let format: Option<&str> = if filename.ends_with(".cjs") {
        Some("commonjs")
    } else if filename.ends_with(".mjs") {
        Some("module")
    } else if filename.ends_with(".js") {
        match package_type(cx, data, &filename)?.as_deref() {
            Some("module") => Some("module"),
            Some("commonjs") => Some("commonjs"),
            Some("") | None => None,
            // `"none"` or other values -> undefined format (syntax detection)
            Some(_) => None,
        }
    } else if filename.ends_with(".mts") {
        Some("module-typescript")
    } else if filename.ends_with(".cts") {
        Some("commonjs-typescript")
    } else if filename.ends_with(".ts") {
        match package_type(cx, data, &filename)?.as_deref() {
            Some("module") => Some("module-typescript"),
            Some("commonjs") => Some("commonjs-typescript"),
            _ => Some("typescript"),
        }
    } else {
        None
    };
    let format_v: Local<'s> = match format {
        Some(f) => js_str(cx, f)?.into(),
        None => Local::undefined(),
    };
    let (source, loaded_format) = load_source(cx, data, module, &filename, format_v)?;
    let compile_fn = get_prop(cx, module, "_compile")?;
    call_js(cx, compile_fn, module, &[source, filename_v, loaded_format])?;
    Ok(Local::undefined())
}

pub(super) fn load_json<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    module: Local<'s>,
    filename_v: Local<'s>,
) -> JsResult<Local<'s>> {
    let filename = rust_str(cx, filename_v)?;
    let json_fmt = js_str(cx, "json")?;
    let (source, _) = load_source(cx, data, module, &filename, json_fmt.into())?;
    let s = cx.to_string(source)?;
    let flat = cx.flatten(s)?;
    let has_bom = matches!(cx.string_units(flat), JsStr::Utf16([0xFEFF, ..]));
    let trimmed: Local<'s> = if has_bom {
        let len = cx.string_len(s);
        cx.substring(s, 1, len)?.into()
    } else {
        s.into()
    };
    let k = k_of(cx, data)?;
    let parse = keep::json_parse(cx, k)?;
    let parsed = match call_js(cx, parse, Local::undefined(), &[trimmed]) {
        Ok(v) => v,
        Err(t) => {
            let e = cx.catch_exception(t)?;
            if let Some(o) = e.as_object() {
                let old_v = get_prop(cx, o.into(), "message")?;
                let old = rust_str(cx, old_v)?;
                let new_msg = js_str(cx, &format!("{filename}: {old}"))?;
                put_prop(cx, o.into(), "message", new_msg.into())?;
            }
            return Err(cx.throw(e));
        }
    };
    let mod_obj = cx.to_object(module)?;
    set_own_property(cx, mod_obj, "exports", parsed)?;
    Ok(Local::undefined())
}

pub(super) fn load_addon<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    module: Local<'s>,
    filename_v: Local<'s>,
) -> JsResult<Local<'s>> {
    let process = lazy_process(cx, data)?;
    let dlopen = get_prop(cx, process, "dlopen")?;
    let namespaced = path_to_namespaced(cx, data, filename_v)?;
    call_js(cx, dlopen, process, &[module, namespaced])
}

// ---- `emplace` and `imported` -------------------------------------------------------------------

pub(super) fn emplace<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    filename: &str,
) -> JsResult<Local<'s, JsObject>> {
    let module_ctor = data.object(cx, ModuleItem::Module)?;
    let cache = get_prop(cx, module_ctor.into(), "_cache")?;
    let existing = cx.get_v(cache, filename)?;
    if cx.to_boolean(existing) {
        return cx.to_object(existing);
    }
    let filename_js = js_str(cx, filename)?;
    let cjs_mod = cx.construct(module_ctor, &[filename_js.into()], module_ctor)?;
    put_prop(cx, cjs_mod.into(), "filename", filename_js.into())?;
    let mod_path = get_prop(cx, cjs_mod.into(), "path")?;
    let nmp = get_prop(cx, module_ctor.into(), "_nodeModulePaths")?;
    let paths = call_js(cx, nmp, module_ctor.into(), &[mod_path])?;
    put_prop(cx, cjs_mod.into(), "paths", paths)?;
    let k_cached_esm = data.key(cx, ModuleItem::SymIsCachedByEsm)?;
    cx.put(cjs_mod, k_cached_esm, Local::boolean(true))?;
    let cache = get_prop(cx, module_ctor.into(), "_cache")?;
    cx.put(cache, filename, cjs_mod)?;
    Ok(cjs_mod)
}

pub(super) fn imported<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    name: &str,
    filename: &str,
    changed: bool,
) -> JsResult<Option<Local<'s>>> {
    if changed {
        set_flag(cx, data, FLAG_CHANGED_ONCE, true)?;
    }
    let known = hooks::translated(cx, data, name)?;
    if known.is_none() && is_plain_for_import(cx, data, filename)? {
        return Ok(None);
    }
    let filename_owned: String;
    let effective_file = if let Some(ref tr) = known
        && !tr.filename.is_undefined_or_null()
    {
        filename_owned = rust_str(cx, tr.filename)?;
        filename_owned.as_str()
    } else {
        filename
    };
    let module = if let Some(ref tr) = known
        && let Some(m) = tr.module.as_object()
    {
        m
    } else {
        emplace(cx, data, effective_file)?
    };
    let own = fields_of(cx, data, module.into())?;
    let loaded_v = get_prop(cx, module.into(), "loaded")?;
    if !cx.to_boolean(loaded_v) {
        let options = cx.new_object_with_proto(Local::null());
        set_own_property(cx, options, "shouldSkipModuleHooks", Local::boolean(true))?;
        if let Some(ref tr) = known
            && tr.resolved
        {
            let resolved = cx.new_object_with_proto(Local::null());
            let f_js = js_str(cx, effective_file)?;
            set_own_property(cx, resolved, "filename", f_js.into())?;
            set_own_property(cx, resolved, "format", tr.format)?;
            set_own_property(cx, resolved, "url", tr.url)?;
            set_own_property(cx, options, "resolved", resolved.into())?;
            let is_addon = match tr.format.as_string() {
                Some(s) => rust_str(cx, s.into())? == "addon",
                None => false,
            };
            let src = if is_addon { Local::null() } else { tr.source };
            set_own_property(cx, options, "source", src)?;
        } else if (effective_file.ends_with(".ts") || effective_file.ends_with(".cts"))
            && get_prop(cx, own.into(), "source")?.is_undefined_or_null()
        {
            let raw = default_load_impl(cx, data, effective_file, None)?;
            let raw_str = rust_str(cx, raw)?;
            let stripped = cjs::without_types(cx, effective_file, &raw_str)?;
            let s = match stripped {
                Some(text) => js_str(cx, &text)?.into(),
                None => raw,
            };
            put_prop(cx, own.into(), "source", s)?;
        }
        let module_ctor = data.object(cx, ModuleItem::Module)?;
        let load_fn = get_prop(cx, module_ctor.into(), "_load")?;
        let f_js = js_str(cx, effective_file)?;
        let exports = call_js(
            cx,
            load_fn,
            module_ctor.into(),
            &[
                f_js.into(),
                Local::undefined(),
                Local::boolean(false),
                options.into(),
            ],
        )?;
        // Patched Module._load implementations may return exports without updating the
        // ESM-created cache entry. Mirror the returned value into the translator-owned
        // module so the synthetic module namespace observes the loaded exports.
        let now_loaded = get_prop(cx, module.into(), "loaded")?;
        if !cx.to_boolean(now_loaded) {
            put_prop(cx, module.into(), "exports", exports)?;
            put_prop(cx, module.into(), "loaded", Local::boolean(true))?;
        }
        put_prop(cx, own.into(), "exported", exports)?;
    }
    let exported = get_prop(cx, own.into(), "exported")?;
    let result = if !exported.is_undefined() {
        exported
    } else {
        get_prop(cx, module.into(), "exports")?
    };
    put_prop(cx, own.into(), "exported", Local::undefined())?;
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::{
        has_encoded_sep, has_node_modules_segment, has_trailing_slash, parse_exports_request,
    };

    #[test]
    fn exports_pattern_matches_node_regex() {
        assert_eq!(parse_exports_request("pkg"), Some(("pkg", "")));
        assert_eq!(parse_exports_request("pkg/a/b"), Some(("pkg", "/a/b")));
        assert_eq!(
            parse_exports_request("@scope/pkg"),
            Some(("@scope/pkg", ""))
        );
        assert_eq!(
            parse_exports_request("@scope/pkg/sub"),
            Some(("@scope/pkg", "/sub"))
        );
        assert_eq!(parse_exports_request(""), None);
        assert_eq!(parse_exports_request("./a"), None);
        assert_eq!(parse_exports_request("../a"), None);
        assert_eq!(parse_exports_request(".hidden"), None);
        assert_eq!(parse_exports_request("/abs"), None);
        assert_eq!(parse_exports_request("@scope"), Some(("@scope", "")));
        assert_eq!(parse_exports_request("@/pkg"), Some(("@", "/pkg")));
        assert_eq!(
            parse_exports_request("@scope/.pkg"),
            Some(("@scope", "/.pkg"))
        );
        assert_eq!(parse_exports_request("@a/b%c"), Some(("@a", "/b%c")));
        assert_eq!(parse_exports_request("pkg%2f/a"), None);
        assert_eq!(parse_exports_request("pkg\\a"), None);
        assert_eq!(parse_exports_request("pkg/a\nb"), None);
    }

    #[test]
    fn plain_scanners_match_regex_cases() {
        assert!(has_encoded_sep("file:///a%2Fb"));
        assert!(has_encoded_sep("file:///a%2fb"));
        assert!(has_encoded_sep("file:///a%5Cb"));
        assert!(has_encoded_sep("file:///a%5cb"));
        assert!(!has_encoded_sep("file:///a%20b"));
        assert!(!has_encoded_sep("file:///a%2"));

        assert!(has_node_modules_segment("/a/node_modules/b.ts"));
        assert!(has_node_modules_segment(r"C:\a\node_modules\b.ts"));
        assert!(has_node_modules_segment(r"/a/node_modules\b.ts"));
        assert!(!has_node_modules_segment("/a/my_node_modules/b.ts"));
        assert!(!has_node_modules_segment("/a/node_modules_x/b.ts"));
        assert!(!has_node_modules_segment("node_modules/b.ts"));

        assert!(has_trailing_slash("a/"));
        assert!(has_trailing_slash("."));
        assert!(has_trailing_slash(".."));
        assert!(has_trailing_slash("a/."));
        assert!(has_trailing_slash("a/.."));
        assert!(!has_trailing_slash("a/b."));
        assert!(!has_trailing_slash("a/b.."));
        assert!(!has_trailing_slash(""));
    }
}

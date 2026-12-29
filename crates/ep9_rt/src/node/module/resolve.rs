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

//! Port of Node.js `lib/internal/modules/esm/resolve.js` (`exports` and `imports`) and
//! `lib/internal/modules/package_json_reader.js` (v24.22.1) in Rust, replacing
//! `node/lib/module_resolve.js`.

use ep9_vm::{Args, Cx, ErrorKind, IntrinsicId, JsObject, JsResult, Local, ObjectClass};

use super::{
    ModuleItem, emit_warning, is_non_callable_object, is_url_like, k_of, lazy_process,
    path_dirname, path_is_absolute, path_join, stat_path, throw_invalid_module_specifier,
};
use super::{call_js, get_prop, js_str, rust_str, set_own_property};
use crate::keep;
use crate::module::custom;
use crate::node::buffer::check::old_kind;
use crate::node::crypto::data::Data;
use crate::node::errors::{self, Code, Text, validate};
use crate::node::{self};

// ---- lazy caches in `ModuleData` ----------------------------------------------------------------

fn kept_map<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    item: ModuleItem,
) -> JsResult<Local<'s, JsObject>> {
    if let Some(m) = data.item(cx, item).as_object() {
        return Ok(m);
    }
    let proto = cx.intrinsic(IntrinsicId::MapPrototype);
    let m = cx.new_collection(proto, ObjectClass::Map);
    data.put(cx, item, m)?;
    Ok(m)
}

fn kept_set<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    item: ModuleItem,
) -> JsResult<Local<'s, JsObject>> {
    if let Some(s) = data.item(cx, item).as_object() {
        return Ok(s);
    }
    let proto = cx.intrinsic(IntrinsicId::SetPrototype);
    let s = cx.new_collection(proto, ObjectClass::Set);
    data.put(cx, item, s)?;
    Ok(s)
}

fn resolve_import_call<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    specifier: &str,
    parent_url: &str,
    conditions: Option<Local<'s>>,
) -> JsResult<Local<'s>> {
    let f = if let Some(existing) = data.item(cx, ModuleItem::ResolveImportFn).as_object() {
        existing.into()
    } else {
        let host = custom::HOST
            .iter()
            .find(|(name, _, _)| *name == "resolveImport")
            .map(|(_, len, f)| (*len, *f));
        let Some((len, func)) = host else {
            return Err(cx.throw_type_error("ep9_rt: resolveImport not found"));
        };
        let k = k_of(cx, data)?;
        let closure: Local<'s> = cx.new_builtin_closure(func, "resolveImport", len, k).into();
        data.put(cx, ModuleItem::ResolveImportFn, closure)?;
        closure
    };
    let spec_js = js_str(cx, specifier)?;
    let parent_js = js_str(cx, parent_url)?;
    let res = if let Some(conds) = conditions {
        call_js(
            cx,
            f,
            Local::undefined(),
            &[spec_js.into(), parent_js.into(), conds],
        )?
    } else {
        call_js(
            cx,
            f,
            Local::undefined(),
            &[spec_js.into(), parent_js.into()],
        )?
    };
    super::get_idx(cx, res, 0)
}

// ---- URL helpers via `node:url` -----------------------------------------------------------------

fn url_ctor<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s>> {
    let k = k_of(cx, data)?;
    let url_mod = node::get(cx, k, "node:url")?;
    get_prop(cx, url_mod, "URL")
}

pub(super) fn path_to_file_url_obj<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    path: &str,
) -> JsResult<Local<'s, JsObject>> {
    let k = k_of(cx, data)?;
    let url_mod = node::get(cx, k, "node:url")?;
    let f = get_prop(cx, url_mod, "pathToFileURL")?;
    let arg = js_str(cx, path)?;
    let out = call_js(cx, f, Local::undefined(), &[arg.into()])?;
    cx.to_object(out)
}

fn file_url_to_path_str<'s>(cx: &mut Cx<'s>, data: Data<'s>, url: Local<'s>) -> JsResult<String> {
    let k = k_of(cx, data)?;
    let url_mod = node::get(cx, k, "node:url")?;
    let f = get_prop(cx, url_mod, "fileURLToPath")?;
    let out = call_js(cx, f, Local::undefined(), &[url])?;
    rust_str(cx, out)
}

fn new_url<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    input: Local<'s>,
    base: Option<Local<'s>>,
) -> JsResult<Local<'s, JsObject>> {
    let ctor = url_ctor(cx, data)?;
    match base {
        Some(b) => cx.construct(ctor, &[input, b], ctor),
        None => cx.construct(ctor, &[input], ctor),
    }
}

fn url_can_parse<'s>(cx: &mut Cx<'s>, data: Data<'s>, input: &str) -> JsResult<bool> {
    let ctor = url_ctor(cx, data)?;
    let can_parse = get_prop(cx, ctor, "canParse")?;
    let arg = js_str(cx, input)?;
    let out = call_js(cx, can_parse, ctor, &[arg.into()])?;
    Ok(cx.to_boolean(out))
}

// ---- `package_json_reader.js` -------------------------------------------------------------------

fn parse_package<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    json_path: &str,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let packages = kept_map(cx, data, ModuleItem::Packages)?;
    let key = js_str(cx, json_path)?;
    if let Some(known) = cx.collection_get(packages, ObjectClass::Map, key)?
        && let Some(obj) = known.as_object()
    {
        return Ok(Some(obj));
    }
    let Ok(bytes) = std::fs::read(json_path) else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&bytes);
    let k = k_of(cx, data)?;
    let parse_fn = keep::json_parse(cx, k)?;
    let text_js = js_str(cx, &text)?;
    let json = match call_js(cx, parse_fn, Local::undefined(), &[text_js.into()]) {
        Ok(v) => v,
        Err(t) => {
            cx.catch_exception(t)?;
            Local::undefined()
        }
    };
    let valid_obj = json.is_object() && !cx.is_array_or_throw(json)?;
    if !valid_obj {
        // Plain Error (node's C++ part: its stack does not name `[ERR_INVALID_PACKAGE_CONFIG]`).
        let mut msg = String::with_capacity(24 + json_path.len());
        msg.push_str("Invalid package config ");
        msg.push_str(json_path);
        msg.push('.');
        return Err(errors::throw_code(
            cx,
            ErrorKind::Error,
            &msg,
            "ERR_INVALID_PACKAGE_CONFIG",
        ));
    }
    let Some(json_obj) = json.as_object() else {
        return Ok(None);
    };
    let pkg_data = cx.new_object_with_proto(Local::null());
    let name = get_prop(cx, json_obj.into(), "name")?;
    if name.is_string() {
        set_own_property(cx, pkg_data, "name", name)?;
    }
    let main = get_prop(cx, json_obj.into(), "main")?;
    if main.is_string() {
        set_own_property(cx, pkg_data, "main", main)?;
    }
    let ty = get_prop(cx, json_obj.into(), "type")?;
    let ty_val = if let Some(ts) = ty.as_string() {
        let s = rust_str(cx, ts.into())?;
        if s == "module" || s == "commonjs" {
            ty
        } else {
            js_str(cx, "none")?.into()
        }
    } else {
        js_str(cx, "none")?.into()
    };
    set_own_property(cx, pkg_data, "type", ty_val)?;
    let exports = get_prop(cx, json_obj.into(), "exports")?;
    if !exports.is_undefined() && (exports.is_null() || exports.is_object() || exports.is_string())
    {
        let v = if exports.is_null() {
            Local::undefined()
        } else {
            exports
        };
        set_own_property(cx, pkg_data, "exports", v)?;
    }
    let imports = get_prop(cx, json_obj.into(), "imports")?;
    if imports.is_object() {
        set_own_property(cx, pkg_data, "imports", imports)?;
    }

    let known = cx.new_object();
    set_own_property(cx, known, "data", pkg_data.into())?;
    set_own_property(cx, known, "exists", Local::boolean(true))?;
    set_own_property(cx, known, "path", key.into())?;
    cx.collection_set(packages, ObjectClass::Map, key, known)?;
    Ok(Some(known))
}

fn copy_pkg_data<'s>(
    cx: &mut Cx<'s>,
    dst: Local<'s, JsObject>,
    pkg_data: Local<'s, JsObject>,
) -> JsResult<()> {
    for field in ["name", "main", "type", "exports", "imports"] {
        if cx.has_own_property(pkg_data, field)? {
            let v = cx.get(pkg_data, field)?;
            cx.create_data_property_or_throw(dst, field, v)?;
        }
    }
    Ok(())
}

pub(super) fn read_package<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    json_path: &str,
) -> JsResult<Local<'s, JsObject>> {
    let out = cx.new_object_with_proto(Local::null());
    if let Some(known) = parse_package(cx, data, json_path)? {
        if let Some(pkg_data) = get_prop(cx, known.into(), "data")?.as_object() {
            copy_pkg_data(cx, out, pkg_data)?;
        }
        set_own_property(cx, out, "exists", Local::boolean(true))?;
        let p = get_prop(cx, known.into(), "path")?;
        set_own_property(cx, out, "pjsonPath", p)?;
        return Ok(out);
    }
    let none = js_str(cx, "none")?;
    let p = js_str(cx, json_path)?;
    set_own_property(cx, out, "type", none.into())?;
    set_own_property(cx, out, "exists", Local::boolean(false))?;
    set_own_property(cx, out, "pjsonPath", p.into())?;
    Ok(out)
}

pub(super) fn get_nearest_parent_package_json<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    check_path: &str,
) -> JsResult<Local<'s, JsObject>> {
    let start = if let Some(s) = check_path.strip_suffix('/').or_else(|| {
        if cfg!(windows) {
            check_path.strip_suffix('\\')
        } else {
            None
        }
    }) {
        s.to_owned()
    } else {
        path_dirname(cx, data, check_path)?
    };
    let nearest = kept_map(cx, data, ModuleItem::Nearest)?;
    let start_key = js_str(cx, &start)?;
    let found = if let Some(cached) = cx.collection_get(nearest, ObjectClass::Map, start_key)? {
        cached
    } else {
        let mut dir = start;
        let mut result = Local::undefined();
        while result.is_undefined() {
            cx.poll_interrupt()?;
            let candidate = path_join(cx, data, &[&dir, "package.json"])?;
            if let Some(parsed) = parse_package(cx, data, &candidate)? {
                result = parsed.into();
                break;
            }
            let up = path_dirname(cx, data, &dir)?;
            if up == dir {
                result = Local::null();
                break;
            }
            dir = up;
        }
        cx.collection_set(nearest, ObjectClass::Map, start_key, result)?;
        result
    };
    if let Some(obj) = found.as_object() {
        return Ok(obj);
    }
    let empty_data = cx.new_object_with_proto(Local::null());
    let none = js_str(cx, "none")?;
    set_own_property(cx, empty_data, "type", none.into())?;
    let fallback = cx.new_object();
    set_own_property(cx, fallback, "data", empty_data.into())?;
    set_own_property(cx, fallback, "exists", Local::boolean(false))?;
    let p = js_str(cx, check_path)?;
    set_own_property(cx, fallback, "path", p.into())?;
    Ok(fallback)
}

pub(super) fn get_package_scope_config<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    resolved: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let dot_pkg = js_str(cx, "./package.json")?;
    let dotdot_pkg = js_str(cx, "../package.json")?;
    let mut pkg_url = new_url(cx, data, dot_pkg.into(), Some(resolved))?;
    loop {
        cx.poll_interrupt()?;
        let pathname_v = get_prop(cx, pkg_url.into(), "pathname")?;
        let pathname = rust_str(cx, pathname_v)?;
        if pathname.ends_with("node_modules/package.json") {
            break;
        }
        let file_path = file_url_to_path_str(cx, data, pkg_url.into())?;
        if let Some(known) = parse_package(cx, data, &file_path)? {
            let out = cx.new_object_with_proto(Local::null());
            if let Some(pkg_data) = get_prop(cx, known.into(), "data")?.as_object() {
                copy_pkg_data(cx, out, pkg_data)?;
            }
            set_own_property(cx, out, "exists", Local::boolean(true))?;
            let p = get_prop(cx, known.into(), "path")?;
            set_own_property(cx, out, "pjsonPath", p)?;
            return Ok(out);
        }
        let next_url = new_url(cx, data, dotdot_pkg.into(), Some(pkg_url.into()))?;
        let next_pathname_v = get_prop(cx, next_url.into(), "pathname")?;
        let next_pathname = rust_str(cx, next_pathname_v)?;
        pkg_url = next_url;
        if next_pathname == pathname {
            break;
        }
    }
    let out = cx.new_object_with_proto(Local::null());
    let p = file_url_to_path_str(cx, data, pkg_url.into())?;
    let p_js = js_str(cx, &p)?;
    let none = js_str(cx, "none")?;
    set_own_property(cx, out, "pjsonPath", p_js.into())?;
    set_own_property(cx, out, "exists", Local::boolean(false))?;
    set_own_property(cx, out, "type", none.into())?;
    Ok(out)
}

fn parse_package_name<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    specifier: &str,
    base: Local<'s>,
) -> JsResult<(String, bool)> {
    let mut sep = specifier.find('/');
    let mut valid = true;
    let mut is_scoped = false;
    if specifier.starts_with('@') {
        is_scoped = true;
        if let Some(idx) = sep {
            sep = specifier
                .get(idx + 1..)
                .and_then(|r| r.find('/'))
                .map(|r| idx + 1 + r);
        } else {
            valid = false;
        }
    }
    let pkg_name = match sep {
        Some(idx) => specifier.get(..idx).unwrap_or(specifier),
        None => specifier,
    };
    if pkg_name.starts_with('.') || pkg_name.contains(['%', '\\']) {
        valid = false;
    }
    if !valid {
        let base_path = file_url_to_path_str(cx, data, base)?;
        return Err(throw_invalid_module_specifier(
            cx,
            specifier,
            "is not a valid package name",
            Some(&base_path),
        ));
    }
    Ok((pkg_name.to_owned(), is_scoped))
}

fn get_package_json_path<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    specifier: &str,
    base: Local<'s>,
) -> JsResult<String> {
    let (pkg_name, is_scoped) = parse_package_name(cx, data, specifier, base)?;
    let pkg_cfg = get_package_scope_config(cx, data, base)?;
    let exists_v = get_prop(cx, pkg_cfg.into(), "exists")?;
    let exists = cx.to_boolean(exists_v);
    let has_exports = !get_prop(cx, pkg_cfg.into(), "exports")?.is_undefined_or_null();
    let cfg_name = get_prop(cx, pkg_cfg.into(), "name")?;
    let name_matches = match cfg_name.as_string() {
        Some(s) => rust_str(cx, s.into())? == pkg_name,
        None => false,
    };
    if exists && has_exports && name_matches {
        let pjson_v = get_prop(cx, pkg_cfg.into(), "pjsonPath")?;
        return rust_str(cx, pjson_v);
    }

    let first_rel = js_str(cx, &format!("./node_modules/{pkg_name}/package.json"))?;
    let mut pkg_url = new_url(cx, data, first_rel.into(), Some(base))?;
    let mut pkg_path = file_url_to_path_str(cx, data, pkg_url.into())?;
    let up_rel = js_str(
        cx,
        &format!(
            "{}../../../node_modules/{pkg_name}/package.json",
            if is_scoped { "../" } else { "" }
        ),
    )?;
    loop {
        cx.poll_interrupt()?;
        let dir_path = pkg_path
            .strip_suffix("/package.json")
            .or_else(|| pkg_path.strip_suffix("\\package.json"))
            .unwrap_or("");
        if stat_path(dir_path) == 1 {
            return Ok(pkg_path);
        }
        let last_len = pkg_path.len();
        pkg_url = new_url(cx, data, up_rel.into(), Some(pkg_url.into()))?;
        pkg_path = file_url_to_path_str(cx, data, pkg_url.into())?;
        if pkg_path.len() == last_len {
            break;
        }
    }

    let base_path = file_url_to_path_str(cx, data, base)?;
    let mut text = Text::new();
    text.push("Cannot find package '");
    text.push(&pkg_name);
    text.push("' imported from ");
    text.push(&base_path);
    Err(errors::throw(cx, Code::ModuleNotFound, text))
}

old_kind! {
    find_package_json => find_package_json_steps;
}

fn find_package_json_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    if args.is_empty() {
        let msg = js_str(cx, "The \"specifier\" argument must be specified")?;
        let e = errors::new_error(cx, Code::MissingArgs, msg)?;
        return Err(cx.throw(e));
    }
    let spec_v = args.get(0);
    let specifier = match cx.to_string(spec_v) {
        Ok(s) => rust_str(cx, s.into())?,
        Err(t) => {
            cx.catch_exception(t)?;
            validate::string(cx, spec_v, "specifier".into())?;
            String::new()
        }
    };
    let base_v = if args.get(1).is_undefined() {
        js_str(cx, "data:")?.into()
    } else {
        args.get(1)
    };
    let parent_url: Local<'s> = if is_url_like(cx, base_v)? {
        base_v
    } else {
        validate::string(cx, base_v, "base".into())?;
        let base_str = rust_str(cx, base_v)?;
        if path_is_absolute(cx, data, &base_str)? {
            path_to_file_url_obj(cx, data, &base_str)?.into()
        } else {
            new_url(cx, data, base_v, None)?.into()
        }
    };

    if !specifier.is_empty()
        && !specifier.starts_with('.')
        && !specifier.starts_with('/')
        && !url_can_parse(cx, data, &specifier)?
    {
        let p = get_package_json_path(cx, data, &specifier, parent_url)?;
        return Ok(js_str(cx, &p)?.into());
    }

    let parent_str = rust_str(cx, parent_url)?;
    let resolved_target = match resolve_import_call(cx, data, &specifier, &parent_str, None) {
        Ok(v) => v,
        Err(t) => {
            let e = cx.catch_exception(t)?;
            if super::load::error_code_is(cx, e, "ERR_UNSUPPORTED_DIR_IMPORT")? {
                get_prop(cx, e, "url")?
            } else {
                return Err(cx.throw(e));
            }
        }
    };
    let target_path = file_url_to_path_str(cx, data, resolved_target)?;
    let nearest = get_nearest_parent_package_json(cx, data, &target_path)?;
    get_prop(cx, nearest.into(), "path")
}

// ---- `esm/resolve.js`: plain scanners (no regex) ------------------------------------------------

/// Plain scanner for `/[/\\][/\\]/`.
pub(super) fn has_double_slash(s: &str) -> bool {
    let b = s.as_bytes();
    for i in 0..b.len().saturating_sub(1) {
        if matches!(b.get(i), Some(b'/' | b'\\')) && matches!(b.get(i + 1), Some(b'/' | b'\\')) {
            return true;
        }
    }
    false
}

/// Decodes a single segment where each byte of `want` (all lowercase ASCII) can appear either as
/// literal ASCII (case-insensitive) or as `%XX` (case-insensitive hex for lowercase or uppercase
/// `want`).
fn matches_encoded_ascii(seg: &[u8], want: &[u8]) -> bool {
    let mut i = 0usize;
    for &expected in want {
        let Some(&b) = seg.get(i) else {
            return false;
        };
        if b == b'%' {
            let (Some(&h), Some(&l)) = (seg.get(i + 1), seg.get(i + 2)) else {
                return false;
            };
            let (Some(hi), Some(lo)) = (hex_val(h), hex_val(l)) else {
                return false;
            };
            let decoded = (hi << 4) | lo;
            if decoded.to_ascii_lowercase() != expected {
                return false;
            }
            i += 3;
        } else if b.to_ascii_lowercase() == expected {
            i += 1;
        } else {
            return false;
        }
    }
    i == seg.len()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn is_dot_or_node_modules(seg: &[u8]) -> bool {
    matches_encoded_ascii(seg, b".")
        || matches_encoded_ascii(seg, b"..")
        || matches_encoded_ascii(seg, b"node_modules")
}

/// Plain scanner equivalent to Node's `deprecatedInvalidSegmentRegEx`: any `/`- or `\`-delimited
/// segment matching `.`, `..`, or `node_modules` (case-insensitive, with optional `%XX` per char).
pub(super) fn has_deprecated_invalid_segment(s: &str) -> bool {
    s.as_bytes()
        .split(|&b| b == b'/' || b == b'\\')
        .any(is_dot_or_node_modules)
}

/// Plain scanner equivalent to Node's `invalidSegmentRegEx`: empty segment OR deprecated invalid
/// segment.
pub(super) fn has_invalid_segment(s: &str) -> bool {
    s.as_bytes()
        .split(|&b| b == b'/' || b == b'\\')
        .any(|seg| seg.is_empty() || is_dot_or_node_modules(seg))
}

/// Node's `isArrayIndex(key)`: canonical unsigned 32-bit array index `< 0xFFFF_FFFF`.
pub(super) fn is_array_index(key: &str) -> bool {
    let Ok(n) = key.parse::<u32>() else {
        return false;
    };
    n < u32::MAX && n.to_string() == key
}

/// Node's `patternKeyCompare(a, b)`.
pub(super) fn pattern_key_compare(a: &str, b: &str) -> i32 {
    let a_idx = a.as_bytes().iter().position(|&c| c == b'*');
    let b_idx = b.as_bytes().iter().position(|&c| c == b'*');
    let base_a = a_idx.map_or(a.len(), |i| i + 1);
    let base_b = b_idx.map_or(b.len(), |i| i + 1);
    if base_a > base_b {
        return -1;
    }
    if base_b > base_a {
        return 1;
    }
    if a_idx.is_none() {
        return 1;
    }
    if b_idx.is_none() {
        return -1;
    }
    if a.len() > b.len() {
        return -1;
    }
    if b.len() > a.len() {
        return 1;
    }
    0
}

// ---- `esm/resolve.js` errors & warnings ---------------------------------------------------------

fn concat2(a: &str, b: &str) -> String {
    let mut s = String::with_capacity(a.len() + b.len());
    s.push_str(a);
    s.push_str(b);
    s
}

#[cold]
#[inline(never)]
fn pkg_dir_path<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    pjson_url: Local<'s, JsObject>,
) -> JsResult<String> {
    let dot = js_str(cx, ".")?;
    let pkg_dir_url = new_url(cx, data, dot.into(), Some(pjson_url.into()))?;
    file_url_to_path_str(cx, data, pkg_dir_url.into())
}

fn push_imported_from(text: &mut Text, base: Option<&str>) {
    if let Some(b) = base.filter(|b| !b.is_empty()) {
        text.push(" imported from ");
        text.push(b);
    }
}

#[cold]
#[inline(never)]
fn throw_invalid_package_config(
    cx: &mut Cx<'_>,
    path: &str,
    base: Option<&str>,
    message: Option<&str>,
) -> ep9_vm::Throw {
    let mut text = Text::new();
    text.push("Invalid package config ");
    text.push(path);
    if let Some(b) = base.filter(|b| !b.is_empty()) {
        text.push(" while importing ");
        text.push(b);
    }
    if let Some(m) = message.filter(|m| !m.is_empty()) {
        text.push(". ");
        text.push(m);
    }
    errors::throw(cx, Code::InvalidPackageConfig, text)
}

#[cold]
#[inline(never)]
fn json_quote_str<'s>(cx: &mut Cx<'s>, s: &str) -> JsResult<String> {
    let js = js_str(cx, s)?;
    let flat = cx.flatten(js)?;
    let mut out = cx.json_text_begin();
    cx.json_quote_into(flat, &mut out);
    let quoted = cx.json_text_end(out)?;
    rust_str(cx, quoted.into())
}

#[cold]
#[inline(never)]
fn json_stringify_value<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    let g = cx.global();
    let json = get_prop(cx, g.into(), "JSON")?;
    let stringify = get_prop(cx, json, "stringify")?;
    let empty = js_str(cx, "")?;
    let out = call_js(cx, stringify, json, &[v, Local::null(), empty.into()])?;
    rust_str(cx, out)
}

#[cold]
#[inline(never)]
fn throw_invalid_package_target<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    subpath: &str,
    target: Local<'s>,
    pjson_url: Local<'s, JsObject>,
    internal: bool,
    base: Option<Local<'s, JsObject>>,
) -> ep9_vm::Throw {
    let build = (|| -> JsResult<ep9_vm::Throw> {
        let target_str = if is_non_callable_object(target) {
            json_stringify_value(cx, target)?
        } else {
            rust_str(cx, target)?
        };
        let pkg_path = pkg_dir_path(cx, data, pjson_url)?;
        let base_str = match base {
            Some(b) => Some(file_url_to_path_str(cx, data, b.into())?),
            None => None,
        };
        let quoted_target = json_quote_str(cx, &target_str)?;
        let rel_err = !internal && !target_str.is_empty() && !target_str.starts_with("./");
        let mut text = Text::new();
        if subpath == "." {
            text.push_all([
                "Invalid \"exports\" main target ",
                &quoted_target,
                " defined in the package config ",
                &pkg_path,
                "package.json",
            ]);
        } else {
            let field = if internal { "imports" } else { "exports" };
            text.push_all([
                "Invalid \"",
                field,
                "\" target ",
                &quoted_target,
                " defined for '",
                subpath,
                "' in the package config ",
                &pkg_path,
                "package.json",
            ]);
        }
        push_imported_from(&mut text, base_str.as_deref());
        if rel_err {
            text.push("; targets must start with \"./\"");
        }
        Ok(errors::throw(cx, Code::InvalidPackageTarget, text))
    })();
    match build {
        Ok(t) | Err(t) => t,
    }
}

#[cold]
#[inline(never)]
fn throw_exports_not_found<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    subpath: &str,
    pjson_url: Local<'s, JsObject>,
    base: Option<Local<'s, JsObject>>,
) -> ep9_vm::Throw {
    let build = (|| -> JsResult<ep9_vm::Throw> {
        let pkg_path = pkg_dir_path(cx, data, pjson_url)?;
        let base_str = match base {
            Some(b) => Some(file_url_to_path_str(cx, data, b.into())?),
            None => None,
        };
        let mut text = Text::new();
        if subpath == "." {
            text.push_all(["No \"exports\" main defined in ", &pkg_path, "package.json"]);
        } else {
            text.push_all([
                "Package subpath '",
                subpath,
                "' is not defined by \"exports\" in ",
                &pkg_path,
                "package.json",
            ]);
        }
        push_imported_from(&mut text, base_str.as_deref());
        Ok(errors::throw(cx, Code::PackagePathNotExported, text))
    })();
    match build {
        Ok(t) | Err(t) => t,
    }
}

#[cold]
#[inline(never)]
fn throw_import_not_defined<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    specifier: &str,
    pjson_url: Option<Local<'s, JsObject>>,
    base: Local<'s, JsObject>,
) -> ep9_vm::Throw {
    let build = (|| -> JsResult<ep9_vm::Throw> {
        let pkg_path = match pjson_url {
            Some(u) => Some(pkg_dir_path(cx, data, u)?),
            None => None,
        };
        let base_str = file_url_to_path_str(cx, data, base.into())?;
        let mut text = Text::new();
        text.push_all([
            "Package import specifier \"",
            specifier,
            "\" is not defined",
        ]);
        if let Some(p) = pkg_path.as_deref().filter(|p| !p.is_empty()) {
            text.push_all([" in package ", p, "package.json"]);
        }
        text.push_all([" imported from ", &base_str]);
        Ok(errors::throw(cx, Code::PackageImportNotDefined, text))
    })();
    match build {
        Ok(t) | Err(t) => t,
    }
}

#[cold]
#[inline(never)]
fn throw_invalid_subpath<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    request: &str,
    matched: &str,
    pjson_url: Local<'s, JsObject>,
    internal: bool,
    base: Option<Local<'s, JsObject>>,
) -> ep9_vm::Throw {
    let build = (|| -> JsResult<ep9_vm::Throw> {
        let pjson_path = file_url_to_path_str(cx, data, pjson_url.into())?;
        let field = if internal { "imports" } else { "exports" };
        let mut reason = String::with_capacity(64 + matched.len() + pjson_path.len());
        reason.push_str("request is not a valid match in pattern \"");
        reason.push_str(matched);
        reason.push_str("\" for the \"");
        reason.push_str(field);
        reason.push_str("\" resolution of ");
        reason.push_str(&pjson_path);
        let base_str = match base {
            Some(b) => Some(file_url_to_path_str(cx, data, b.into())?),
            None => None,
        };
        Ok(throw_invalid_module_specifier(
            cx,
            request,
            &reason,
            base_str.as_deref(),
        ))
    })();
    match build {
        Ok(t) | Err(t) => t,
    }
}

fn process_no_deprecation<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<bool> {
    let process = lazy_process(cx, data)?;
    let no_dep = get_prop(cx, process, "noDeprecation")?;
    Ok(cx.to_boolean(no_dep))
}

#[cold]
#[inline(never)]
fn emit_trailing_slash_pattern_deprecation<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    matched: &str,
    pjson_url: Local<'s, JsObject>,
    base: Option<Local<'s, JsObject>>,
) -> JsResult<()> {
    if process_no_deprecation(cx, data)? {
        return Ok(());
    }
    let pjson_path = file_url_to_path_str(cx, data, pjson_url.into())?;
    let mut key_str = String::with_capacity(pjson_path.len() + 1 + matched.len());
    key_str.push_str(&pjson_path);
    key_str.push('|');
    key_str.push_str(matched);
    let set = kept_set(cx, data, ModuleItem::EmittedWarnings)?;
    let key = js_str(cx, &key_str)?;
    if cx.collection_has(set, ObjectClass::Set, key)? {
        return Ok(());
    }
    cx.collection_set(set, ObjectClass::Set, key, Local::undefined())?;
    let mut msg = String::with_capacity(160 + matched.len() + pjson_path.len());
    msg.push_str("Use of deprecated trailing slash pattern mapping \"");
    msg.push_str(matched);
    msg.push_str("\" in the \"exports\" field module resolution of the package at ");
    msg.push_str(&pjson_path);
    if let Some(b) = base {
        let base_path = file_url_to_path_str(cx, data, b.into())?;
        msg.push_str(" imported from ");
        msg.push_str(&base_path);
    }
    msg.push_str(". Mapping specifiers ending in \"/\" is no longer supported.");
    emit_warning(cx, data, &msg, "DeprecationWarning", Some("DEP0155"))
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn emit_invalid_segment_deprecation<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    target: &str,
    request: &str,
    matched: &str,
    pjson_url: Local<'s, JsObject>,
    internal: bool,
    base: Option<Local<'s, JsObject>>,
    is_target: bool,
) -> JsResult<()> {
    if process_no_deprecation(cx, data)? {
        return Ok(());
    }
    let pjson_path = file_url_to_path_str(cx, data, pjson_url.into())?;
    let double = has_double_slash(if is_target { target } else { request });
    let kind = if double {
        "double slash"
    } else {
        "leading or trailing slash matching"
    };
    let field = if internal { "imports" } else { "exports" };
    let mut msg = String::with_capacity(
        160 + target.len() + request.len() + matched.len() + pjson_path.len(),
    );
    msg.push_str("Use of deprecated ");
    msg.push_str(kind);
    msg.push_str(" resolving \"");
    msg.push_str(target);
    msg.push_str("\" for module request \"");
    msg.push_str(request);
    msg.push_str("\" ");
    if request != matched {
        msg.push_str("matched to \"");
        msg.push_str(matched);
        msg.push_str("\" ");
    }
    msg.push_str("in the \"");
    msg.push_str(field);
    msg.push_str("\" field module resolution of the package at ");
    msg.push_str(&pjson_path);
    if let Some(b) = base {
        let base_path = file_url_to_path_str(cx, data, b.into())?;
        msg.push_str(" imported from ");
        msg.push_str(&base_path);
    }
    msg.push('.');
    emit_warning(cx, data, &msg, "DeprecationWarning", Some("DEP0166"))
}

// ---- `exports` / `imports` resolution -----------------------------------------------------------

fn own_string_keys<'s>(cx: &mut Cx<'s>, obj: Local<'s, JsObject>) -> JsResult<Vec<String>> {
    let keys = cx.own_property_keys(obj)?;
    let len = cx.array_length(keys).unwrap_or(0);
    let mut out: Vec<String> = Vec::<String>::with_capacity((len as usize).min(64));
    for i in 0..len {
        cx.poll_interrupt()?;
        let k = cx.get_index(keys, i)?;
        if let Some(s) = k.as_string() {
            out.push(rust_str(cx, s.into())?);
        }
    }
    Ok(out)
}

fn conditions_has<'s>(cx: &mut Cx<'s>, conditions: Local<'s>, key: &str) -> JsResult<bool> {
    let has_fn = get_prop(cx, conditions, "has")?;
    let key_js = js_str(cx, key)?;
    let out = call_js(cx, has_fn, conditions, &[key_js.into()])?;
    Ok(cx.to_boolean(out))
}

fn conditions_to_array<'s>(cx: &mut Cx<'s>, conditions: Local<'s>) -> JsResult<Local<'s>> {
    let mut iter = cx.get_iterator(conditions)?;
    let out = cx.new_array();
    let mut idx = 0u64;
    while let Some(v) = cx.iterator_step_value(&mut iter)? {
        cx.poll_interrupt()?;
        cx.create_data_property_index_or_throw(out, idx, v)?;
        idx += 1;
    }
    Ok(out.into())
}

/// Expands `*` in `template` to `subpath` (either all occurrences or only the first), checking
/// the resulting UTF-16 length against `MAX_STRING` before allocating so hostile wildcard targets
/// throw a catchable `RangeError`.
#[inline(never)]
fn replace_star_checked(
    cx: &mut Cx<'_>,
    template: &str,
    subpath: &str,
    first_only: bool,
) -> JsResult<String> {
    let mut stars = 0usize;
    for &b in template.as_bytes() {
        if b == b'*' {
            stars += 1;
            if first_only {
                break;
            }
        }
    }
    if stars == 0 {
        return Ok(template.to_owned());
    }
    let base_u16 = template.encode_utf16().count();
    let sub_u16 = subpath.encode_utf16().count();
    let total = stars
        .checked_mul(sub_u16)
        .and_then(|n| (base_u16 - stars).checked_add(n));
    if total.is_none_or(|n| n > crate::node::buffer::MAX_STRING) {
        return Err(cx.throw_range_error("Invalid string length"));
    }
    let cap = (template.len() - stars).saturating_add(stars.saturating_mul(subpath.len()));
    let mut out = String::with_capacity(cap);
    let mut start = 0usize;
    for (i, &b) in template.as_bytes().iter().enumerate() {
        if b == b'*' {
            if let Some(chunk) = template.get(start..i) {
                out.push_str(chunk);
            }
            out.push_str(subpath);
            start = i + 1;
            if first_only {
                break;
            }
        }
    }
    if let Some(tail) = template.get(start..) {
        out.push_str(tail);
    }
    Ok(out)
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn resolve_package_target_string<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    target: &str,
    target_v: Local<'s>,
    subpath: &str,
    matched: &str,
    pjson_url: Local<'s, JsObject>,
    base: Option<Local<'s, JsObject>>,
    pattern: bool,
    internal: bool,
    is_path_map: bool,
    conditions: Local<'s>,
) -> JsResult<Local<'s>> {
    if !subpath.is_empty() && !pattern && !target.ends_with('/') {
        return Err(throw_invalid_package_target(
            cx, data, matched, target_v, pjson_url, internal, base,
        ));
    }

    if !target.starts_with("./") {
        if internal
            && !target.starts_with('/')
            && !target.starts_with("../")
            && !url_can_parse(cx, data, target)?
        {
            let export_target = if pattern {
                replace_star_checked(cx, target, subpath, false)?
            } else {
                concat2(target, subpath)
            };
            let base_str = rust_str(cx, pjson_url.into())?;
            let cond_arr = conditions_to_array(cx, conditions)?;
            let resolved_url_str =
                resolve_import_call(cx, data, &export_target, &base_str, Some(cond_arr))?;
            return new_url(cx, data, resolved_url_str, None).map(Into::into);
        }
        return Err(throw_invalid_package_target(
            cx, data, matched, target_v, pjson_url, internal, base,
        ));
    }

    let after_dot_slash = target.get(2..).unwrap_or("");
    if has_invalid_segment(after_dot_slash) {
        if !has_deprecated_invalid_segment(after_dot_slash) {
            if !is_path_map {
                let request = if pattern {
                    replace_star_checked(cx, matched, subpath, true)?
                } else {
                    concat2(matched, subpath)
                };
                let resolved_target = if pattern {
                    replace_star_checked(cx, target, subpath, false)?
                } else {
                    target.to_owned()
                };
                emit_invalid_segment_deprecation(
                    cx,
                    data,
                    &resolved_target,
                    &request,
                    matched,
                    pjson_url,
                    internal,
                    base,
                    true,
                )?;
            }
        } else {
            return Err(throw_invalid_package_target(
                cx, data, matched, target_v, pjson_url, internal, base,
            ));
        }
    }

    let resolved = new_url(cx, data, target_v, Some(pjson_url.into()))?;
    let resolved_path_v = get_prop(cx, resolved.into(), "pathname")?;
    let resolved_path = rust_str(cx, resolved_path_v)?;
    let dot = js_str(cx, ".")?;
    let pkg_dir_url = new_url(cx, data, dot.into(), Some(pjson_url.into()))?;
    let pkg_path_v = get_prop(cx, pkg_dir_url.into(), "pathname")?;
    let pkg_path = rust_str(cx, pkg_path_v)?;

    if !resolved_path.starts_with(&pkg_path) {
        return Err(throw_invalid_package_target(
            cx, data, matched, target_v, pjson_url, internal, base,
        ));
    }

    if subpath.is_empty() {
        return Ok(resolved.into());
    }

    if has_invalid_segment(subpath) {
        let request = if pattern {
            replace_star_checked(cx, matched, subpath, true)?
        } else {
            concat2(matched, subpath)
        };
        if !has_deprecated_invalid_segment(subpath) {
            if !is_path_map {
                let resolved_target = if pattern {
                    replace_star_checked(cx, target, subpath, false)?
                } else {
                    target.to_owned()
                };
                emit_invalid_segment_deprecation(
                    cx,
                    data,
                    &resolved_target,
                    &request,
                    matched,
                    pjson_url,
                    internal,
                    base,
                    false,
                )?;
            }
        } else {
            return Err(throw_invalid_subpath(
                cx, data, &request, matched, pjson_url, internal, base,
            ));
        }
    }

    if pattern {
        let href_v = get_prop(cx, resolved.into(), "href")?;
        let href = rust_str(cx, href_v)?;
        let replaced = replace_star_checked(cx, &href, subpath, false)?;
        let replaced_js = js_str(cx, &replaced)?;
        return new_url(cx, data, replaced_js.into(), None).map(Into::into);
    }

    let sub_js = js_str(cx, subpath)?;
    new_url(cx, data, sub_js.into(), Some(resolved.into())).map(Into::into)
}

#[allow(clippy::too_many_arguments)]
fn resolve_package_target<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    pjson_url: Local<'s, JsObject>,
    target: Local<'s>,
    subpath: &str,
    package_subpath: &str,
    base: Option<Local<'s, JsObject>>,
    pattern: bool,
    internal: bool,
    is_path_map: bool,
    conditions: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.check_native_stack()?;
    if let Some(s) = target.as_string() {
        let target_str = rust_str(cx, s.into())?;
        return resolve_package_target_string(
            cx,
            data,
            &target_str,
            target,
            subpath,
            package_subpath,
            pjson_url,
            base,
            pattern,
            internal,
            is_path_map,
            conditions,
        );
    }
    if is_non_callable_object(target) && cx.is_array_or_throw(target)? {
        let len = get_prop(cx, target, "length").and_then(|v| cx.to_length(v))?;
        if len == 0 {
            return Ok(Local::null());
        }
        let mut last_exception: Option<Local<'s>> = None;
        let mut last_was_null = false;
        for i in 0..len {
            cx.poll_interrupt()?;
            let item = super::get_idx(cx, target, i)?;
            let res = match resolve_package_target(
                cx,
                data,
                pjson_url,
                item,
                subpath,
                package_subpath,
                base,
                pattern,
                internal,
                is_path_map,
                conditions,
            ) {
                Ok(v) => v,
                Err(t) => {
                    let e = cx.catch_exception(t)?;
                    if super::load::error_code_is(cx, e, "ERR_INVALID_PACKAGE_TARGET")? {
                        last_exception = Some(e);
                        last_was_null = false;
                        continue;
                    }
                    return Err(cx.throw(e));
                }
            };
            if res.is_undefined() {
                continue;
            }
            if res.is_null() {
                last_exception = None;
                last_was_null = true;
                continue;
            }
            return Ok(res);
        }
        if let Some(e) = last_exception {
            return Err(cx.throw(e));
        }
        return Ok(if last_was_null {
            Local::null()
        } else {
            Local::undefined()
        });
    }
    if is_non_callable_object(target)
        && let Some(target_obj) = target.as_object()
    {
        let keys = own_string_keys(cx, target_obj)?;
        for key in &keys {
            if is_array_index(key) {
                let pjson_path = file_url_to_path_str(cx, data, pjson_url.into())?;
                let base_str = match base {
                    Some(b) => Some(rust_str(cx, b.into())?),
                    None => None,
                };
                return Err(throw_invalid_package_config(
                    cx,
                    &pjson_path,
                    base_str.as_deref(),
                    Some("\"exports\" cannot contain numeric property keys."),
                ));
            }
        }
        for key in &keys {
            cx.poll_interrupt()?;
            if key == "default" || conditions_has(cx, conditions, key)? {
                let cond_target = get_prop(cx, target_obj.into(), key.as_str())?;
                let res = resolve_package_target(
                    cx,
                    data,
                    pjson_url,
                    cond_target,
                    subpath,
                    package_subpath,
                    base,
                    pattern,
                    internal,
                    is_path_map,
                    conditions,
                )?;
                if res.is_undefined() {
                    continue;
                }
                return Ok(res);
            }
        }
        return Ok(Local::undefined());
    }
    if target.is_null() {
        return Ok(Local::null());
    }
    Err(throw_invalid_package_target(
        cx,
        data,
        package_subpath,
        target,
        pjson_url,
        internal,
        base,
    ))
}

fn is_conditional_exports_main_sugar<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    exports: Local<'s>,
    pjson_url: Local<'s, JsObject>,
    base: Option<Local<'s, JsObject>>,
) -> JsResult<bool> {
    if exports.is_string() || (is_non_callable_object(exports) && cx.is_array_or_throw(exports)?) {
        return Ok(true);
    }
    if !is_non_callable_object(exports) {
        return Ok(false);
    }
    let Some(exports_obj) = exports.as_object() else {
        return Ok(false);
    };
    let keys = own_string_keys(cx, exports_obj)?;
    let mut is_cond_sugar = false;
    for (i, key) in keys.iter().enumerate() {
        let cur = key.is_empty() || !key.starts_with('.');
        if i == 0 {
            is_cond_sugar = cur;
        } else if is_cond_sugar != cur {
            let pjson_path = file_url_to_path_str(cx, data, pjson_url.into())?;
            let base_str = match base {
                Some(b) => Some(rust_str(cx, b.into())?),
                None => None,
            };
            return Err(throw_invalid_package_config(
                cx,
                &pjson_path,
                base_str.as_deref(),
                Some(
                    "\"exports\" cannot contain some keys starting with '.' and some not. The exports object must either be an object of package subpath keys or an object of main entry condition name keys only.",
                ),
            ));
        }
    }
    Ok(is_cond_sugar)
}

#[inline(never)]
fn find_best_pattern_match<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    map_obj: Local<'s, JsObject>,
    specifier: &str,
    trailing_slash_warn: Option<(Local<'s, JsObject>, Option<Local<'s, JsObject>>)>,
) -> JsResult<Option<(String, String)>> {
    let mut best_match = String::new();
    let mut best_subpath = String::new();
    let keys = own_string_keys(cx, map_obj)?;
    for key in &keys {
        cx.poll_interrupt()?;
        let bytes = key.as_bytes();
        let Some(pat_idx) = bytes.iter().position(|&b| b == b'*') else {
            continue;
        };
        let prefix = key.get(..pat_idx).unwrap_or("");
        if !specifier.starts_with(prefix) {
            continue;
        }
        if specifier.ends_with('/')
            && let Some((pjson_url, base)) = trailing_slash_warn
        {
            emit_trailing_slash_pattern_deprecation(cx, data, specifier, pjson_url, base)?;
        }
        let trailer = key.get(pat_idx + 1..).unwrap_or("");
        if specifier.len() >= key.len()
            && specifier.ends_with(trailer)
            && pattern_key_compare(&best_match, key) == 1
            && bytes.iter().rposition(|&b| b == b'*') == Some(pat_idx)
        {
            best_match.clone_from(key);
            best_subpath = specifier
                .get(pat_idx..specifier.len().saturating_sub(trailer.len()))
                .unwrap_or("")
                .to_owned();
        }
    }
    if best_match.is_empty() {
        Ok(None)
    } else {
        Ok(Some((best_match, best_subpath)))
    }
}

pub(super) fn package_exports_resolve<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    pjson_url: Local<'s, JsObject>,
    package_subpath: &str,
    package_config: Local<'s, JsObject>,
    base: Option<Local<'s, JsObject>>,
    conditions: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut exports = get_prop(cx, package_config.into(), "exports")?;
    if is_conditional_exports_main_sugar(cx, data, exports, pjson_url, base)? {
        let wrapped = cx.new_object();
        set_own_property(cx, wrapped, ".", exports)?;
        exports = wrapped.into();
    }
    let exports_obj = cx.to_object(exports)?;
    if cx.has_own_property(exports_obj, package_subpath)?
        && !package_subpath.as_bytes().contains(&b'*')
        && !package_subpath.ends_with('/')
    {
        let target = cx.get(exports_obj, package_subpath)?;
        let res = resolve_package_target(
            cx,
            data,
            pjson_url,
            target,
            "",
            package_subpath,
            base,
            false,
            false,
            false,
            conditions,
        )?;
        if res.is_undefined_or_null() {
            return Err(throw_exports_not_found(
                cx,
                data,
                package_subpath,
                pjson_url,
                base,
            ));
        }
        return Ok(res);
    }

    if let Some((best_match, best_subpath)) = find_best_pattern_match(
        cx,
        data,
        exports_obj,
        package_subpath,
        Some((pjson_url, base)),
    )? {
        let target = get_prop(cx, exports_obj.into(), best_match.as_str())?;
        let res = resolve_package_target(
            cx,
            data,
            pjson_url,
            target,
            &best_subpath,
            &best_match,
            base,
            true,
            false,
            package_subpath.ends_with('/'),
            conditions,
        )?;
        if res.is_undefined_or_null() {
            return Err(throw_exports_not_found(
                cx,
                data,
                package_subpath,
                pjson_url,
                base,
            ));
        }
        return Ok(res);
    }

    Err(throw_exports_not_found(
        cx,
        data,
        package_subpath,
        pjson_url,
        base,
    ))
}

pub(super) fn package_imports_resolve<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    name: &str,
    base: Local<'s, JsObject>,
    conditions: Local<'s>,
) -> JsResult<Local<'s>> {
    if name == "#" || name.ends_with('/') {
        let base_str = file_url_to_path_str(cx, data, base.into())?;
        return Err(throw_invalid_module_specifier(
            cx,
            name,
            "is not a valid internal imports specifier name",
            Some(&base_str),
        ));
    }
    let mut pjson_url: Option<Local<'s, JsObject>> = None;
    let pkg_cfg = get_package_scope_config(cx, data, base.into())?;
    let exists_v = get_prop(cx, pkg_cfg.into(), "exists")?;
    if cx.to_boolean(exists_v) {
        let pjson_v = get_prop(cx, pkg_cfg.into(), "pjsonPath")?;
        let pjson_path = rust_str(cx, pjson_v)?;
        let url_obj = path_to_file_url_obj(cx, data, &pjson_path)?;
        pjson_url = Some(url_obj);
        let imports_v = get_prop(cx, pkg_cfg.into(), "imports")?;
        if cx.to_boolean(imports_v) {
            let imports_obj = cx.to_object(imports_v)?;
            if cx.has_own_property(imports_obj, name)? && !name.as_bytes().contains(&b'*') {
                let target = cx.get(imports_obj, name)?;
                let res = resolve_package_target(
                    cx,
                    data,
                    url_obj,
                    target,
                    "",
                    name,
                    Some(base),
                    false,
                    true,
                    false,
                    conditions,
                )?;
                if !res.is_undefined_or_null() {
                    return Ok(res);
                }
            } else if let Some((best_match, best_subpath)) =
                find_best_pattern_match(cx, data, imports_obj, name, None)?
            {
                let target = get_prop(cx, imports_obj.into(), best_match.as_str())?;
                let res = resolve_package_target(
                    cx,
                    data,
                    url_obj,
                    target,
                    &best_subpath,
                    &best_match,
                    Some(base),
                    true,
                    true,
                    false,
                    conditions,
                )?;
                if !res.is_undefined_or_null() {
                    return Ok(res);
                }
            }
        }
    }
    Err(throw_import_not_defined(cx, data, name, pjson_url, base))
}

#[cfg(test)]
mod tests {
    use super::{
        has_deprecated_invalid_segment, has_double_slash, has_invalid_segment, is_array_index,
        pattern_key_compare,
    };

    #[test]
    fn segment_scanners_match_node_regexes() {
        for dep in [
            ".",
            "..",
            "%2e",
            "%2E",
            ".%2e",
            "%2e.",
            "%2e%2E",
            "a/./b",
            "a/../b",
            "a\\..\\b",
            "node_modules",
            "NODE_MODULES",
            "a/node_modules/b",
            "a/%6eode_modules/b",
            "a/%4E%4f%64%45%5f%6d%6f%64%75%6c%65%73/b",
            "node_modules/",
            "/..",
        ] {
            assert!(has_deprecated_invalid_segment(dep), "dep: {dep}");
            assert!(has_invalid_segment(dep), "inv: {dep}");
        }
        for empty_only in [
            "", "/", "\\", "a/", "/a", "a//b", "a/\\b", "a\\/b", "a\\\\b",
        ] {
            assert!(
                !has_deprecated_invalid_segment(empty_only),
                "not dep: {empty_only}"
            );
            assert!(has_invalid_segment(empty_only), "inv: {empty_only}");
        }
        for clean in [
            "a",
            "a/b.js",
            ".a",
            "..a",
            "a.",
            "node_modules2",
            "xnode_modules",
            "%2e2",
        ] {
            assert!(!has_deprecated_invalid_segment(clean), "clean dep: {clean}");
            assert!(!has_invalid_segment(clean), "clean inv: {clean}");
        }
        assert!(has_double_slash("a//b"));
        assert!(has_double_slash("a/\\b"));
        assert!(!has_double_slash("a/b/c"));
    }

    #[test]
    fn array_index_and_pattern_compare() {
        assert!(is_array_index("0"));
        assert!(is_array_index("42"));
        assert!(is_array_index("4294967294"));
        assert!(!is_array_index("4294967295"));
        assert!(!is_array_index("01"));
        assert!(!is_array_index("-1"));
        assert!(!is_array_index("default"));

        assert_eq!(pattern_key_compare("", "./*"), 1);
        assert_eq!(pattern_key_compare("./*", "./a/*"), 1);
        assert_eq!(pattern_key_compare("./a/*", "./*"), -1);
        assert_eq!(pattern_key_compare("./a/*", "./a/*.js"), 1);
        assert_eq!(pattern_key_compare("./a/*.js", "./a/*"), -1);
        assert_eq!(pattern_key_compare("./a/*", "./a/*"), 0);
    }
}

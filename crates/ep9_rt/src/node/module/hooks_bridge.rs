//! Lazy bridge to `node/lib/module_hooks.js` (owned by the next lane, `sr-module-hooks`).
//!
//! Nothing in this file runs until a program calls `Module.registerHooks()`. Until then
//! `ModuleItem::Hooks` is `undefined`, `has_resolve_hooks` / `has_load_hooks` return `false` in one
//! read, and `lib/module_hooks.js` is neither decoded nor executed.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::load::{
    self, CjsResolveResult, default_load_impl, default_resolve_step, emplace, fields_of,
    find_longest_registered_extension, load_source,
};
use super::{ModuleItem, can_be_required_by_users, is_url_like, k_of, normalize_requirable_id};
use super::{call_js, get_prop, js_str, put_prop, rust_str, set_own_property};
use crate::module::custom;
use crate::node::crypto::data::Data;
use crate::node::errors::{self, Code, Text};
use crate::node::{event_target, host_load, object_of, run_lib, shared};

// ---- lazy initialization of `lib/module_hooks.js` -----------------------------------------------

#[cold]
#[inline(never)]
fn lazy_hooks<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(h) = data.item(cx, ModuleItem::Hooks).as_object() {
        return Ok(h);
    }
    let k = k_of(cx, data)?;
    shared(cx)?.module_hooks.set(true);

    // Build `n` for `module_hooks.js`.
    const N_HOST: [(&str, u32, HostFn); 2] = [
        ("errors", 0, event_target::host_errors),
        ("load", 1, host_load),
    ];
    let n = object_of(cx, &N_HOST, k.into())?;
    for (name, length, f) in custom::HOST {
        let f = cx.new_builtin_closure(f, name, length, k);
        cx.create_data_property_or_throw(n, name, f)?;
    }
    set_own_property(cx, n, "windows", Local::boolean(cfg!(windows)))?;
    let addons = shared(cx)?.addons.allowed();
    set_own_property(cx, n, "addons", Local::boolean(addons))?;
    let encoding = crate::node::get(cx, k, crate::web::ENCODING)?;
    let decoder = get_prop(cx, encoding, "TextDecoder")?;
    set_own_property(cx, n, "TextDecoder", decoder)?;

    // Build `internal` for `module_hooks.js`.
    let internal = build_internal(cx, data)?;

    let f = run_lib(
        cx,
        "node:internal/modules/customization_hooks",
        include_str!("../lib/module_hooks.js"),
    )?;
    let hooks_val = call_js(cx, f, Local::undefined(), &[n.into(), internal.into()])?;
    let hooks_obj = cx.to_object(hooks_val)?;
    // Re-check in case a re-entrant call published the hooks record while we initialized.
    if let Some(existing) = data.item(cx, ModuleItem::Hooks).as_object() {
        return Ok(existing);
    }
    data.put(cx, ModuleItem::Hooks, hooks_obj)?;
    Ok(hooks_obj)
}

fn hooks_if_loaded<'s>(cx: &Cx<'s>, data: Data<'s>) -> Option<Local<'s, JsObject>> {
    data.item(cx, ModuleItem::Hooks).as_object()
}

pub(super) fn has_resolve_hooks<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<bool> {
    let Some(hooks) = hooks_if_loaded(cx, data) else {
        return Ok(false);
    };
    let list = get_prop(cx, hooks.into(), "resolveHooks")?;
    Ok(get_prop(cx, list, "length")?.as_number().unwrap_or(0.0) != 0.0)
}

pub(super) fn has_load_hooks<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<bool> {
    let Some(hooks) = hooks_if_loaded(cx, data) else {
        return Ok(false);
    };
    let list = get_prop(cx, hooks.into(), "loadHooks")?;
    Ok(get_prop(cx, list, "length")?.as_number().unwrap_or(0.0) != 0.0)
}

pub(super) fn register_hooks<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    hooks_arg: Local<'s>,
) -> JsResult<Local<'s>> {
    let hooks = lazy_hooks(cx, data)?;
    let f = get_prop(cx, hooks.into(), "registerHooks")?;
    call_js(cx, f, hooks.into(), &[hooks_arg])
}

// ---- `resolveForCJSWithHooks` slow path (when resolve hooks are registered) ---------------------

/// Closure data layout for `defaultResolve` passed to `hooks.resolveWithHooks`:
/// `[ModuleData, parent, isMain, useWrapOnly, requireResolveOptions, knownSlot]`.
const DR_DATA: u64 = 0;
const DR_PARENT: u64 = 1;
const DR_IS_MAIN: u64 = 2;
const DR_USE_WRAP: u64 = 3;
const DR_REQ_OPTS: u64 = 4;
const DR_KNOWN: u64 = 5;

fn default_resolve_callback<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(rec) = cx.closure_data(args.callee()).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: defaultResolve has no state"));
    };
    let Some(data) = Data::from(cx.get_index(rec, DR_DATA)?) else {
        return Err(cx.throw_type_error("ep9_rt: defaultResolve has no module data"));
    };
    let parent = cx.get_index(rec, DR_PARENT)?;
    let is_main_v = cx.get_index(rec, DR_IS_MAIN)?;
    let is_main = cx.to_boolean(is_main_v);
    let use_wrap_v = cx.get_index(rec, DR_USE_WRAP)?;
    let use_wrap = cx.to_boolean(use_wrap_v);
    let req_opts = cx.get_index(rec, DR_REQ_OPTS)?;

    let specifier = args.get(0);
    let context = args.get(1);
    let conditions = get_prop(cx, context, "conditions")?;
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
        let set_ctor = cx.intrinsic(ep9_vm::IntrinsicId::Set);
        cx.construct(set_ctor, &[conditions], set_ctor)?.into()
    } else {
        data.item(cx, ModuleItem::CjsConditionsSet)
    };

    let pass_opts = cx.new_object_with_proto(Local::null());
    let paths_v = if req_opts.is_undefined_or_null() {
        Local::undefined()
    } else {
        get_prop(cx, req_opts, "paths")?
    };
    set_own_property(cx, pass_opts, "paths", paths_v)?;
    set_own_property(cx, pass_opts, "conditions", condition_set)?;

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
    } else {
        let hooks = lazy_hooks(cx, data)?;
        let conv_fn = get_prop(cx, hooks.into(), "conversionOf")?;
        let known = call_js(cx, conv_fn, hooks.into(), &[result.filename_js.into()])?;
        cx.set_index(rec, DR_KNOWN, known, true)?;
        get_prop(cx, known, "url")?
    };
    let out = cx.new_object_with_proto(Local::null());
    set_own_property(cx, out, "url", url_v)?;
    set_own_property(cx, out, "format", result.format)?;
    Ok(out.into())
}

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
    let hooks = lazy_hooks(cx, data)?;
    let k_url = data.key(cx, ModuleItem::SymUrl)?;

    let parent_url = if cx.to_boolean(parent) {
        let cur_url = cx.get_v(parent, k_url)?;
        if !cx.to_boolean(cur_url) {
            let pfile = get_prop(cx, parent, "filename")?;
            if cx.to_boolean(pfile) {
                let conv = get_prop(cx, hooks.into(), "convertCJSFilenameToURL")?;
                let u = call_js(cx, conv, hooks.into(), &[pfile])?;
                cx.put(parent, k_url, u)?;
            }
        }
        cx.get_v(parent, k_url)?
    } else {
        Local::undefined()
    };

    let state = cx.new_record(&[
        data.value(),
        parent,
        Local::boolean(is_main),
        Local::boolean(cx.to_boolean(require_resolve_options)),
        require_resolve_options,
        Local::undefined(),
    ]);
    let default_resolve =
        cx.new_builtin_closure(default_resolve_callback, "defaultResolve", 2, state);

    let resolve_with_hooks = get_prop(cx, hooks.into(), "resolveWithHooks")?;
    let conds = data.item(cx, ModuleItem::CjsConditionsArray);
    let res = call_js(
        cx,
        resolve_with_hooks,
        hooks.into(),
        &[
            specifier,
            parent_url,
            Local::undefined(),
            conds,
            default_resolve.into(),
        ],
    )?;

    let url_v = get_prop(cx, res, "url")?;
    let fmt_v = get_prop(cx, res, "format")?;
    let known = cx.get_index(state, DR_KNOWN)?;

    let known_same_url = match known.as_object() {
        Some(known_obj) => {
            let known_url = get_prop(cx, known_obj.into(), "url")?;
            cx.is_strictly_equal(url_v, known_url).then_some(known_obj)
        }
        None => None,
    };
    let filename_v = if let Some(known_obj) = known_same_url {
        let existing = get_prop(cx, known_obj.into(), "filename")?;
        if !existing.is_undefined_or_null() {
            existing
        } else {
            let conv = get_prop(cx, hooks.into(), "convertURLToCJSFilename")?;
            let f = call_js(cx, conv, hooks.into(), &[url_v])?;
            put_prop(cx, known_obj.into(), "filename", f)?;
            f
        }
    } else {
        let conv = get_prop(cx, hooks.into(), "convertURLToCJSFilename")?;
        call_js(cx, conv, hooks.into(), &[url_v])?
    };

    let filename_js = cx.to_string(filename_v)?;
    Ok(CjsResolveResult {
        url: url_v,
        format: fmt_v,
        filename: rust_str(cx, filename_js.into())?,
        filename_js,
        parent_url,
    })
}

// ---- `defaultLoad` callback and `loadWithHooks` bridges -----------------------------------------

fn default_load_callback<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(rec) = cx.closure_data(args.callee()).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: defaultLoad has no state"));
    };
    let Some(data) = Data::from(cx.get_index(rec, 0)?) else {
        return Err(cx.throw_type_error("ep9_rt: defaultLoad has no module data"));
    };
    let orig_url = cx.get_index(rec, 1)?;
    let orig_filename = cx.get_index(rec, 2)?;
    let url_from_hook = args.get(0);
    let context = args.get(1);

    let filename_v = if cx.is_strictly_equal(url_from_hook, orig_url) {
        orig_filename
    } else {
        let hooks = lazy_hooks(cx, data)?;
        let conv = get_prop(cx, hooks.into(), "convertURLToCJSFilename")?;
        call_js(cx, conv, hooks.into(), &[url_from_hook])?
    };
    let filename = rust_str(cx, filename_v)?;
    let fmt_v = get_prop(cx, context, "format")?;
    let fmt_opt = if fmt_v.is_undefined() || fmt_v.is_null() {
        None
    } else {
        Some(rust_str(cx, fmt_v)?)
    };
    let source = default_load_impl(cx, data, &filename, fmt_opt.as_deref())?;
    let out = cx.new_object();
    set_own_property(cx, out, "source", source)?;
    set_own_property(cx, out, "format", fmt_v)?;
    Ok(out.into())
}

fn make_default_load<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    url: Local<'s>,
    filename: Local<'s>,
) -> Local<'s> {
    let state = cx.new_record(&[data.value(), url, filename]);
    cx.new_builtin_closure(default_load_callback, "defaultLoad", 2, state)
        .into()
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
    let hooks = lazy_hooks(cx, data)?;
    let id_js = js_str(cx, id)?;
    let fmt_js = js_str(cx, format)?;
    let default_load = make_default_load(cx, data, url_js, id_js.into());
    let load_with_hooks = get_prop(cx, hooks.into(), "loadWithHooks")?;
    let validate_strict = get_prop(cx, hooks.into(), "validateLoadStrict")?;
    let conds = data.item(cx, ModuleItem::CjsConditionsArray);
    let res = call_js(
        cx,
        load_with_hooks,
        hooks.into(),
        &[
            url_js,
            fmt_js.into(),
            Local::undefined(),
            conds,
            default_load,
            validate_strict,
        ],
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
    let hooks = lazy_hooks(cx, data)?;
    let k_url = data.key(cx, ModuleItem::SymUrl)?;
    let k_format = data.key(cx, ModuleItem::SymFormat)?;
    let filename_js = js_str(cx, filename)?;
    if cx.get_v(module, k_url)?.is_undefined() {
        let conv = get_prop(cx, hooks.into(), "convertCJSFilenameToURL")?;
        let u = call_js(cx, conv, hooks.into(), &[filename_js.into()])?;
        cx.put(module, k_url, u)?;
    }
    let mod_url = cx.get_v(module, k_url)?;
    let mod_fmt = cx.get_v(module, k_format)?;
    let default_load = make_default_load(cx, data, mod_url, filename_js.into());
    let load_with_hooks = get_prop(cx, hooks.into(), "loadWithHooks")?;
    let validate_strict = get_prop(cx, hooks.into(), "validateLoadStrict")?;
    let conds = data.item(cx, ModuleItem::CjsConditionsArray);
    let res = call_js(
        cx,
        load_with_hooks,
        hooks.into(),
        &[
            mod_url,
            mod_fmt,
            Local::undefined(),
            conds,
            default_load,
            validate_strict,
        ],
    )?;
    let new_fmt = get_prop(cx, res, "format")?;
    if !new_fmt.is_undefined() {
        cx.put(module, k_format, new_fmt)?;
    }
    let new_src = get_prop(cx, res, "source")?;
    put_prop(cx, own.into(), "source", new_src)?;
    let final_fmt = cx.get_v(module, k_format)?;
    Ok((new_src, final_fmt))
}

// ---- `link`, `linkRequired`, `metaResolve`, `translated` ----------------------------------------

/// Host closure stored in `K.loader[LINK_HOST]` for `module/custom.rs::import_hook`.
pub(super) fn host_link<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    if !has_resolve_hooks(cx, data)? && !has_load_hooks(cx, data)? {
        return Ok(Local::undefined());
    }
    if cx.to_boolean(args.get(3)) {
        return Ok(Local::null());
    }
    let Some(hooks) = hooks_if_loaded(cx, data) else {
        return Ok(Local::undefined());
    };
    let link_fn = get_prop(cx, hooks.into(), "link")?;
    call_js(
        cx,
        link_fn,
        hooks.into(),
        &[args.get(0), args.get(1), args.get(2)],
    )
}

pub(super) fn link_required<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    filename: &str,
    source: &str,
    typescript: bool,
) -> JsResult<()> {
    let Some(hooks) = hooks_if_loaded(cx, data) else {
        return Ok(());
    };
    let f = get_prop(cx, hooks.into(), "linkRequired")?;
    let f_js = js_str(cx, filename)?;
    let s_js = js_str(cx, source)?;
    call_js(
        cx,
        f,
        hooks.into(),
        &[f_js.into(), s_js.into(), Local::boolean(typescript)],
    )?;
    Ok(())
}

pub(super) fn meta_resolve<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    referrer: Local<'s>,
    specifier: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    if !has_resolve_hooks(cx, data)? {
        return Ok(None);
    }
    let Some(hooks) = hooks_if_loaded(cx, data) else {
        return Ok(None);
    };
    let f = get_prop(cx, hooks.into(), "metaResolve")?;
    call_js(cx, f, hooks.into(), &[referrer, specifier]).map(Some)
}

pub(super) fn translated<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    name: &str,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let Some(hooks) = hooks_if_loaded(cx, data) else {
        return Ok(None);
    };
    let f = get_prop(cx, hooks.into(), "translated")?;
    let name_js = js_str(cx, name)?;
    let out = call_js(cx, f, hooks.into(), &[name_js.into()])?;
    Ok(out.as_object())
}

// ---- `internal` object exposed to `lib/module_hooks.js` -----------------------------------------

#[cold]
#[inline(never)]
fn build_internal<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    let internal = cx.new_object();
    set_own_property(cx, internal, "Module", data.item(cx, ModuleItem::Module))?;
    set_own_property(
        cx,
        internal,
        "kFormat",
        data.item(cx, ModuleItem::SymFormat),
    )?;
    set_own_property(cx, internal, "kURL", data.item(cx, ModuleItem::SymUrl))?;

    // Error classes required by `module_hooks.js` (uses `errors::new_class_error` so the
    // constructor frame itself is omitted from `error.stack`, matching Node 24.22.1).
    cx.define_host_members(internal, hook_error_classes, Local::undefined())?;

    let fns: [(&str, u32, HostFn); 8] = [
        ("canBeRequiredByUsers", 1, int_can_be_required_by_users),
        ("emplace", 1, int_emplace),
        ("fieldsOf", 1, int_fields_of),
        (
            "findLongestRegisteredExtension",
            1,
            int_find_longest_registered_extension,
        ),
        ("isURL", 1, int_is_url),
        ("loadSource", 3, int_load_source),
        ("normalizeRequirableId", 1, int_normalize_requirable_id),
        ("resolveForCJSWithHooks", 4, int_resolve_for_cjs_with_hooks),
    ];
    for (name, len, f) in fns {
        let func = cx.new_builtin_closure(f, name, len, data.value());
        cx.create_data_property_or_throw(internal, name, func)?;
    }
    Ok(internal)
}

fn hook_error_classes(t: &mut ep9_vm::HostTable) {
    t.file("node:internal/errors");
    for (name, f) in [
        ("ERR_METHOD_NOT_IMPLEMENTED", new_hook_err::<0> as HostFn),
        ("ERR_UNKNOWN_BUILTIN_MODULE", new_hook_err::<1> as HostFn),
        ("ERR_UNKNOWN_MODULE_FORMAT", new_hook_err::<2> as HostFn),
        ("ERR_INVALID_MODULE_SPECIFIER", new_hook_err::<3> as HostFn),
    ] {
        t.method(name, 0, f).named("NodeError").constructs();
    }
}

fn new_hook_err<'s, const KIND: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    build_hook_err(cx, KIND, &args, nt)
}

#[cold]
#[inline(never)]
fn build_hook_err<'s>(
    cx: &mut Cx<'s>,
    kind: u8,
    args: &Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(
            cx.throw_type_error("Class constructor NodeError cannot be invoked without 'new'")
        );
    }
    let mut text = Text::new();
    let code = match kind {
        0 => {
            let name = rust_str(cx, args.get(0))?;
            text.push_all(["The ", &name, " method is not implemented"]);
            Code::MethodNotImplemented
        }
        1 => {
            let id = rust_str(cx, args.get(0))?;
            text.push_all(["No such built-in module: ", &id]);
            Code::UnknownBuiltinModule
        }
        2 => {
            let fmt = rust_str(cx, args.get(0))?;
            let url = rust_str(cx, args.get(1))?;
            text.push_all(["Unknown module format: ", &fmt, " for URL ", &url]);
            Code::UnknownModuleFormat
        }
        _ => {
            let req = rust_str(cx, args.get(0))?;
            let reason = rust_str(cx, args.get(1))?;
            text.push_all(["Invalid module \"", &req, "\" ", &reason]);
            if cx.to_boolean(args.get(2)) {
                let base = rust_str(cx, args.get(2))?;
                if !base.is_empty() {
                    text.push_all([" imported from ", &base]);
                }
            }
            Code::InvalidModuleSpecifier
        }
    };
    let msg = text.finish(cx)?;
    errors::new_class_error(cx, code, msg).map(Into::into)
}

fn int_can_be_required_by_users<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let id = rust_str(cx, args.get(0))?;
    Ok(Local::boolean(can_be_required_by_users(&id)))
}

fn int_emplace<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let filename = rust_str(cx, args.get(0))?;
    emplace(cx, data, &filename).map(Into::into)
}

fn int_fields_of<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    fields_of(cx, data, args.get(0)).map(Into::into)
}

fn int_find_longest_registered_extension<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let filename = rust_str(cx, args.get(0))?;
    let ext = find_longest_registered_extension(cx, data, &filename)?;
    Ok(js_str(cx, &ext)?.into())
}

fn int_is_url<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(is_url_like(cx, args.get(0))?))
}

fn int_load_source<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let module = args.get(0);
    let filename = rust_str(cx, args.get(1))?;
    let (source, loaded_fmt) = load_source(cx, data, module, &filename, args.get(2))?;
    let out = cx.new_object();
    set_own_property(cx, out, "source", source)?;
    set_own_property(cx, out, "format", loaded_fmt)?;
    Ok(out.into())
}

fn int_normalize_requirable_id<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let id = rust_str(cx, args.get(0))?;
    match normalize_requirable_id(&id) {
        Some(norm) => Ok(js_str(cx, norm)?.into()),
        None => Ok(Local::undefined()),
    }
}

fn int_resolve_for_cjs_with_hooks<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let specifier = args.get(0);
    let parent = args.get(1);
    let is_main = cx.to_boolean(args.get(2));
    let opts = args.get(3);
    let req_opts = if opts.is_undefined_or_null() {
        Local::undefined()
    } else {
        get_prop(cx, opts, "requireResolveOptions")?
    };
    let skip = if opts.is_undefined_or_null() {
        false
    } else {
        let skip_v = get_prop(cx, opts, "shouldSkipModuleHooks")?;
        cx.to_boolean(skip_v)
    };
    let res =
        load::resolve_for_cjs_with_hooks(cx, data, specifier, parent, is_main, req_opts, skip)?;
    let out = cx.new_object_with_proto(Local::null());
    set_own_property(cx, out, "url", res.url)?;
    set_own_property(cx, out, "format", res.format)?;
    set_own_property(cx, out, "filename", res.filename_js.into())?;
    set_own_property(cx, out, "parentURL", res.parent_url)?;
    Ok(out.into())
}

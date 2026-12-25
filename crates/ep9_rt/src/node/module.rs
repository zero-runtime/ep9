//! `node:module`: the class `Module` with the functions of node's loader (`lib/module.js`, a port of
//! node's file), the hooks of `registerHooks` (`lib/module_hooks.js`), the search for `exports` and
//! `imports` (`lib/module_resolve.js`) and the class `SourceMap` (`lib/source_map.js`).
//!
//! ```text
//!  make ─► run lib/module.js with the functions of HOST ─► { Module, enter, … } ─► class::opened
//!  n.part("hooks" | "resolve" | "sourceMap") ─► the function of that file, at its first use
//! ```
//!
//! The loader stays in Rust (`crate::module`): these functions give the JS files its files, its compile
//! and its graph.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::path::{Path, PathBuf};

use ep9_frontend::Strictness;
use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::{event_target, host_load, k_of, object_of, run_lib, shared, string_arg};
use crate::keep;
use crate::load::{self, Compile};
use crate::module::class::{self, Class};
use crate::module::{ModuleId, builtin, cjs, custom, error, plain};

const HOST: [(&str, u32, HostFn); 19] = [
    ("errors", 0, event_target::host_errors),
    ("load", 1, host_load),
    ("part", 1, part),
    ("loader", 0, class::host_loader),
    ("builtinModules", 0, builtin_modules),
    ("stat", 1, stat),
    ("realpath", 1, realpath),
    ("readText", 1, read_text),
    ("nodeModulePaths", 1, node_module_paths),
    ("found", 2, found),
    ("checkCycle", 2, check_cycle),
    ("setMain", 1, set_main),
    ("compile", 4, compile),
    ("runWrapped", 2, run_wrapped),
    ("starts", 2, starts),
    ("ends", 1, ends),
    ("requireESM", 5, require_esm),
    ("makeRequire", 2, make_require),
    ("syncBuiltins", 0, sync_builtins),
];

pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let n = object_of(cx, &HOST, k.into())?;
    for (name, length, f) in custom::HOST {
        let f = cx.new_builtin_closure(f, name, length, k);
        cx.create_data_property_or_throw(n, name, f)?;
    }
    cx.create_data_property_or_throw(n, "windows", Local::boolean(cfg!(windows)))?;
    let g = cx.global();
    let decoder = cx.get(g, "TextDecoder")?;
    cx.create_data_property_or_throw(n, "TextDecoder", decoder)?;
    let f = run_lib(cx, "node:module", include_str!("lib/module.js"))?;
    let record = cx.call(f, Local::undefined(), &[n.into()])?;
    let record = cx.to_object(record)?;
    let module = cx.get(record, "Module")?;
    class::opened(cx, k, record)?;
    Ok(module)
}

/// `n.part(name)`: the function of an embedded file that loads late.
fn part<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = string_arg(cx, args.get(0), "name")?;
    let (name, source) = match name.as_str() {
        "hooks" => {
            shared(cx)?.module_hooks.set(true);
            (
                "node:internal/modules/customization_hooks",
                include_str!("lib/module_hooks.js"),
            )
        }
        "resolve" => (
            "node:internal/modules/esm/resolve",
            include_str!("lib/module_resolve.js"),
        ),
        _ => (
            "node:internal/source_map/source_map",
            include_str!("lib/source_map.js"),
        ),
    };
    run_lib(cx, name, source)
}

/// `n.builtinModules()`: node's list, those with a scheme last.
fn builtin_modules<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = cx.new_array();
    let names = builtin::BARE
        .iter()
        .map(|s| (*s).to_string())
        .chain(builtin::PREFIXED.iter().map(|s| format!("node:{s}")));
    for (i, name) in (0u64..).zip(names) {
        let s = cx.new_string(&name)?;
        cx.create_data_property_index_or_throw(list, i, s)?;
    }
    Ok(list.into())
}

// ---- files -------------------------------------------------------------------------------------

/// `n.stat(path)`: 0 for a file, 1 for a folder, less than 0 for nothing (node's `internalModuleStat`).
fn stat<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = string_arg(cx, args.get(0), "path")?;
    let kind = match std::fs::metadata(&path) {
        Ok(meta) => i32::from(meta.is_dir()),
        Err(_) => -2,
    };
    Ok(Local::number(f64::from(kind)))
}

/// `n.realpath(path)`: the path with no links; `path` itself if the system gives none.
fn realpath<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = string_arg(cx, args.get(0), "path")?;
    let real = std::fs::canonicalize(&path).map(plain);
    let real = real.map_or(path, |real| real.display().to_string());
    Ok(cx.new_string(&real)?.into())
}

/// `n.readText(path)`: the text of a file, or undefined.
fn read_text<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = string_arg(cx, args.get(0), "path")?;
    match std::fs::read(&path) {
        Ok(bytes) => Ok(cx.new_string(&String::from_utf8_lossy(&bytes))?.into()),
        Err(_) => Ok(Local::undefined()),
    }
}

/// `n.nodeModulePaths(from)`: `Module._nodeModulePaths` of an absolute path.
fn node_module_paths<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let from = string_arg(cx, args.get(0), "from")?;
    Ok(class::paths_of(cx, &from)?.into())
}

// ---- the loader --------------------------------------------------------------------------------

/// The name in `v`, or `None` for a value that is no string (`module.filename` of a module with no
/// file).
fn optional_name<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<String>> {
    match v.as_string() {
        Some(name) => Ok(Some(cx.to_rust_string(name)?)),
        None => Ok(None),
    }
}

/// The node of the file `name` in the loader's graph.
fn node_of(cx: &mut Cx<'_>, name: Option<String>) -> JsResult<Option<ModuleId>> {
    let Some(name) = name else {
        return Ok(None);
    };
    let rt = shared(cx)?;
    let id = rt.loader.borrow_mut().file_node(Path::new(&name));
    Ok(Some(id))
}

/// `n.found(folder, request)`: the file that an earlier `require(request)` in a file of `folder` found.
fn found<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let folder = string_arg(cx, args.get(0), "folder")?;
    let request = string_arg(cx, args.get(1), "request")?;
    let rt = shared(cx)?;
    let name = rt.loader.borrow_mut().found(&folder, &request);
    match name {
        Some(name) => Ok(cx.new_string(&name)?.into()),
        None => Ok(Local::undefined()),
    }
}

/// `n.checkCycle(module, parent)`: `ERR_REQUIRE_CYCLE_MODULE` for an ES module that runs now.
fn check_cycle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut names = [None, None];
    for (i, name) in names.iter_mut().enumerate() {
        if let Some(module) = args.get(i).as_object() {
            let filename = cx.get(module, "filename")?;
            *name = optional_name(cx, filename)?;
        }
    }
    let [name, parent] = names;
    if let Some(name) = name {
        let from = node_of(cx, parent)?;
        let rt = shared(cx)?;
        cjs::check_cycle(cx, &rt, &name, from)?;
    }
    Ok(Local::undefined())
}

/// `n.setMain(module)`: `require.main` of the modules that load from now on.
fn set_main<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    keep::put_main_module(cx, k, args.get(0))?;
    Ok(Local::undefined())
}

/// `n.compile(text, filename, typescript, detect)`: the wrapper function of a CommonJS text. With
/// `detect`, undefined for a text that is an ES module.
fn compile<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = string_arg(cx, args.get(0), "content")?;
    let name = string_arg(cx, args.get(1), "filename")?;
    let yes = |v: Local<'_>| v.as_bool() == Some(true);
    let (types, detect) = (yes(args.get(2)), yes(args.get(3)));
    cjs::compile_text(cx, &name, &text, types, detect)
}

/// `n.runWrapped(text, filename)`: runs a text that has its wrapper (`Module.wrap` of the program); its
/// completion value.
fn run_wrapped<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = string_arg(cx, args.get(0), "text")?;
    let name = string_arg(cx, args.get(1), "filename")?;
    load::count(Compile::File);
    match ep9_frontend::compile_script_with_completion(&text, Strictness::Sloppy) {
        Ok(unit) => cx.run_script(unit, &name),
        Err(e) => Err(error::BadText::new(&name, &text, &e, 0).throw(cx)),
    }
}

/// `n.starts(filename, parent)`: the code of the module runs.
fn starts<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = optional_name(cx, args.get(0))?;
    let parent = optional_name(cx, args.get(1))?;
    let (id, parent) = (node_of(cx, name)?, node_of(cx, parent)?);
    if let Some(id) = id {
        shared(cx)?.loader.borrow_mut().starts(id, parent);
    }
    Ok(Local::undefined())
}

/// `n.ends(filename)`.
fn ends<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = optional_name(cx, args.get(0))?;
    if let Some(id) = node_of(cx, name)? {
        shared(cx)?.loader.borrow_mut().ends(id);
    }
    Ok(Local::undefined())
}

/// `n.requireESM(module, filename, text, typescript, parent)`: runs the ES module and sets
/// `module.exports`.
fn require_esm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(module) = args.get(0).as_object() else {
        return Err(cx.throw_type_error("ep9_rt: requireESM needs a module"));
    };
    let name = string_arg(cx, args.get(1), "filename")?;
    let text = string_arg(cx, args.get(2), "source")?;
    let types = args.get(3).as_bool() == Some(true);
    let parent = optional_name(cx, args.get(4))?;
    let parent = node_of(cx, parent)?;
    let rt = shared(cx)?;
    custom::give_text_of_file(cx, &rt, &name, &text, types)?;
    let id = rt.loader.borrow_mut().file_node(Path::new(&name));
    rt.loader.borrow_mut().starts(id, parent);
    let r = cjs::load_esm(cx, &rt, module, &name, parent);
    rt.loader.borrow_mut().ends(id);
    r?;
    Ok(Local::undefined())
}

/// `n.makeRequire(module, filename)`: the `require` function of the module.
fn make_require<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let Some(module) = args.get(0).as_object() else {
        return Err(cx.throw_type_error("ep9_rt: makeRequire needs a module"));
    };
    let name = string_arg(cx, args.get(1), "filename")?;
    let rt = shared(cx)?;
    let mut path = PathBuf::from(&name);
    if !path.is_absolute() {
        path = rt.proc.cwd.join(path);
    }
    let id = rt.loader.borrow_mut().file_node(&path);
    let class: Class<'s> = class::of(cx, k)?;
    let folders = match cx.get(module, "paths")?.as_array() {
        Some(paths) => class::copy_of(cx, paths)?.into(),
        None => Local::undefined(),
    };
    Ok(cjs::make_require(cx, k, &class, id, module, folders)?.into())
}

/// `n.syncBuiltins()`: the named exports of each built-in module that an ES module imported get the
/// values that its object has now.
fn sync_builtins<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let rt = shared(cx)?;
    let names = rt.loader.borrow().builtins();
    for name in names {
        let Some(exports) = keep::mods_get(cx, k, &name)?.and_then(|v| v.as_object()) else {
            continue;
        };
        for export in super::exports(&name).unwrap_or_default() {
            let value = match cx.has_own_property(exports, *export)? {
                true => cx.get(exports, *export)?,
                false => Local::undefined(),
            };
            cx.set_module_export(&name, export, value);
        }
    }
    Ok(Local::undefined())
}

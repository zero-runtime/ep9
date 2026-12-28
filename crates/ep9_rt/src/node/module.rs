//! `node:module`: the class `Module` with the functions of node's loader (`lib/module.js`, a port of
//! node's file), the hooks of `registerHooks` (`lib/module_hooks.js`), the search for `exports` and
//! `imports` (`lib/module_resolve.js`). The class `SourceMap` is Rust (`source_map.rs`).
//!
//! ```text
//!  make ─► run lib/module.js with the functions of HOST ─► { Module, enter, … } ─► class::opened
//!  n.part("hooks" | "resolve") ─► the function of that file, at its first use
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

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use ep9_frontend::Strictness;
use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::{event_target, fs, host_load, k_of, object_of, run_lib, shared, string_arg};
use crate::keep;
use crate::load::{self, Compile, EnableError, Enabled};
use crate::module::class::{self, Class};
use crate::module::{ModuleId, builtin, cjs, custom, error, plain};

const HOST: [(&str, u32, HostFn); 22] = [
    ("errors", 0, event_target::host_errors),
    ("load", 1, host_load),
    ("part", 1, part),
    ("sourceMap", 0, source_map),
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
    ("createRequire", 1, create_require),
    ("syncBuiltins", 0, sync_builtins),
    ("compileCache", 1, compile_cache),
];

pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let n = object_of(cx, &HOST, k.into())?;
    for (name, length, f) in custom::HOST {
        let f = cx.new_builtin_closure(f, name, length, k);
        cx.create_data_property_or_throw(n, name, f)?;
    }
    cx.create_data_property_or_throw(n, "windows", Local::boolean(cfg!(windows)))?;
    let addons = shared(cx)?.addons.allowed();
    cx.create_data_property_or_throw(n, "addons", Local::boolean(addons))?;
    // For the folders of `Module.globalPaths`, with no `node:process`.
    let var = |name: &str| std::env::var_os(name).map(|v| v.to_string_lossy().into_owned());
    let home = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let exec_path = Some(shared(cx)?.proc.exec_path.clone());
    for (name, text) in [
        ("home", home),
        ("nodePath", var("NODE_PATH")),
        ("execPath", exec_path),
    ] {
        let text = match text {
            Some(text) => cx.new_string(&text)?.into(),
            None => Local::undefined(),
        };
        cx.create_data_property_or_throw(n, name, text)?;
    }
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
        _ => (
            "node:internal/modules/esm/resolve",
            include_str!("lib/module_resolve.js"),
        ),
    };
    run_lib(cx, name, source)
}

/// `n.sourceMap()`: the class `SourceMap`.
fn source_map<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(super::source_map::class(cx)?.into())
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

// ---- the compile cache -------------------------------------------------------------------------

/// `n.compileCache(directory)`: switches the code cache of the binary on (`load.rs`); `[status, message,
/// directory]` as the binding of node. `n.compileCache(true)` waits until it is written, and
/// `n.compileCache()` gives the folder of its entries, or undefined.
fn compile_cache<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let cache = load::code_cache();
    let folder = || {
        cache
            .and_then(|c| c.folder())
            .map(|f| f.display().to_string())
    };
    if args.get(0).as_string().is_none() {
        if let Some(cache) = cache.filter(|_| args.get(0).as_bool() == Some(true)) {
            cache.flush();
        }
        return match folder() {
            Some(folder) => Ok(cx.new_string(&folder)?.into()),
            None => Ok(Local::undefined()),
        };
    }
    let directory = string_arg(cx, args.get(0), "directory")?;
    let enabled = match cache {
        Some(cache) => cache.enable(Path::new(&directory)),
        None => Enabled::Disabled("ep9 has no compile cache on disk"),
    };
    // The numbers of `compileCacheStatus`.
    let (status, message, directory) = match enabled {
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
        Enabled::Now => (1, None, Some(directory)),
        Enabled::Already => (2, None, folder()),
        Enabled::Disabled(why) => (3, Some(why.to_string()), None),
    };
    let list = cx.new_array();
    cx.create_data_property_index_or_throw(list, 0, Local::number(f64::from(status)))?;
    for (i, text) in [(1, message), (2, directory)] {
        let text = match text {
            Some(text) => cx.new_string(&text)?.into(),
            None => Local::undefined(),
        };
        cx.create_data_property_index_or_throw(list, i, text)?;
    }
    Ok(list.into())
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

/// `n.createRequire(name)`: node's `createRequire` in one step, for a name in its plainest form ([`plain_file`]);
/// undefined for each other one. The program must not have changed `Module._nodeModulePaths`.
fn create_require<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let given = args.get(0);
    let name = string_arg(cx, given, "filename")?;
    let Some(path) = plain_file(&name) else {
        return Ok(Local::undefined());
    };
    let class: Class<'s> = class::of(cx, k)?;
    let id = shared(cx)?.loader.borrow_mut().file_node(Path::new(&*path));
    Ok(cjs::make_late_require(cx, k, &class, id, given)?.into())
}

/// The path that `name`, an absolute path or a `file:` URL, gives. `None`: another value, or `path.dirname`,
/// `path.resolve` or `new URL` can write a part of it in another way.
fn plain_file(name: &str) -> Option<Cow<'_, str>> {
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
}

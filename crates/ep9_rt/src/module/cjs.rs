//! The CommonJS loader (lane L5 design 7.3; stage 2): `require`, `module.exports`, the require
//! cache, JSON files, and node's `-e` names.
//!
//! ```text
//!  require("x")       a host closure per module; its data is the module id (a number)
//!    Loader::require(id, "x") ─► the id of "x" (builtin table, then oxc_resolver)
//!    K.cjs[name]?  ─► its module.exports                         (the cache; a cycle gives the
//!                                                                 partial exports)
//!    else: module = { id, path, exports: {}, filename, loaded }; K.cjs[name] = module
//!          .json  module.exports = JSON.parse(text)               (one BOM dropped)
//!          else   f = run_script("(function (exports, require, module, __filename,
//!                     __dirname) { " + source + "\n})", name)     (BOM dropped, #! ─► //; the
//!                                                                 unit cache keys the compile
//!                                                                 by name and text, units.rs)
//!                 f.call(exports, exports, require, module, name, dirname); loaded = true
//!          an ES module   it runs now, with its whole graph (HH-4); module.exports is its namespace
//!                     (`exports_of`)
//!          a throw ─► delete K.cjs[name], then the throw goes on
//!  K.req(id)          the same load for the facade module of `import` (facade.rs)
//!  K.names("id")      the same, then an array: module.exports and the value of each name of the file
//! ```
//!
//! The wrapper is one line of text before the source, so the line numbers of the source stay;
//! the VM takes [`WRAP_HEAD`] off the columns of line 1 (HH-5). A `require` of an ES module works if
//! no module of its graph has a top-level `await` and none of them runs now, as in node 24. A
//! `require` of a built-in module gives its exports from `node/mod.rs` (stage 3). A file
//! of `Format::Detect` (a `.js` file with no `type`) is CommonJS unless node's syntax
//! detection finds ES module syntax (`detect.rs`). A `.ts` or `.cts` file loses its types in the
//! compile (`typescript.rs`).
//!
//! Every value that this file reads back from a module object or from `K` is checked: a wrong
//! type throws a `TypeError`, never a panic (H40 rule 9; the lints below hold that). Only
//! `keep.rs` reads `K`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use ep9_bytecode::VerifiedUnit;
use ep9_frontend::{CodegenError, Strictness};
use ep9_vm::{
    Args, Cx, ErrorKind, JsObject, JsResult, Local, PropertyDescriptor, RequiredModule, Throw,
};

use super::error::{BadText, Prop};
use super::facade::{self, Kept};
use super::units::{self, UnitKey, UnitKind};
use super::{Detected, Format, Loader, ModuleId, ResolveError, builtin, typescript};
use crate::keep;
use crate::load::{self, Compile};
use crate::state::{self, Shared};

/// The text before the source of a CommonJS module (one line).
pub(crate) const WRAP_HEAD: &str = "(function (exports, require, module, __filename, __dirname) { ";

/// The columns that [`WRAP_HEAD`] takes on line 1.
pub(crate) const HEAD: u32 = WRAP_HEAD.len() as u32;

/// The text after the source: a new line first, so a line comment at the end stays closed.
const WRAP_TAIL: &str = "\n})";

/// The file name of `[eval]` code as `__filename` shows it.
const EVAL_FILE: &str = "[eval]";

/// The wrapper text of a CommonJS source: one leading BOM dropped, a leading `#!` made `//`
/// (the same length, so no column moves).
pub(crate) fn wrap(source: &str) -> String {
    let s = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut out = String::with_capacity(WRAP_HEAD.len() + s.len() + WRAP_TAIL.len());
    out.push_str(WRAP_HEAD);
    match s.strip_prefix("#!") {
        Some(rest) => {
            out.push_str("//");
            out.push_str(rest);
        }
        None => out.push_str(s),
    }
    out.push_str(WRAP_TAIL);
    out
}

/// The source in a text of [`wrap`].
pub(crate) fn unwrap(text: &str) -> Option<&str> {
    text.strip_prefix(WRAP_HEAD)?.strip_suffix(WRAP_TAIL)
}

/// Compiles a CommonJS source: a sloppy script whose completion value is the wrapper function.
pub(crate) fn compile(source: &str) -> Result<VerifiedUnit, CodegenError> {
    load::count(Compile::File);
    ep9_frontend::compile_script_with_completion(&wrap(source), Strictness::Sloppy)
}

/// [`compile`] through the unit cache of the runtime: a module that `require` runs again (its
/// entry left `require.cache`) is compiled at most twice while its file has the same text.
pub(super) fn compile_cached(
    loader: &Rc<RefCell<Loader>>,
    name: &str,
    source: &str,
) -> Result<VerifiedUnit, CodegenError> {
    let key = UnitKey::file(UnitKind::CommonJs, name, source);
    units::compile_cached(loader, &key, || {
        if typescript::is(name) {
            let flags = loader.borrow_mut().typescript.flags(name);
            typescript::compile_commonjs(source, flags)
        } else {
            compile(source)
        }
    })
}

/// The bytes before and behind the source, if `text` is a wrapper text.
pub(crate) fn wrapper_of(text: &str) -> Option<(u32, u32)> {
    let is_wrapper = text.starts_with(WRAP_HEAD) && text.ends_with(WRAP_TAIL);
    let size = |s: &str| u32::try_from(s.len()).ok();
    is_wrapper
        .then(|| size(WRAP_HEAD).zip(size(WRAP_TAIL)))
        .flatten()
}

/// The column in the source of a column of line 1 of the wrapper text.
pub(crate) fn source_column(line: u32, column: u32) -> u32 {
    if line == 1 {
        column.saturating_sub(HEAD)
    } else {
        column
    }
}

fn shared(cx: &mut Cx<'_>) -> JsResult<Rc<Shared>> {
    match state::current() {
        Some(s) => Ok(s),
        None => Err(cx.throw_error(ErrorKind::Error, "ep9_rt: no runtime on this thread")),
    }
}

/// The module id of a `require` function (its closure data).
fn callee_id(cx: &mut Cx<'_>, args: &Args<'_>) -> JsResult<ModuleId> {
    match id_of(cx.closure_data(args.callee())) {
        Some(id) => Ok(id),
        None => Err(cx.throw_type_error("ep9_rt: require has no module id")),
    }
}

/// A module id from a JS number (an integer from 0 to 2^32 - 1).
fn id_of(v: Local<'_>) -> Option<ModuleId> {
    let n = v.as_number()?;
    (n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&n))
        .then(|| ModuleId::from_raw(n as u32))
}

/// The specifier argument of `require` and `require.resolve`: a non-empty string (node's
/// `ERR_INVALID_ARG_TYPE` and `ERR_INVALID_ARG_VALUE`).
fn specifier<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    let Some(s) = v.as_string() else {
        return Err(crate::node::arg_type_error(cx, "id", "string", v));
    };
    let s = cx.to_rust_string(s)?;
    if s.is_empty() {
        return Err(crate::node::coded_error(
            cx,
            ErrorKind::TypeError,
            "The argument 'id' must be a non-empty string. Received ''",
            "ERR_INVALID_ARG_VALUE",
        ));
    }
    Ok(s)
}

/// The directory of a file name, as `__dirname` and `module.path` show it.
fn dir_text(name: &str) -> String {
    Path::new(name)
        .parent()
        .map_or_else(|| ".".to_string(), |d| d.display().to_string())
}

/// Defines `K.req` and `K.names` (the loaders of the `import` facades) at the bootstrap.
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let f = cx.new_builtin_closure(load_by_id, "req", 1, k);
    cx.create_data_property_or_throw(k, "req", f)?;
    let f = cx.new_builtin_closure(load_names, "names", 1, k);
    cx.create_data_property_or_throw(k, "names", f)?;
    Ok(())
}

/// A new module object: `{ id, path, exports: {}, filename, loaded: false }` (node's own keys
/// of a `Module`, without `children` and `paths`).
fn new_module<'s>(
    cx: &mut Cx<'s>,
    id: &str,
    path: &str,
    filename: &str,
) -> JsResult<Local<'s, JsObject>> {
    let m = cx.new_object();
    let v = cx.new_string(id)?;
    cx.create_data_property_or_throw(m, "id", v)?;
    let v = cx.new_string(path)?;
    cx.create_data_property_or_throw(m, "path", v)?;
    let exports = cx.new_object();
    cx.create_data_property_or_throw(m, "exports", exports)?;
    let v = cx.new_string(filename)?;
    cx.create_data_property_or_throw(m, "filename", v)?;
    cx.create_data_property_or_throw(m, "loaded", Local::boolean(false))?;
    Ok(m)
}

/// The `require` function of the module `id`, with `require.resolve`, `require.main` (the
/// module of a CommonJS entry, else undefined) and `require.cache` (`K.cjs`).
pub(crate) fn make_require<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: ModuleId,
) -> JsResult<Local<'s, JsObject>> {
    let data = Local::number(f64::from(id.raw()));
    let req = cx.new_builtin_closure(require, "require", 1, data);
    let res = cx.new_builtin_closure(require_resolve, "resolve", 1, data);
    cx.create_data_property_or_throw(req, "resolve", res)?;
    let main = keep::main_module(cx, k)?;
    cx.create_data_property_or_throw(req, "main", main)?;
    let cache = keep::cjs_cache(cx, k)?;
    cx.create_data_property_or_throw(req, "cache", cache)?;
    Ok(req.into())
}

/// The error of a CommonJS text that does not compile: the message of node, and a stack that starts with
/// the place in the file.
fn throw_compile(cx: &mut Cx<'_>, name: &str, source: &str, e: &CodegenError) -> Throw {
    BadText::new(name, source, e, HEAD).throw(cx)
}

/// The code of a CommonJS file before it runs.
enum Code {
    Unit(Box<VerifiedUnit>),
    Text(String),
}

/// Runs the CommonJS module body of `name` with its `module` object.
fn run_body<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: ModuleId,
    module: Local<'s, JsObject>,
    name: &str,
    code: Code,
) -> JsResult<()> {
    let unit = match code {
        Code::Unit(u) => *u,
        Code::Text(source) => {
            let rt = shared(cx)?;
            match compile_cached(&rt.loader, name, &source) {
                Ok(u) => u,
                Err(e) => return Err(throw_compile(cx, name, &source, &e)),
            }
        }
    };
    let f = cx.run_script_in_wrapper(unit, name, HEAD)?;
    if !f.is_callable() {
        return Err(
            cx.throw_type_error(&format!("ep9_rt: the wrapper of {name} is not a function"))
        );
    }
    let exports = cx.get(module, "exports")?;
    let req = make_require(cx, k, id)?;
    let filename = cx.new_string(name)?;
    let dirname = cx.new_string(&dir_text(name))?;
    cx.call(
        f,
        exports,
        &[
            exports,
            req.into(),
            module.into(),
            filename.into(),
            dirname.into(),
        ],
    )?;
    cx.set(module, "loaded", Local::boolean(true), true)?;
    Ok(())
}

/// Loads the JSON file `name` into `module.exports` (`K.json`, one BOM dropped). A parse error
/// gets the file name before its message, as node's.
fn load_json<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    module: Local<'s, JsObject>,
    name: &str,
    text: &str,
) -> JsResult<()> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let parse = keep::json_parse(cx, k)?;
    let s = cx.new_string(text)?;
    let v = match cx.call(parse, Local::undefined(), &[s.into()]) {
        Ok(v) => v,
        Err(t) => {
            let e = cx.catch_exception(t)?;
            if let Some(o) = e.as_object() {
                let old = cx.get(o, "message")?;
                let old = cx.to_rust_string(old)?;
                let new = format!("{name}: {old}");
                let stack = cx.get(o, "stack")?;
                if let Some(stack) = stack.as_string() {
                    let stack = cx.to_rust_string(stack)?;
                    let stack = cx.new_string(&stack.replacen(&old, &new, 1))?;
                    cx.set(o, "stack", stack, false)?;
                }
                let new = cx.new_string(&new)?;
                cx.set(o, "message", new, false)?;
            }
            return Err(cx.throw(e));
        }
    };
    cx.set(module, "exports", v, true)?;
    cx.set(module, "loaded", Local::boolean(true), true)?;
    Ok(())
}

/// `require` of the module `id`: its `module.exports` from the cache, or a load now. `from`: the module
/// that asks (`None`: an `import`).
fn load<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    id: ModuleId,
    from: Option<ModuleId>,
) -> JsResult<Local<'s>> {
    cx.check_native_stack()?;
    let node = rt.loader.borrow().module(id);
    let Some((name, path, mut format)) = node else {
        return Err(cx.throw_type_error(&format!("ep9_rt: no module with id {}", id.raw())));
    };
    if format == Format::Builtin {
        return crate::node::get(cx, k, &name);
    }
    if let Some(m) = keep::cjs_get(cx, k, &name)? {
        // An ES module has no exports before it ran.
        if format == Format::Esm && rt.loader.borrow().running.contains(&id) {
            let first = rt.loader.borrow().parents.get(&id).copied();
            return Err(throw_cycle(cx, rt, &name, first, ""));
        }
        return cx.get(m, "exports");
    }
    let Some(path) = path else {
        return Err(cx.throw_type_error(&format!("ep9_rt: {name} has no file")));
    };
    let mut code = match rt.loader.borrow_mut().facades.take(id) {
        Some(Kept::CommonJs(unit)) => Some(Code::Unit(unit)),
        Some(Kept::Text(text)) => Some(Code::Text(text)),
        Some(Kept::Module(_)) | None => None,
    };
    if format == Format::Detect {
        let source = read_source(cx, &path)?;
        let asked = load::ask(&path, &source);
        match super::detect_unit(&rt.loader, &name, &source, asked) {
            Detected::CommonJs(unit) => {
                format = Format::Cjs;
                code = Some(Code::Unit(Box::new(unit)));
            }
            Detected::Module(Ok(unit)) => {
                format = Format::Esm;
                let unit = Kept::Module(Box::new(unit));
                rt.loader.borrow_mut().facades.keep(id, unit);
            }
            Detected::Module(Err(e)) => {
                let url = rt.loader.borrow().url_of(&name);
                return Err(BadText::new(&url, &source, &e, 0).throw(cx));
            }
            Detected::Bad(e) => return Err(throw_compile(cx, &name, &source, &e)),
        }
        rt.loader.borrow_mut().set_format(id, format);
    }
    if format != Format::Esm {
        // A file of the unit folder takes no unit here: its line and its warning (`load.rs`).
        load::refuse(&path);
    }
    let module = new_module(cx, &name, &dir_text(&name), &name)?;
    keep::cjs_set(cx, k, &name, module)?;
    rt.loader.borrow_mut().starts(id, from);
    let r = (|| match format {
        Format::Esm => load_esm(cx, rt, module, &name, from),
        Format::Json => {
            let text = read_source(cx, &path)?;
            load_json(cx, k, module, &name, &text)
        }
        _ => {
            let code = match code {
                Some(code) => code,
                None => Code::Text(read_source(cx, &path)?),
            };
            run_body(cx, k, id, module, &name, code)
        }
    })();
    rt.loader.borrow_mut().ends(id);
    if let Err(t) = r {
        // node drops a module that threw from the cache, so a later require runs it again.
        let e = cx.catch_exception(t)?;
        keep::cjs_delete(cx, k, &name)?;
        rt.loader.borrow_mut().ran.remove(&id);
        return Err(cx.throw(e));
    }
    cx.get(module, "exports")
}

/// The text of a module file, or the thrown error.
fn read_source(cx: &mut Cx<'_>, path: &Path) -> JsResult<String> {
    super::read_text(path).map_err(|e| e.throw(cx))
}

// ---- require() of an ES module (HH-4) ----------------------------------------------------------

/// Runs the ES module `name` and its graph now and sets `module.exports`. The errors of node:
/// `ERR_REQUIRE_ASYNC_MODULE` if a module of the graph has a top-level `await`,
/// `ERR_REQUIRE_CYCLE_MODULE` if one of them runs now.
fn load_esm<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    module: Local<'s, JsObject>,
    name: &str,
    from: Option<ModuleId>,
) -> JsResult<()> {
    let mut runs = |module: &str| rt.loader.borrow().runs(module);
    let ns = match cx.require_module(name, &mut runs)? {
        RequiredModule::Done(ns) => ns,
        RequiredModule::Async => return Err(throw_async(cx, rt, name, from)),
        RequiredModule::Running {
            module,
            importer: Some((importer, specifier)),
        } => {
            let esm = rt.loader.borrow().format_of(&module) == Some(Format::Esm);
            let what = if esm { "Module" } else { "CommonJS Module" };
            let message = format!("Cannot import {what} {specifier} in a cycle. (from {importer})");
            return Err(ResolveError::new("ERR_REQUIRE_CYCLE_MODULE", message).throw(cx));
        }
        RequiredModule::Running { .. } => {
            let why = " A cycle involving require(esm) is not allowed to maintain invariants mandated \
                       by the ECMAScript specification. Try making at least part of the dependency in \
                       the graph lazily loaded.";
            return Err(throw_cycle(cx, rt, name, from, why));
        }
    };
    let exports = exports_of(cx, rt, name, ns, from)?;
    cx.set(module, "exports", exports, true)?;
    cx.set(module, "loaded", Local::boolean(true), true)?;
    Ok(())
}

/// What `require` gives for the ES module `name` with the namespace `ns` (node's
/// `populateCJSExportsFromESM`): the export `module.exports` if there is one; the namespace; with a
/// default export and no `__esModule`, a namespace with the same exports and `__esModule`.
fn exports_of<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    name: &str,
    ns: Local<'s, JsObject>,
    from: Option<ModuleId>,
) -> JsResult<Local<'s>> {
    if cx.has_own_property(ns, "module.exports")? {
        return cx.get(ns, "module.exports");
    }
    if !cx.has_own_property(ns, "default")? || cx.has_own_property(ns, "__esModule")? {
        return Ok(ns.into());
    }
    // The one import of that module ran just now, so nothing in the graph waits or runs.
    match cx.require_module(&facade::required(name), &mut |_| false)? {
        RequiredModule::Done(ns) => Ok(ns.into()),
        RequiredModule::Async => Err(throw_async(cx, rt, name, from)),
        RequiredModule::Running { .. } => Err(throw_cycle(cx, rt, name, from, "")),
    }
}

/// `require` of the ES module `name`, which runs now. `from`: the file that node names.
fn throw_cycle(
    cx: &mut Cx<'_>,
    rt: &Shared,
    name: &str,
    from: Option<ModuleId>,
    why: &str,
) -> Throw {
    let from = from.and_then(|from| rt.loader.borrow().file_name(from));
    let from = from.map_or_else(String::new, |from| format!(" (from {from})"));
    let message = format!("Cannot require() ES Module {name} in a cycle.{from}{why}");
    ResolveError::new("ERR_REQUIRE_CYCLE_MODULE", message).throw(cx)
}

fn throw_async(cx: &mut Cx<'_>, rt: &Shared, name: &str, from: Option<ModuleId>) -> Throw {
    let mut message = format!(
        "require() cannot be used on an ESM graph with top-level await. Use import() instead.\n\
         Required module: {name}"
    );
    let stack = from.map(|from| rt.loader.borrow().require_stack(from));
    if let Some(stack) = &stack {
        message.push_str(&format!("\nRequire stack:\n- {}", stack.join("\n- ")));
    }
    let mut e = ResolveError::new("ERR_REQUIRE_ASYNC_MODULE", message);
    e.props
        .extend(stack.map(|stack| ("requireStack", Prop::Hidden(stack))));
    e.throw(cx)
}

/// `require(specifier)`.
fn require<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let from = callee_id(cx, &args)?;
    let spec = specifier(cx, args.get(0))?;
    let rt = shared(cx)?;
    // One short borrow: the resolver runs no JS (rule G-5).
    let to = rt.loader.borrow_mut().require(from, &spec);
    let to = match to {
        Ok(to) => to,
        Err(e) => return Err(e.throw(cx)),
    };
    let k = keep::of_global(cx)?;
    load(cx, k, &rt, to, Some(from))
}

/// `require.resolve(specifier)`: the file name, or the id of a built-in module as given.
fn require_resolve<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let from = callee_id(cx, &args)?;
    let spec = specifier(cx, args.get(0))?;
    if matches!(builtin::lookup(&spec), builtin::Builtin::Known(_)) {
        return Ok(cx.new_string(&spec)?.into());
    }
    let rt = shared(cx)?;
    let to = rt.loader.borrow_mut().require(from, &spec);
    let name = match to.map(|id| rt.loader.borrow().module(id)) {
        Ok(Some((name, _, _))) => name,
        Ok(None) => return Err(cx.throw_type_error("ep9_rt: a resolved id has no module")),
        Err(e) => return Err(e.throw(cx)),
    };
    Ok(cx.new_string(&name)?.into())
}

/// `K.req(id)`: the exports of the built-in module `id` (the facade modules of `import`; mod.rs), or
/// the `module.exports` of the CommonJS module `id`. Any other id is a `TypeError`.
fn load_by_id<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(load_imported(cx, &args, id_of(args.get(0)))?.0)
}

/// The exports of the module of a facade function, and its id.
fn load_imported<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    id: Option<ModuleId>,
) -> JsResult<(Local<'s>, ModuleId)> {
    let k = keep::of_callee(cx, args)?;
    let rt = shared(cx)?;
    let format = id.and_then(|id| rt.loader.borrow().module(id).map(|m| m.2));
    match (id, format) {
        (Some(id), Some(format)) if format != Format::Esm => Ok((load(cx, k, &rt, id, None)?, id)),
        _ => {
            Err(cx.throw_type_error("ep9_rt: K.req needs the id of a CommonJS or built-in module"))
        }
    }
}

/// `K.names("id")`: `[module.exports, the value of each name]` of the CommonJS module `id`, in the order
/// of [`Facades::exported`](facade::Facades::exported). A name that is no own property, or whose getter
/// throws, is undefined (node's `createCJSModuleWrap`).
fn load_names<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let id = match args.get(0).as_string() {
        Some(id) => cx.to_rust_string(id)?.parse().ok().map(ModuleId::from_raw),
        None => None,
    };
    let (exports, id) = load_imported(cx, &args, id)?;
    let (names, places) = {
        let rt = shared(cx)?;
        let loader = rt.loader.borrow();
        let names = loader.facades.exported(id).collect::<Vec<Rc<str>>>();
        (names, loader.facades.places(id))
    };
    let values = cx.new_array();
    cx.create_data_property_index_or_throw(values, 0, exports)?;
    if names.is_empty() {
        return Ok(values.into());
    }
    let from = cx.to_object(exports)?;
    for (i, name) in names.iter().enumerate() {
        let mut value = Local::undefined();
        let name: &str = name;
        if cx.has_own_property(from, name)? {
            value = match cx.get(from, name) {
                Ok(v) => v,
                Err(t) => {
                    cx.catch_exception(t)?;
                    Local::undefined()
                }
            };
        }
        cx.create_data_property_index_or_throw(values, i as u64 + 1, value)?;
    }
    // The module reads the empty places of its template too: no element comes from the prototype.
    for i in names.len()..places {
        cx.create_data_property_index_or_throw(values, i as u64 + 1, Local::undefined())?;
    }
    Ok(values.into())
}

/// Turn 0 of a CommonJS or JSON entry `id`: its module is `require.main` (id `"."`), then its
/// body runs (`unit`: the compiled wrapper; `None` for JSON).
pub(crate) fn run_main<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: ModuleId,
    unit: Option<VerifiedUnit>,
) -> JsResult<()> {
    let rt = shared(cx)?;
    let node = rt.loader.borrow().module(id);
    let Some((name, Some(path), format)) = node else {
        return Err(cx.throw_type_error("ep9_rt: the entry has no module"));
    };
    let module = new_module(cx, ".", &dir_text(&name), &name)?;
    keep::set_main_module(cx, k, module)?;
    keep::cjs_set(cx, k, &name, module)?;
    if format == Format::Json {
        let text = read_source(cx, &path)?;
        return load_json(cx, k, module, &name, &text);
    }
    let code = match unit {
        Some(unit) => Code::Unit(Box::new(unit)),
        None => Code::Text(read_source(cx, &path)?),
    };
    rt.loader.borrow_mut().starts(id, None);
    let r = run_body(cx, k, id, module, &name, code);
    rt.loader.borrow_mut().ends(id);
    r
}

/// node's names of `-e` code (`EntryKind::Auto`): `require` (from the cwd), `module`, `exports`,
/// `__filename` (`[eval]`) and `__dirname` (`.`) as writable, enumerable, configurable
/// properties of the global object. `id` is the graph node of `[eval]`.
pub(crate) fn install_eval<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: ModuleId,
    cwd: &Path,
) -> JsResult<()> {
    let filename = cwd.join(EVAL_FILE).display().to_string();
    let module = new_module(cx, EVAL_FILE, ".", &filename)?;
    let req = make_require(cx, k, id)?;
    let exports = cx.get(module, "exports")?;
    let file = cx.new_string(EVAL_FILE)?;
    let dir = cx.new_string(".")?;
    let g = cx.global();
    for (name, v) in [
        ("require", Local::from(req)),
        ("module", module.into()),
        ("exports", exports),
        ("__filename", file.into()),
        ("__dirname", dir.into()),
    ] {
        cx.define_property_or_throw(g, name, PropertyDescriptor::data(v, true, true, true))?;
    }
    Ok(())
}

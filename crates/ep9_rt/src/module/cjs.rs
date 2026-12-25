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
//!          a throw ─► delete K.cjs[name], then the throw goes on
//!  K.req(id)          the same load for the facade module of `import` (mod.rs)
//! ```
//!
//! The wrapper is one line of text before the source, so the line numbers of the source stay;
//! the columns of line 1 move by [`WRAP_HEAD`] (HH-5 gives a true `compileFunction`). A
//! `require` of an ES module throws `ERR_REQUIRE_ESM` until HH-4 (`require(esm)`; node 24 loads
//! it). A `require` of a built-in module gives its exports from `node/mod.rs` (stage 3). A file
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

use std::path::Path;
use std::rc::Rc;

use ep9_bytecode::VerifiedUnit;
use ep9_frontend::{CodegenError, Strictness};
use ep9_vm::{Args, Cx, ErrorKind, JsObject, JsResult, Local, PropertyDescriptor, Throw};

use super::units::{self, UnitKey, UnitKind};
use super::{Format, ModuleId, ResolveError, builtin, detect, typescript};
use crate::keep;
use crate::load::{self, Compile};
use crate::state::{self, Shared};

/// The text before the source of a CommonJS module (one line).
pub(crate) const WRAP_HEAD: &str = "(function (exports, require, module, __filename, __dirname) { ";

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

/// Compiles a CommonJS source: a sloppy script whose completion value is the wrapper function.
pub(crate) fn compile(source: &str) -> Result<VerifiedUnit, CodegenError> {
    load::count(Compile::File);
    ep9_frontend::compile_script_with_completion(&wrap(source), Strictness::Sloppy)
}

/// [`compile`] through the unit cache of the runtime: a module that `require` runs again (its
/// entry left `require.cache`) is compiled at most twice while its file has the same text.
fn compile_cached(rt: &Shared, name: &str, source: &str) -> Result<VerifiedUnit, CodegenError> {
    let key = UnitKey::file(UnitKind::CommonJs, name, source);
    units::compile_cached(&rt.loader, &key, || {
        if typescript::is(name) {
            let flags = rt.loader.borrow_mut().typescript.flags(name);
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
        let head = u32::try_from(WRAP_HEAD.len()).unwrap_or(0);
        column.saturating_sub(head)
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

/// Throws an error of `kind` with `message` and a `code` property (node's form of R11).
fn throw_code(cx: &mut Cx<'_>, kind: ErrorKind, message: &str, code: &str) -> Throw {
    let t = cx.throw_error(kind, message);
    let e = match cx.catch_exception(t) {
        Ok(e) => e,
        // A termination: it cannot be caught; it goes on.
        Err(t) => return t,
    };
    if let Some(o) = e.as_object()
        && let Ok(c) = cx.new_string(code)
    {
        let _ = cx.set(o, "code", c, false);
    }
    cx.throw(e)
}

/// The error of a resolution failure under `require`.
fn throw_resolve(cx: &mut Cx<'_>, e: &ResolveError) -> Throw {
    throw_code(cx, ErrorKind::Error, &e.message, e.code)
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

/// Defines `K.req` (the loader of the `import` facade) at the bootstrap.
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let f = cx.new_builtin_closure(load_by_id, "req", 1, k);
    cx.create_data_property_or_throw(k, "req", f)?;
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

/// The source text of a module file (UTF-8 only).
fn read_source(cx: &mut Cx<'_>, name: &str, path: &Path) -> JsResult<String> {
    match std::fs::read(path).map(String::from_utf8) {
        Ok(Ok(s)) => Ok(s),
        Ok(Err(_)) => Err(cx.throw_error(
            ErrorKind::SyntaxError,
            &format!("{name}: the file is not valid UTF-8"),
        )),
        Err(e) => Err(throw_code(
            cx,
            ErrorKind::Error,
            &format!("cannot read {}: {e}", path.display()),
            "ENOENT",
        )),
    }
}

/// The `SyntaxError` (or `RangeError`) of a module that does not compile: `file:line:col: `
/// and the message, with the column of line 1 in the source.
fn throw_compile(cx: &mut Cx<'_>, name: &str, e: &CodegenError) -> Throw {
    use ep9_frontend::CompileError;
    let at = |p: Option<ep9_frontend::Position>| match p {
        Some(p) => format!("{name}:{}:{}: ", p.line, source_column(p.line, p.column)),
        None => format!("{name}: "),
    };
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            let first = errors.first();
            let msg = format!("{}{}", at(first.position), first.message);
            cx.throw_error(ErrorKind::SyntaxError, &msg)
        }
        CodegenError::Compile(CompileError::Range(r)) => {
            let msg = format!("{}{}", at(r.position), r.message);
            cx.throw_error(ErrorKind::RangeError, &msg)
        }
        CodegenError::Unsupported(u) => {
            let msg = format!(
                "{}ep9 BytecodeGen v0 does not support {} yet",
                at(Some(u.position)),
                u.feature
            );
            cx.throw_error(ErrorKind::SyntaxError, &msg)
        }
        CodegenError::Limit(m) => cx.throw_error(ErrorKind::RangeError, &format!("{name}: {m}")),
        CodegenError::Internal(m) => cx.throw_error(
            ErrorKind::Error,
            &format!("{name}: internal BytecodeGen error: {m}"),
        ),
    }
}

/// Runs the CommonJS module body of `name` with its `module` object. `unit` is the compiled
/// wrapper if the caller has it (the entry), else the file is read and compiled here.
fn run_body<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: ModuleId,
    module: Local<'s, JsObject>,
    name: &str,
    path: &Path,
    unit: Option<VerifiedUnit>,
) -> JsResult<()> {
    let unit = match unit {
        Some(u) => u,
        None => {
            let source = read_source(cx, name, path)?;
            let rt = shared(cx)?;
            match compile_cached(&rt, name, &source) {
                Ok(u) => u,
                Err(e) => return Err(throw_compile(cx, name, &e)),
            }
        }
    };
    let f = cx.run_script(unit, name)?;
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
    path: &Path,
) -> JsResult<()> {
    let text = read_source(cx, name, path)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let parse = keep::json_parse(cx, k)?;
    let s = cx.new_string(text)?;
    let v = match cx.call(parse, Local::undefined(), &[s.into()]) {
        Ok(v) => v,
        Err(t) => {
            let e = cx.catch_exception(t)?;
            if let Some(o) = e.as_object() {
                let m = cx.get(o, "message")?;
                let m = cx.to_rust_string(m)?;
                let m = cx.new_string(&format!("{name}: {m}"))?;
                cx.set(o, "message", m, false)?;
            }
            return Err(cx.throw(e));
        }
    };
    cx.set(module, "exports", v, true)?;
    cx.set(module, "loaded", Local::boolean(true), true)?;
    Ok(())
}

/// `require` of the module `id`: its `module.exports` from the cache, or a load now.
fn load<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    id: ModuleId,
) -> JsResult<Local<'s>> {
    cx.check_native_stack()?;
    let node = rt.loader.borrow().module(id);
    let Some((name, path, format)) = node else {
        return Err(cx.throw_type_error(&format!("ep9_rt: no module with id {}", id.raw())));
    };
    if format == Format::Builtin {
        return crate::node::get(cx, k, &name);
    }
    if let Some(m) = keep::cjs_get(cx, k, &name)? {
        return cx.get(m, "exports");
    }
    let path = match (format, path) {
        (Format::Esm, _) => return Err(require_esm(cx, &name)),
        (_, Some(path)) => path,
        (_, None) => {
            return Err(cx.throw_type_error(&format!("ep9_rt: {name} has no file")));
        }
    };
    // node's syntax detection: compile as CommonJS; a SyntaxError of a text that compiles as a
    // module makes it an ES module.
    let mut unit = None;
    if format == Format::Detect {
        let source = read_source(cx, &name, &path)?;
        match compile_cached(rt, &name, &source) {
            Ok(u) => {
                rt.loader.borrow_mut().set_format(id, Format::Cjs);
                unit = Some(u);
            }
            Err(e) => {
                if matches!(
                    e,
                    CodegenError::Compile(ep9_frontend::CompileError::Syntax(_))
                ) && if typescript::is(&name) {
                    typescript::module_ok(&source)
                } else {
                    detect::module_ok(&source, Compile::File)
                } {
                    rt.loader.borrow_mut().set_format(id, Format::Esm);
                    return Err(require_esm(cx, &name));
                }
                load::refuse(&path);
                return Err(throw_compile(cx, &name, &e));
            }
        }
    }
    // A file of the unit folder takes no unit here: its line and its warning (`load.rs`).
    load::refuse(&path);
    let module = new_module(cx, &name, &dir_text(&name), &name)?;
    keep::cjs_set(cx, k, &name, module)?;
    let r = if format == Format::Json {
        load_json(cx, k, module, &name, &path)
    } else {
        run_body(cx, k, id, module, &name, &path, unit)
    };
    if let Err(t) = r {
        // node drops a module that threw from the cache, so a later require runs it again.
        let e = cx.catch_exception(t)?;
        keep::cjs_delete(cx, k, &name)?;
        return Err(cx.throw(e));
    }
    cx.get(module, "exports")
}

/// `ERR_REQUIRE_ESM` for the ES module `name` (until HH-4).
fn require_esm(cx: &mut Cx<'_>, name: &str) -> Throw {
    let msg = format!(
        "require() of ES Module {name} not supported (ep9_rt has require(esm) from hook HH-4; use import())"
    );
    throw_code(cx, ErrorKind::Error, &msg, "ERR_REQUIRE_ESM")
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
        Err(e) => return Err(throw_resolve(cx, &e)),
    };
    let k = keep::of_global(cx)?;
    load(cx, k, &rt, to)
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
        Err(e) => return Err(throw_resolve(cx, &e)),
    };
    Ok(cx.new_string(&name)?.into())
}

/// `K.req(id)`: the `module.exports` of the CommonJS or JSON module `id`, or the exports of the
/// built-in module `id` (the facade modules of `import`; mod.rs). Any other id is a
/// `TypeError`.
fn load_by_id<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    let rt = shared(cx)?;
    let id = id_of(args.get(0));
    let format = id.and_then(|id| rt.loader.borrow().module(id).map(|m| m.2));
    match (id, format) {
        (
            Some(id),
            Some(Format::Cjs | Format::Script | Format::Json | Format::Detect | Format::Builtin),
        ) => load(cx, k, &rt, id),
        _ => {
            Err(cx.throw_type_error("ep9_rt: K.req needs the id of a CommonJS or built-in module"))
        }
    }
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
        load_json(cx, k, module, &name, &path)
    } else {
        run_body(cx, k, id, module, &name, &path, unit)
    }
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
